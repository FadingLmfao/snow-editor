//! Layout for the editor's LSP hover card: attached diagnostics plus server
//! hover content (marked code blocks and a small markdown subset).
//!
//! The card is measured before it is placed, so `lsp_overlays` can position it
//! and clamp it to the viewport without a second layout pass. Galleys are built
//! through egui's font cache and painted manually: prose wraps to the card
//! width, code blocks keep their line breaks and are clipped horizontally, and a
//! heading / list / fence subset covers what rust-analyzer and other servers
//! emit in hover markdown. Raw HTML tags are stripped rather than rendered.

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    Color32, Context, CornerRadius, FontId, Galley, Painter, Pos2, Rect, Stroke, StrokeKind, pos2,
    vec2,
};

use crate::lsp::{Diagnostic, DiagnosticSeverity, Hover};
use crate::ui::theme::{Palette, medium, mono, sans, with_alpha};

use super::diagnostics::{severity_color, severity_label};

mod markdown;
use markdown::{InlineSpan, InlineStyle, MarkdownBlock, parse_inline, parse_markdown};

/// Preferred hover card width before clamping to the viewport.
pub(super) const HOVER_WIDTH: f32 = 480.0;
/// Maximum hover card height; taller content is clipped with a bottom fade.
pub(super) const HOVER_MAX_HEIGHT: f32 = 420.0;
/// Inner horizontal padding of the hover card.
pub(super) const HOVER_PAD_X: f32 = 14.0;
/// Inner vertical padding of the hover card.
pub(super) const HOVER_PAD_Y: f32 = 12.0;

const BODY_TEXT_SIZE: f32 = 12.0;
const BODY_LINE_HEIGHT: f32 = 18.0;
const CODE_TEXT_SIZE: f32 = 11.5;
const CODE_LINE_HEIGHT: f32 = 16.0;
const CODE_PAD: f32 = 8.0;
const BULLET_NEST_INDENT: f32 = 12.0;
const BULLET_TEXT_INDENT: f32 = 14.0;

// -------------------------------------------------------------------------
// Measured layout
// -------------------------------------------------------------------------

/// One painted piece of the hover card. `y` is relative to the card's content
/// origin (inside the padding).
pub(super) enum HoverBlock {
    Text {
        y: f32,
        galley: Arc<Galley>,
    },
    Bullet {
        y: f32,
        indent: f32,
        marker: Arc<Galley>,
        galley: Arc<Galley>,
    },
    Code {
        y: f32,
        height: f32,
        galley: Arc<Galley>,
    },
    Rule {
        y: f32,
    },
}

impl HoverBlock {
    fn shift(&mut self, dy: f32) {
        match self {
            Self::Text { y, .. }
            | Self::Bullet { y, .. }
            | Self::Code { y, .. }
            | Self::Rule { y } => {
                *y += dy;
            }
        }
    }

    fn height(&self) -> f32 {
        match self {
            Self::Text { galley, .. } | Self::Bullet { galley, .. } => galley.size().y,
            Self::Code { height, .. } => *height,
            Self::Rule { .. } => 1.0,
        }
    }
}

/// A measured hover card body, ready to place and paint.
pub(super) struct HoverLayout {
    blocks: Vec<HoverBlock>,
    /// Content height without the outer card padding.
    pub(super) height: f32,
}

impl HoverLayout {
    /// True when there is nothing to show (no diagnostics, no hover content and
    /// not pending).
    pub(super) fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Paint the measured blocks with their origin at `origin` (already inside
    /// the card padding). The caller clips `painter` to the visible card body.
    pub(super) fn paint(
        &self,
        painter: &Painter,
        origin: Pos2,
        content_width: f32,
        palette: &Palette,
    ) {
        for block in &self.blocks {
            match block {
                HoverBlock::Text { y, galley } => {
                    painter.galley(
                        pos2(origin.x, origin.y + *y),
                        galley.clone(),
                        Color32::PLACEHOLDER,
                    );
                }
                HoverBlock::Bullet {
                    y,
                    indent,
                    marker,
                    galley,
                } => {
                    // The bullet sits in a hanging margin and the wrapped prose
                    // aligns under the first line's text.
                    let top = origin.y + *y;
                    painter.galley(
                        pos2(origin.x + *indent, top),
                        marker.clone(),
                        Color32::PLACEHOLDER,
                    );
                    painter.galley(
                        pos2(origin.x + *indent + BULLET_TEXT_INDENT, top),
                        galley.clone(),
                        Color32::PLACEHOLDER,
                    );
                }
                HoverBlock::Code { y, height, galley } => {
                    let rect = Rect::from_min_size(
                        pos2(origin.x, origin.y + *y),
                        vec2(content_width, *height),
                    );
                    painter.rect_filled(rect, CornerRadius::same(6), palette.raised);
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, palette.border),
                        StrokeKind::Inside,
                    );
                    let block_painter = painter.with_clip_rect(rect.shrink(1.0));
                    block_painter.galley(
                        pos2(rect.left() + CODE_PAD, rect.top() + CODE_PAD),
                        galley.clone(),
                        Color32::PLACEHOLDER,
                    );
                }
                HoverBlock::Rule { y } => {
                    let line_y = origin.y + *y + 0.5;
                    painter.line_segment(
                        [
                            pos2(origin.x, line_y),
                            pos2(origin.x + content_width, line_y),
                        ],
                        Stroke::new(1.0, palette.border),
                    );
                }
            }
        }
    }
}

