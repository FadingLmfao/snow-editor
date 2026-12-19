//! Shared presentation helpers for LSP diagnostics inside the editor view.
//!
//! The editor render loop, the header problem chip and the hover card all show
//! the same diagnostics, so severity colours/labels and the projection from
//! [`DiagnosticSpan`]s onto line-local source columns live here instead of
//! being repeated (and drifting) per surface. LSP coordinates are converted by
//! `app::lsp::edits`; this module only works with already converted editor
//! positions.

use eframe::egui::Color32;

use crate::app::lsp::DiagnosticSpan;
use crate::lsp::DiagnosticSeverity;
use crate::ui::theme::Palette;

/// A diagnostic projected onto one rendered editor line, in source-column
/// space (Unicode scalars within the line, matching `editor::Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LineDiagnostic {
    /// First source column covered on this line; clamped to the line length.
    pub(super) start_col: usize,
    /// End source column (exclusive); equal to `start_col` for a zero-width
    /// mark such as a missing semicolon or an empty-line span.
    pub(super) end_col: usize,
    pub(super) severity: DiagnosticSeverity,
}

/// Relative severity order used to pick the colour of overlapping spans and
/// the gutter marker for a line. Errors are the most severe.
pub(super) fn severity_rank(severity: DiagnosticSeverity) -> u8 {
    match severity {
        DiagnosticSeverity::Error => 3,
        DiagnosticSeverity::Warning => 2,
        DiagnosticSeverity::Information => 1,
        DiagnosticSeverity::Hint => 0,
    }
}

/// Palette colour for an inline squiggle, gutter dot, severities chip or hover
/// diagnostic label.
pub(super) fn severity_color(palette: &Palette, severity: DiagnosticSeverity) -> Color32 {
    match severity {
        DiagnosticSeverity::Error => palette.rose,
        DiagnosticSeverity::Warning => palette.amber,
        DiagnosticSeverity::Information => palette.accent,
        DiagnosticSeverity::Hint => palette.text_muted,
    }
}

/// Short lowercase label used in the hover card and problem navigation.
pub(super) fn severity_label(severity: DiagnosticSeverity) -> &'static str {
    match severity {
        DiagnosticSeverity::Error => "error",
        DiagnosticSeverity::Warning => "warning",
        DiagnosticSeverity::Information => "info",
        DiagnosticSeverity::Hint => "hint",
    }
}

/// Project the diagnostic spans touching `line` onto that line's source
/// columns.
///
/// Multi-line spans cover the whole of every line they pass through: a span
/// starting on an earlier line underlines from column 0, and a span ending on a
/// later line underlines to the line end. A span whose start and end coincide
/// on this line stays zero-width so the renderer can draw a short mark instead
/// of an invisible empty underline. Reversed spans are normalised.
///
/// Results are ordered least-severe first, so painting them in order leaves the
/// most severe colour on top wherever spans overlap.
pub(super) fn line_diagnostics(
    spans: &[DiagnosticSpan],
    line: usize,
    line_len: usize,
) -> Vec<LineDiagnostic> {
    let mut marks = Vec::new();
    for span in spans {
        let (start, end) = if span.start <= span.end {
            (span.start, span.end)
        } else {
            (span.end, span.start)
        };
        if line < start.line || line > end.line {
            continue;
        }
        let start_col = if line == start.line {
            start.column.min(line_len)
        } else {
            0
        };
        let end_col = if line == end.line {
            end.column.min(line_len)
        } else {
            line_len
        };
        marks.push(LineDiagnostic {
            start_col,
            end_col: end_col.max(start_col),
            severity: span.severity,
        });
    }
    marks.sort_by_key(|mark| (severity_rank(mark.severity), mark.start_col, mark.end_col));
    marks
}

/// Most severe diagnostic touching a line, used for its gutter dot.
pub(super) fn worst_severity(marks: &[LineDiagnostic]) -> Option<DiagnosticSeverity> {
    marks
        .iter()
        .max_by_key(|mark| severity_rank(mark.severity))
        .map(|mark| mark.severity)
}

// -------------------------------------------------------------------------
// Editor header problem chip
// -------------------------------------------------------------------------

/// Full and shortened wording for the header diagnostics chip. `None` when the
/// file has no errors or warnings (info/hint diagnostics do not warrant the
/// chip).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiagnosticChipLabels {
    pub(super) full: String,
    pub(super) short: String,
}

/// Build the chip text from the `(errors, warnings)` counts. `short` drops the
/// warnings clause when both are present so a narrow header can fall back to
/// the error count.
pub(super) fn diagnostic_chip_labels(
    errors: usize,
    warnings: usize,
) -> Option<DiagnosticChipLabels> {
    if errors == 0 && warnings == 0 {
        return None;
    }
    let errors_part = match errors {
        0 => None,
        1 => Some("1 error".to_owned()),
        count => Some(format!("{count} errors")),
    };
    let warnings_part = match warnings {
        0 => None,
        1 => Some("1 warning".to_owned()),
        count => Some(format!("{count} warnings")),
    };
    let (full, short) = match (errors_part, warnings_part) {
        (Some(errors), Some(warnings)) => {
            let full = format!("{errors} · {warnings}");
            (full, errors)
        }
        (Some(errors), None) => (errors.clone(), errors),
        (None, Some(warnings)) => (warnings.clone(), warnings),
        (None, None) => return None,
    };
    Some(DiagnosticChipLabels { full, short })
}

/// Which diagnostic chip variant fits the space left of the header metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DiagnosticChipFit {
    /// Use [`DiagnosticChipLabels::short`] instead of `full`.
    pub(super) short: bool,
    /// Include the leading alert icon if it fits; the icon costs
    /// `icon_extent` pixels (glyph plus gap).
    pub(super) icon: bool,
}

/// Pick the widest chip variant that fits `available` pixels, preferring the
/// full label with icon, then without the icon, then the shortened label with
/// and without the icon. Returns `None` when even the shortest form does not
/// fit, so the header keeps its normal layout at narrow widths.
pub(super) fn choose_diagnostic_chip(
    full_width: f32,
    short_width: f32,
    icon_extent: f32,
    padding: f32,
    available: f32,
) -> Option<DiagnosticChipFit> {
    if available <= 0.0 {
        return None;
    }
    let fits = |label: f32, icon: bool| {
        let icon = if icon { icon_extent } else { 0.0 };
        label + padding + icon <= available
    };
    if fits(full_width, true) {
        Some(DiagnosticChipFit {
            short: false,
            icon: true,
        })
    } else if fits(full_width, false) {
        Some(DiagnosticChipFit {
            short: false,
            icon: false,
        })
    } else if fits(short_width, true) {
        Some(DiagnosticChipFit {
            short: true,
            icon: true,
        })
    } else if fits(short_width, false) {
        Some(DiagnosticChipFit {
            short: true,
            icon: false,
        })
    } else {
        None
    }
}