/// Measure the hover card body for `hover`, `diagnostics` and the pending
/// state. Diagnostics come first (matching the hover card spec), then the
/// server hover content, then a "Loading hover…" row while a request is in
/// flight with nothing else to show.
pub(super) fn build_hover_layout(
    ctx: &Context,
    hover: Option<&Hover>,
    diagnostics: &[Diagnostic],
    pending: bool,
    content_width: f32,
    palette: &Palette,
) -> HoverLayout {
    let width = content_width.max(80.0);
    let mut blocks: Vec<HoverBlock> = Vec::new();
    let mut y = 0.0f32;
    let mut has_content = false;

    // ---- Diagnostics section -------------------------------------------
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        if index > 0 {
            y += 7.0;
        }
        let severity = diagnostic.severity.unwrap_or(DiagnosticSeverity::Error);
        let header = diagnostic_header_galley(ctx, diagnostic, severity, width, palette);
        let header_height = header.size().y;
        blocks.push(HoverBlock::Text { y, galley: header });
        y += header_height;
        has_content = true;
        let message = diagnostic.message.trim();
        if !message.is_empty() {
            y += 2.0;
            let galley = wrapped_galley(
                ctx,
                message,
                sans(BODY_TEXT_SIZE),
                palette.text,
                BODY_LINE_HEIGHT,
                width,
            );
            let height = galley.size().y;
            blocks.push(HoverBlock::Text { y, galley });
            y += height;
        }
    }

    // ---- Server hover section ------------------------------------------
    let mut hover_blocks: Vec<HoverBlock> = Vec::new();
    let mut hover_height = 0.0f32;
    let mut produced_hover = false;
    if let Some(hover) = hover {
        for content in &hover.contents {
            if content.text.trim().is_empty() {
                continue;
            }
            if produced_hover {
                hover_height += 8.0;
            }
            if content.language.is_some() {
                let code = trim_code_text(&content.text);
                if code.is_empty() {
                    continue;
                }
                let galley = code_galley(ctx, &code, palette);
                let height = galley.size().y + CODE_PAD * 2.0;
                hover_blocks.push(HoverBlock::Code {
                    y: hover_height,
                    height,
                    galley,
                });
                hover_height += height;
                produced_hover = true;
            } else {
                let markdown = parse_markdown(&content.text);
                let mut next_gap = 0.0f32;
                let mut produced = false;
                for block in &markdown {
                    let Some(mut entry) = markdown_block_layout(ctx, block, width, palette) else {
                        continue;
                    };
                    hover_height += next_gap;
                    let height = entry.height();
                    entry.shift(hover_height);
                    hover_blocks.push(entry);
                    hover_height += height;
                    next_gap = markdown_gap_after(block);
                    produced = true;
                }
                if produced {
                    produced_hover = true;
                }
            }
        }
    }

    if produced_hover {
        if has_content {
            y += 8.0;
            blocks.push(HoverBlock::Rule { y });
            y += 1.0 + 8.0;
        }
        let offset = y;
        for mut block in hover_blocks {
            block.shift(offset);
            blocks.push(block);
        }
        y += hover_height;
        has_content = true;
    } else if pending {
        if has_content {
            y += 8.0;
        }
        let galley = wrapped_galley(
            ctx,
            "Loading hover…",
            sans(11.5),
            palette.text_muted,
            BODY_LINE_HEIGHT,
            width,
        );
        let height = galley.size().y;
        blocks.push(HoverBlock::Text { y, galley });
        y += height;
        has_content = true;
    }

    HoverLayout {
        height: if has_content { y } else { 0.0 },
        blocks,
    }
}

// -------------------------------------------------------------------------
// Galleys
// -------------------------------------------------------------------------

fn layout(ctx: &Context, job: LayoutJob) -> Arc<Galley> {
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

fn wrapped_galley(
    ctx: &Context,
    text: &str,
    font: FontId,
    color: Color32,
    line_height: f32,
    wrap_width: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: wrap_width,
        ..Default::default()
    };
    let mut format = TextFormat::simple(font, color);
    format.line_height = Some(line_height);
    job.append(text, 0.0, format);
    layout(ctx, job)
}

fn code_galley(ctx: &Context, code: &str, palette: &Palette) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    // Code keeps its line breaks and is clipped horizontally instead of
    // soft-wrapping mid-statement.
    job.wrap = TextWrapping {
        max_width: f32::INFINITY,
        ..Default::default()
    };
    job.break_on_newline = true;
    let mut format = TextFormat::simple(mono(CODE_TEXT_SIZE), palette.text);
    format.line_height = Some(CODE_LINE_HEIGHT);
    job.append(code, 0.0, format);
    layout(ctx, job)
}

fn diagnostic_header_galley(
    ctx: &Context,
    diagnostic: &Diagnostic,
    severity: DiagnosticSeverity,
    width: f32,
    palette: &Palette,
) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: width,
        ..Default::default()
    };
    let mut label_format = TextFormat::simple(medium(10.5), severity_color(palette, severity));
    label_format.line_height = Some(15.0);
    job.append(severity_label(severity), 0.0, label_format);
    if let Some(meta) = diagnostic_meta(diagnostic.source.as_deref(), diagnostic.code.as_deref()) {
        let mut meta_format = TextFormat::simple(mono(9.5), palette.text_faint);
        meta_format.line_height = Some(15.0);
        job.append("  ·  ", 0.0, meta_format.clone());
        job.append(&meta, 0.0, meta_format);
    }
    layout(ctx, job)
}

fn bullet_marker_galley(ctx: &Context, palette: &Palette) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: f32::INFINITY,
        ..Default::default()
    };
    let mut format = TextFormat::simple(sans(BODY_TEXT_SIZE), palette.text_muted);
    format.line_height = Some(BODY_LINE_HEIGHT);
    job.append("•", 0.0, format);
    layout(ctx, job)
}

fn heading_size(level: usize) -> f32 {
    match level {
        1 => 14.5,
        2 => 13.5,
        3 => 12.8,
        _ => BODY_TEXT_SIZE,
    }
}

/// `source`/`code` meta shown after a hover diagnostic's severity label.
pub(super) fn diagnostic_meta(source: Option<&str>, code: Option<&str>) -> Option<String> {
    let source = source.map(str::trim).filter(|text| !text.is_empty());
    let code = code.map(str::trim).filter(|text| !text.is_empty());
    match (source, code) {
        (Some(source), Some(code)) => Some(format!("{source} ({code})")),
        (Some(source), None) => Some(source.to_owned()),
        (None, Some(code)) => Some(code.to_owned()),
        (None, None) => None,
    }
}

fn trim_code_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    normalized.trim_matches('\n').replace('\t', "    ")
}

fn markdown_gap_after(block: &MarkdownBlock) -> f32 {
    match block {
        MarkdownBlock::Heading { .. } => 5.0,
        MarkdownBlock::Paragraph { .. } => 7.0,
        MarkdownBlock::Bullet { .. } => 2.0,
        MarkdownBlock::Code { .. } => 8.0,
        MarkdownBlock::Rule => 8.0,
    }
}

fn markdown_block_layout(
    ctx: &Context,
    block: &MarkdownBlock,
    width: f32,
    palette: &Palette,
) -> Option<HoverBlock> {
    match block {
        MarkdownBlock::Heading { level, text } => {
            let spans = parse_inline(text);
            if spans.is_empty() {
                return None;
            }
            let size = heading_size(*level);
            let job = inline_job(&spans, size, true, width, palette);
            Some(HoverBlock::Text {
                y: 0.0,
                galley: layout(ctx, job),
            })
        }
        MarkdownBlock::Paragraph { text } => {
            let spans = parse_inline(text);
            if spans.is_empty() {
                return None;
            }
            let job = inline_job(&spans, BODY_TEXT_SIZE, false, width, palette);
            Some(HoverBlock::Text {
                y: 0.0,
                galley: layout(ctx, job),
            })
        }
        MarkdownBlock::Bullet { indent, text } => {
            let spans = parse_inline(text);
            if spans.is_empty() {
                return None;
            }
            let indent = (*indent).min(6) as f32 * BULLET_NEST_INDENT;
            let text_width = (width - indent - BULLET_TEXT_INDENT).max(60.0);
            let job = inline_job(&spans, BODY_TEXT_SIZE, false, text_width, palette);
            Some(HoverBlock::Bullet {
                y: 0.0,
                indent,
                marker: bullet_marker_galley(ctx, palette),
                galley: layout(ctx, job),
            })
        }
        MarkdownBlock::Code { language: _, text } => {
            let code = trim_code_text(text);
            if code.is_empty() {
                return None;
            }
            let galley = code_galley(ctx, &code, palette);
            let height = galley.size().y + CODE_PAD * 2.0;
            Some(HoverBlock::Code {
                y: 0.0,
                height,
                galley,
            })
        }
        MarkdownBlock::Rule => Some(HoverBlock::Rule { y: 0.0 }),
    }
}

fn inline_job(
    spans: &[InlineSpan],
    size: f32,
    heading: bool,
    wrap_width: f32,
    palette: &Palette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: wrap_width,
        ..Default::default()
    };
    let line_height = (size * 1.5).round().max(16.0);
    let body_font = |weight: bool| -> FontId {
        if heading || weight {
            medium(size)
        } else {
            sans(size)
        }
    };
    for span in spans {
        let mut format = match span.style {
            InlineStyle::Plain => TextFormat::simple(body_font(false), palette.text),
            InlineStyle::Bold => TextFormat::simple(medium(size), palette.text),
            InlineStyle::Code => {
                let mut format = TextFormat::simple(mono((size - 0.5).max(9.5)), palette.text);
                format.background = palette.raised;
                format.expand_bg = 1.5;
                format
            }
            InlineStyle::Link => {
                let mut format = TextFormat::simple(body_font(false), palette.accent);
                format.underline = Stroke::new(1.0, with_alpha(palette.accent, 0.45));
                format
            }
        };
        format.line_height = Some(line_height);
        job.append(&span.text, 0.0, format);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::HoverContent;
    use crate::ui::theme::PAPER_SNOW;

    #[test]
    fn hover_diagnostic_meta_formats_source_and_code() {
        assert_eq!(
            diagnostic_meta(Some("rustc"), Some("E0308")).as_deref(),
            Some("rustc (E0308)")
        );
        assert_eq!(
            diagnostic_meta(Some("clippy"), None).as_deref(),
            Some("clippy")
        );
        assert_eq!(
            diagnostic_meta(None, Some("E0308")).as_deref(),
            Some("E0308")
        );
        assert_eq!(diagnostic_meta(Some("  "), None), None);
        assert_eq!(diagnostic_meta(None, None), None);
    }

    #[test]
    fn hover_layout_measures_content_including_without_diagnostics() {
        let ctx = eframe::egui::Context::default();
        // Install the app's font stack (the `snow-medium` family used for labels)
        // and run an empty frame so galleys can be laid out in a unit test.
        crate::ui::theme::install_fonts(&ctx);
        let _ = ctx.run_ui(eframe::egui::RawInput::default(), |_| {});
        let palette = &PAPER_SNOW;
        let width = 452.0;

        // No content at all: nothing to paint.
        let empty = build_hover_layout(&ctx, None, &[], false, width, palette);
        assert!(empty.is_empty());
        assert_eq!(empty.height, 0.0);

        // A server hover with no attached diagnostics still has a measurable
        // height; this is the common case and must not paint a zero-height card.
        let hover = Hover {
            contents: vec![HoverContent {
                language: Some("rust".to_owned()),
                text: "fn greet(name: &str) -> String".to_owned(),
            }],
            range: None,
        };
        let code_only = build_hover_layout(&ctx, Some(&hover), &[], false, width, palette);
        assert!(!code_only.is_empty());
        assert!(
            code_only.height > 20.0,
            "code block hover height was {}",
            code_only.height
        );

        // Diagnostics alone are enough content for the card.
        let diagnostics = vec![Diagnostic {
            severity: Some(DiagnosticSeverity::Error),
            source: Some("rustc".to_owned()),
            code: Some("E0308".to_owned()),
            message: "mismatched types".to_owned(),
            ..Diagnostic::default()
        }];
        let diagnostic_only = build_hover_layout(&ctx, None, &diagnostics, false, width, palette);
        assert!(!diagnostic_only.is_empty());
        assert!(diagnostic_only.height > 20.0);
        assert!(diagnostic_only.height > code_only.height);

        // Diagnostics plus hover content are taller than either section alone.
        let both = build_hover_layout(&ctx, Some(&hover), &diagnostics, false, width, palette);
        assert!(both.height > diagnostic_only.height);
        assert!(both.height > code_only.height);

        // Pending with nothing else shows the loading row instead of an empty card.
        let loading = build_hover_layout(&ctx, None, &[], true, width, palette);
        assert!(!loading.is_empty());
        assert!(loading.height > 10.0);
    }
}
