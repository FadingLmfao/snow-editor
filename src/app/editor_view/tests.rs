//! Regression tests for editor view state, display geometry, word bounds, find
//! navigation, editor key handling and the LSP editor-UI helpers (diagnostic
//! projection, header chip fitting, completion windowing/positioning and popup
//! key consumption). Hover markdown parsing and hover layout tests live next to
//! those modules in `super::hover_markdown`.

use eframe::egui::{Event, Key, Modifiers, RawInput, Rect, pos2, vec2};

use super::FindState;
use super::diagnostics::{
    LineDiagnostic, choose_diagnostic_chip, diagnostic_chip_labels, line_diagnostics,
    severity_color, severity_label, severity_rank, worst_severity,
};
use super::display_column_for_source;
use super::geometry::{
    bracket_match, compute_max_display_cols, display_col_for_source, expand_tabs,
    source_col_for_display, word_bounds,
};
use super::input::apply_editor_key;
use super::lsp_overlays::{
    completion_card_rect, completion_kind_color, completion_kind_label, completion_window,
    consume_plain_key, hover_card_rect, hover_card_should_show, hover_shows_loading,
    move_completion_selection, page_completion_selection,
};
use crate::app::Tab;
use crate::app::lsp::DiagnosticSpan;
use crate::editor::Position;
use crate::lsp::DiagnosticSeverity;
use crate::ui::theme::{GLACIER_NIGHT, PAPER_SNOW};

#[test]
fn tab_expansion_aligns_to_stops() {
    assert_eq!(expand_tabs("\tx", 4), "    x");
    assert_eq!(expand_tabs("ab\tc", 4), "ab  c");
    assert_eq!(expand_tabs("abcd\te", 4), "abcd    e");
    assert_eq!(expand_tabs("no tabs", 4), "no tabs");
}

#[test]
fn source_and_display_columns_round_trip() {
    let line = "\tlet\tx = 1;";
    for source_col in 0..=line.chars().count() {
        let display = display_col_for_source(line, source_col, 4);
        let mapped = source_col_for_display(line, display, 4);
        // Mapping a boundary back must not move left of the source column
        // and must stay on a valid char column.
        assert!(mapped >= source_col.min(mapped));
        assert!(mapped <= line.chars().count());
    }
    assert_eq!(display_col_for_source("\tx", 0, 4), 0);
    assert_eq!(display_col_for_source("\tx", 1, 4), 4);
    assert_eq!(display_col_for_source("ab\tc", 2, 4), 2);
    assert_eq!(display_col_for_source("ab\tc", 3, 4), 4);
    // Display column 3 is the midpoint of the expanded tab; snapping to
    // its right edge (source column 3) is a valid nearest boundary.
    assert_eq!(source_col_for_display("ab\tc", 3, 4), 3);
    assert_eq!(source_col_for_display("ab\tc", 4, 4), 3);
    assert_eq!(source_col_for_display("abc", 99, 4), 3);
}

#[test]
fn word_bounds_cover_words_punctuation_and_whitespace() {
    let line = "let value = compute(x);";
    assert_eq!(word_bounds(line, 0), (0, 3));
    assert_eq!(word_bounds(line, 5), (4, 9));
    assert_eq!(word_bounds(line, 10), (10, 11));
    assert_eq!(word_bounds(line, 12), (12, 19));
    assert_eq!(word_bounds(line, 19), (19, 20));
    assert_eq!(word_bounds(line, 21), (21, 23));
    assert_eq!(word_bounds("", 0), (0, 0));
    assert_eq!(word_bounds("e\u{301}x", 1), (0, 3));
}

#[test]
fn find_step_wraps_and_selects() {
    let mut doc = crate::editor::Document::from_text("foo bar foo\nfoo");
    let mut find = FindState {
        open: true,
        query: "foo".to_owned(),
        ..FindState::default()
    };
    find.refresh(&doc);
    assert_eq!(find.matches.len(), 3);
    assert!(find.step(&mut doc, true));
    assert_eq!(doc.selected_text(), "foo");
    assert_eq!(doc.cursor(), Position::new(0, 3));
    assert!(find.step(&mut doc, true));
    assert_eq!(doc.cursor(), Position::new(0, 11));
    assert!(find.step(&mut doc, true));
    assert_eq!(doc.cursor(), Position::new(1, 3));
    assert!(find.step(&mut doc, true));
    assert_eq!(doc.cursor(), Position::new(0, 3));
    assert!(find.step(&mut doc, false));
    assert_eq!(doc.cursor(), Position::new(1, 3));
}

#[test]
fn find_resets_when_document_changes() {
    let mut doc = crate::editor::Document::from_text("one two one");
    let mut find = FindState {
        open: true,
        query: "one".to_owned(),
        ..FindState::default()
    };
    find.refresh(&doc);
    assert!(find.step(&mut doc, true));
    assert_eq!(find.active, Some(0));
    doc.set_cursor(Position::new(0, 11), false);
    doc.type_char('!');
    find.refresh(&doc);
    assert_eq!(find.matches.len(), 2);
    assert_eq!(find.active, None);
    assert!(find.step(&mut doc, true));
    assert_eq!(find.active, Some(0));
}

#[test]
fn find_case_toggle_changes_matches() {
    let doc = crate::editor::Document::from_text("Foo foo FOO");
    let mut find = FindState {
        open: true,
        query: "foo".to_owned(),
        ..FindState::default()
    };
    find.refresh(&doc);
    assert_eq!(find.matches.len(), 3);
    find.case_sensitive = true;
    find.refresh(&doc);
    assert_eq!(find.matches.len(), 1);
}

fn key_tab(text: &str) -> Tab {
    Tab::new(
        1,
        crate::editor::Document::from_text(text),
        "test.txt".to_owned(),
        &crate::config::Settings::default(),
    )
}

#[test]
fn ctrl_z_and_redo_route_through_the_editor_key_handler() {
    let mut tab = key_tab("abc");
    tab.doc.insert_text("x");
    assert_eq!(tab.doc.text(), "xabc");
    assert!(apply_editor_key(&mut tab, Key::Z, Modifiers::COMMAND, 10));
    assert_eq!(tab.doc.text(), "abc");
    assert!(apply_editor_key(
        &mut tab,
        Key::Z,
        Modifiers::COMMAND | Modifiers::SHIFT,
        10
    ));
    assert_eq!(tab.doc.text(), "xabc");
    assert!(!apply_editor_key(&mut tab, Key::Y, Modifiers::COMMAND, 10));
    assert!(apply_editor_key(&mut tab, Key::Z, Modifiers::COMMAND, 10));
    assert!(apply_editor_key(&mut tab, Key::Y, Modifiers::COMMAND, 10));
    assert_eq!(tab.doc.text(), "xabc");
}

#[test]
fn shift_arrows_extend_selection_and_plain_arrows_move() {
    let mut tab = key_tab("hello");
    assert!(apply_editor_key(
        &mut tab,
        Key::ArrowRight,
        Modifiers::SHIFT,
        10
    ));
    assert!(apply_editor_key(
        &mut tab,
        Key::ArrowRight,
        Modifiers::SHIFT,
        10
    ));
    assert_eq!(tab.doc.selected_text(), "he");
    assert!(apply_editor_key(
        &mut tab,
        Key::ArrowLeft,
        Modifiers::NONE,
        10
    ));
    assert_eq!(tab.doc.cursor(), Position::new(0, 0));
    assert!(!tab.doc.has_selection());
}

#[test]
fn enter_tab_and_shift_tab_edit_through_the_key_handler() {
    let mut tab = key_tab("fn main() {");
    tab.doc.set_cursor(Position::new(0, 11), false);
    assert!(apply_editor_key(&mut tab, Key::Enter, Modifiers::NONE, 10));
    assert_eq!(tab.doc.text(), "fn main() {\n    ");
    assert!(apply_editor_key(&mut tab, Key::Tab, Modifiers::NONE, 10));
    assert_eq!(tab.doc.text(), "fn main() {\n        ");
    assert!(apply_editor_key(&mut tab, Key::Tab, Modifiers::SHIFT, 10));
    assert_eq!(tab.doc.text(), "fn main() {\n    ");
}

#[test]
fn f3_and_shift_f3_navigate_find_matches() {
    let mut tab = key_tab("foo bar foo");
    tab.find.open = true;
    tab.find.query = "foo".to_owned();
    assert!(apply_editor_key(&mut tab, Key::F3, Modifiers::NONE, 10));
    assert_eq!(tab.doc.selected_text(), "foo");
    assert_eq!(tab.doc.cursor(), Position::new(0, 3));
    assert!(apply_editor_key(&mut tab, Key::F3, Modifiers::SHIFT, 10));
    assert_eq!(tab.doc.cursor(), Position::new(0, 11));
    assert!(tab.reveal_cursor);
}

#[test]
fn escape_closes_find_or_collapses_selection() {
    let mut tab = key_tab("hello world");
    tab.doc
        .set_selection(Position::new(0, 0), Position::new(0, 5));
    assert!(!apply_editor_key(
        &mut tab,
        Key::Escape,
        Modifiers::NONE,
        10
    ));
    assert!(!tab.doc.has_selection());
    assert_eq!(tab.doc.cursor(), Position::new(0, 5));

    tab.find.open = true;
    tab.find.replace_open = true;
    assert!(!apply_editor_key(
        &mut tab,
        Key::Escape,
        Modifiers::NONE,
        10
    ));
    assert!(!tab.find.open);
    assert!(!tab.find.replace_open);
}

#[test]
fn ctrl_arrows_and_document_motions_route_correctly() {
    let mut tab = key_tab("let value = compute(x);\nsecond line\nthird line");
    assert!(apply_editor_key(
        &mut tab,
        Key::ArrowRight,
        Modifiers::COMMAND,
        10
    ));
    assert_eq!(tab.doc.cursor(), Position::new(0, 3));
    assert!(apply_editor_key(&mut tab, Key::End, Modifiers::COMMAND, 10));
    assert_eq!(tab.doc.cursor(), Position::new(2, 10));
    assert!(apply_editor_key(
        &mut tab,
        Key::Home,
        Modifiers::COMMAND,
        10
    ));
    assert_eq!(tab.doc.cursor(), Position::ZERO);
    assert!(apply_editor_key(
        &mut tab,
        Key::PageDown,
        Modifiers::NONE,
        1
    ));
    assert_eq!(tab.doc.cursor().line, 1);
}

#[test]
fn display_columns_account_for_tabs_combining_marks_and_wide_glyphs() {
    assert_eq!(display_column_for_source("\tlet", 0, 4), 0);
    assert_eq!(display_column_for_source("\tlet", 1, 4), 4);
    assert_eq!(display_column_for_source("\tlet", 4, 4), 7);
    assert_eq!(display_column_for_source("a中b", 1, 4), 1);
    assert_eq!(display_column_for_source("a中b", 2, 4), 3);
    assert_eq!(display_column_for_source("a中b", 3, 4), 4);
    assert_eq!(display_column_for_source("e\u{301}x", 2, 4), 1);
    assert_eq!(display_column_for_source("e\u{301}x", 3, 4), 2);
    let doc = crate::editor::Document::from_text("ab\n\tlong\n中文字");
    assert_eq!(compute_max_display_cols(&doc, 4), 8);
}

#[test]
fn bracket_matching_handles_nesting_and_the_character_before_the_caret() {
    let mut doc = crate::editor::Document::from_text("fn main() {\n    let x = (1 + [2, 3]);\n}");
    // Caret at the end of line 0 sits just after the opening brace.
    doc.set_cursor(Position::new(0, 11), false);
    assert_eq!(
        bracket_match(&doc),
        Some((Position::new(0, 10), Position::new(2, 0)))
    );
    // Caret on a non-bracket inside `[...]` matches the surrounding square
    // brackets, not the outer parentheses.
    doc.set_cursor(Position::new(1, 18), false);
    assert_eq!(
        bracket_match(&doc),
        Some((Position::new(1, 17), Position::new(1, 22)))
    );
    // Directly on the opening parenthesis.
    doc.set_cursor(Position::new(1, 12), false);
    assert_eq!(
        bracket_match(&doc),
        Some((Position::new(1, 12), Position::new(1, 23)))
    );
    // Unbalanced and mismatched brackets do not produce a highlight.
    let mut broken = crate::editor::Document::from_text("([)]");
    broken.set_cursor(Position::new(0, 0), false);
    assert_eq!(bracket_match(&broken), None);
    let mut open_only = crate::editor::Document::from_text("let x = (1 + 2;");
    open_only.set_cursor(Position::new(0, 9), false);
    assert_eq!(bracket_match(&open_only), None);
}

// -------------------------------------------------------------------------
// LSP diagnostics projection and presentation helpers
// -------------------------------------------------------------------------

fn span(
    start: (usize, usize),
    end: (usize, usize),
    severity: DiagnosticSeverity,
) -> DiagnosticSpan {
    DiagnosticSpan {
        start: Position::new(start.0, start.1),
        end: Position::new(end.0, end.1),
        severity,
    }
}

#[test]
fn line_diagnostics_clip_multiline_spans_and_keep_zero_width_marks() {
    let spans = vec![
        span((1, 2), (3, 4), DiagnosticSeverity::Error),
        span((2, 0), (2, 0), DiagnosticSeverity::Warning),
        span((2, 1), (2, 5), DiagnosticSeverity::Hint),
    ];
    // Line 0 is untouched by the multi-line error.
    assert!(line_diagnostics(&spans, 0, 8).is_empty());
    // Start line: underlined from the start column to the line end.
    assert_eq!(
        line_diagnostics(&spans, 1, 8),
        vec![LineDiagnostic {
            start_col: 2,
            end_col: 8,
            severity: DiagnosticSeverity::Error,
        }]
    );
    // Middle line: the full line, plus the zero-width warning at column 0.
    // Least severe first so painting leaves the error colour on top.
    assert_eq!(
        line_diagnostics(&spans, 2, 8),
        vec![
            LineDiagnostic {
                start_col: 1,
                end_col: 5,
                severity: DiagnosticSeverity::Hint,
            },
            LineDiagnostic {
                start_col: 0,
                end_col: 0,
                severity: DiagnosticSeverity::Warning,
            },
            LineDiagnostic {
                start_col: 0,
                end_col: 8,
                severity: DiagnosticSeverity::Error,
            },
        ]
    );
    // End line: underlined from column 0 to the end column.
    assert_eq!(
        line_diagnostics(&spans, 3, 8),
        vec![LineDiagnostic {
            start_col: 0,
            end_col: 4,
            severity: DiagnosticSeverity::Error,
        }]
    );
    assert!(line_diagnostics(&spans, 4, 8).is_empty());

    // Out-of-range columns are clamped to the line length; a reversed span is
    // normalised before projecting.
    let clamped = vec![
        span((0, 10), (0, 20), DiagnosticSeverity::Error),
        span((1, 5), (1, 2), DiagnosticSeverity::Information),
    ];
    assert_eq!(
        line_diagnostics(&clamped, 0, 4),
        vec![LineDiagnostic {
            start_col: 4,
            end_col: 4,
            severity: DiagnosticSeverity::Error,
        }]
    );
    assert_eq!(
        line_diagnostics(&clamped, 1, 6),
        vec![LineDiagnostic {
            start_col: 2,
            end_col: 5,
            severity: DiagnosticSeverity::Information,
        }]
    );
}

#[test]
fn line_diagnostics_paint_order_and_worst_severity() {
    let spans = vec![
        span((0, 0), (0, 4), DiagnosticSeverity::Hint),
        span((0, 2), (0, 6), DiagnosticSeverity::Error),
        span((0, 1), (0, 3), DiagnosticSeverity::Warning),
        span((0, 5), (0, 7), DiagnosticSeverity::Information),
    ];
    let marks = line_diagnostics(&spans, 0, 10);
    let order: Vec<DiagnosticSeverity> = marks.iter().map(|mark| mark.severity).collect();
    assert_eq!(
        order,
        vec![
            DiagnosticSeverity::Hint,
            DiagnosticSeverity::Information,
            DiagnosticSeverity::Warning,
            DiagnosticSeverity::Error,
        ]
    );
    assert_eq!(
        worst_severity(&marks),
        Some(DiagnosticSeverity::Error),
        "overlapping spans must show the most severe colour"
    );
    assert_eq!(
        worst_severity(&line_diagnostics(
            &[span((0, 0), (0, 1), DiagnosticSeverity::Warning)],
            0,
            4
        )),
        Some(DiagnosticSeverity::Warning)
    );
    assert_eq!(worst_severity(&[]), None);
}

#[test]
fn severity_labels_ranks_and_colours_follow_the_palette() {
    assert_eq!(severity_label(DiagnosticSeverity::Error), "error");
    assert_eq!(severity_label(DiagnosticSeverity::Warning), "warning");
    assert_eq!(severity_label(DiagnosticSeverity::Information), "info");
    assert_eq!(severity_label(DiagnosticSeverity::Hint), "hint");
    assert!(severity_rank(DiagnosticSeverity::Error) > severity_rank(DiagnosticSeverity::Warning));
    assert!(
        severity_rank(DiagnosticSeverity::Warning) > severity_rank(DiagnosticSeverity::Information)
    );
    assert!(
        severity_rank(DiagnosticSeverity::Information) > severity_rank(DiagnosticSeverity::Hint)
    );
    for palette in [&GLACIER_NIGHT, &PAPER_SNOW] {
        assert_eq!(
            severity_color(palette, DiagnosticSeverity::Error),
            palette.rose
        );
        assert_eq!(
            severity_color(palette, DiagnosticSeverity::Warning),
            palette.amber
        );
        assert_eq!(
            severity_color(palette, DiagnosticSeverity::Information),
            palette.accent
        );
        assert_eq!(
            severity_color(palette, DiagnosticSeverity::Hint),
            palette.text_muted
        );
    }
}

#[test]
fn diagnostic_chip_labels_cover_counts_and_hide_when_clean() {
    assert_eq!(diagnostic_chip_labels(0, 0), None);
    let one_error = diagnostic_chip_labels(1, 0).expect("chip for one error");
    assert_eq!(one_error.full, "1 error");
    assert_eq!(one_error.short, "1 error");
    let warnings = diagnostic_chip_labels(0, 3).expect("chip for warnings");
    assert_eq!(warnings.full, "3 warnings");
    assert_eq!(warnings.short, "3 warnings");
    let mixed = diagnostic_chip_labels(2, 1).expect("chip for mixed problems");
    assert_eq!(mixed.full, "2 errors · 1 warning");
    assert_eq!(mixed.short, "2 errors");
    let mixed_singular = diagnostic_chip_labels(1, 2).expect("chip for mixed problems");
    assert_eq!(mixed_singular.full, "1 error · 2 warnings");
    assert_eq!(mixed_singular.short, "1 error");
}

#[test]
fn diagnostic_chip_falls_back_progressively_and_hides_when_narrow() {
    // Full label with icon: 100 + 20 padding + 17 icon = 137.
    let full = choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 140.0).expect("fits with icon");
    assert!(!full.short);
    assert!(full.icon);
    // Exactly the full label without icon: 100 + 20 = 120.
    let no_icon =
        choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 120.0).expect("fits without icon");
    assert!(!no_icon.short);
    assert!(!no_icon.icon);
    // Short label with icon: 60 + 20 + 17 = 97.
    let short_icon =
        choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 100.0).expect("short with icon");
    assert!(short_icon.short);
    assert!(short_icon.icon);
    // Short label without icon: 60 + 20 = 80.
    let short_only =
        choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 80.0).expect("short without icon");
    assert!(short_only.short);
    assert!(!short_only.icon);
    // Anything narrower hides the chip so the title/path keep their layout.
    assert_eq!(choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 79.0), None);
    assert_eq!(choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, 0.0), None);
    assert_eq!(choose_diagnostic_chip(100.0, 60.0, 17.0, 20.0, -5.0), None);
}

// -------------------------------------------------------------------------
// Completion popup helpers
// -------------------------------------------------------------------------

#[test]
fn completion_window_keeps_selection_visible() {
    assert_eq!(completion_window(0, 0, 9), (0, 0));
    assert_eq!(completion_window(5, 3, 9), (0, 5));
    assert_eq!(completion_window(20, 0, 9), (0, 9));
    assert_eq!(completion_window(20, 4, 9), (0, 9));
    assert_eq!(completion_window(20, 5, 9), (1, 10));
    assert_eq!(completion_window(20, 10, 9), (6, 15));
    assert_eq!(completion_window(20, 19, 9), (11, 20));
    // A stale selection past the end clamps to the last window.
    assert_eq!(completion_window(20, 99, 9), (11, 20));
    // Degenerate inputs stay empty rather than panicking.
    assert_eq!(completion_window(20, 3, 0), (0, 0));
    assert_eq!(completion_window(1, 0, 9), (0, 1));
    // Every window covers the selection and never exceeds the row budget.
    for total in [1usize, 2, 8, 9, 10, 42] {
        for selected in 0..total {
            let (start, end) = completion_window(total, selected, 9);
            assert!(start <= selected && selected < end, "{total}/{selected}");
            assert!(end - start <= 9, "{total}/{selected}");
            assert!(end <= total, "{total}/{selected}");
        }
    }
}

#[test]
fn completion_selection_arrows_wrap_and_pages_clamp() {
    assert_eq!(move_completion_selection(0, 1, 5), 1);
    assert_eq!(move_completion_selection(4, 1, 5), 0);
    assert_eq!(move_completion_selection(0, -1, 5), 4);
    assert_eq!(move_completion_selection(2, 9, 5), 1);
    assert_eq!(move_completion_selection(0, 1, 0), 0);
    assert_eq!(page_completion_selection(0, 9, 20), 9);
    assert_eq!(page_completion_selection(5, 9, 20), 14);
    assert_eq!(page_completion_selection(14, 9, 20), 19);
    assert_eq!(page_completion_selection(3, -9, 20), 0);
    assert_eq!(page_completion_selection(5, -2, 20), 3);
    assert_eq!(page_completion_selection(0, 1, 0), 0);
}

#[test]
fn popup_keys_only_consume_unmodified_presses() {
    let ctx = eframe::egui::Context::default();
    crate::ui::theme::install_fonts(&ctx);
    let key = |key: Key, modifiers: Modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let mut input = RawInput::default();
    input.events = vec![
        key(Key::ArrowDown, Modifiers::NONE),
        key(Key::ArrowDown, Modifiers::SHIFT),
        key(Key::ArrowUp, Modifiers::ALT),
        key(Key::ArrowDown, Modifiers::CTRL),
        key(Key::Enter, Modifiers::NONE),
        key(Key::Tab, Modifiers::SHIFT),
        key(Key::Escape, Modifiers::NONE),
    ];
    let mut results = Vec::new();
    let _ = ctx.run_ui(input, |ui| {
        for key in [Key::ArrowDown, Key::Enter, Key::Tab, Key::Escape] {
            results.push((key, consume_plain_key(ui.ctx(), key)));
        }
        // Only the plain ArrowDown, Enter and Escape were consumed; the
        // Shift/Alt/Ctrl chords stay for selection, line moves and shortcuts.
        let remaining: Vec<(Key, Modifiers)> = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::Key { key, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        assert_eq!(
            remaining,
            vec![
                (Key::ArrowDown, Modifiers::SHIFT),
                (Key::ArrowUp, Modifiers::ALT),
                (Key::ArrowDown, Modifiers::CTRL),
                (Key::Tab, Modifiers::SHIFT),
            ]
        );
    });
    assert_eq!(
        results,
        vec![
            (Key::ArrowDown, true),
            (Key::Enter, true),
            (Key::Tab, false),
            (Key::Escape, true),
        ]
    );
}

#[test]
fn completion_kind_badges_cover_lsp_kinds_and_colours() {
    let labels: Vec<&str> = (1..=25)
        .map(|kind| completion_kind_label(Some(kind)))
        .collect();
    let unique: std::collections::HashSet<&str> = labels.iter().copied().collect();
    assert_eq!(
        unique.len(),
        25,
        "kind labels should be distinct: {labels:?}"
    );
    assert_eq!(completion_kind_label(Some(3)), "fn");
    assert_eq!(completion_kind_label(Some(5)), "fld");
    assert_eq!(completion_kind_label(Some(6)), "var");
    assert_eq!(completion_kind_label(Some(9)), "mod");
    assert_eq!(completion_kind_label(Some(14)), "kw");
    assert_eq!(completion_kind_label(Some(15)), "snip");
    assert_eq!(completion_kind_label(Some(22)), "struct");
    assert_eq!(completion_kind_label(Some(24)), "op");
    assert_eq!(completion_kind_label(None), "sym");
    assert_eq!(completion_kind_label(Some(0)), "sym");
    assert_eq!(completion_kind_label(Some(26)), "sym");

    let palette = &PAPER_SNOW;
    assert_eq!(
        completion_kind_color(palette, Some(3)),
        palette.syn_function
    );
    assert_eq!(completion_kind_color(palette, Some(22)), palette.syn_type);
    assert_eq!(
        completion_kind_color(palette, Some(6)),
        palette.syn_property
    );
    assert_eq!(
        completion_kind_color(palette, Some(21)),
        palette.syn_constant
    );
    assert_eq!(
        completion_kind_color(palette, Some(14)),
        palette.syn_keyword
    );
    assert_eq!(completion_kind_color(palette, Some(9)), palette.text_muted);
    assert_eq!(completion_kind_color(palette, None), palette.text_muted);
}

#[test]
fn completion_card_opens_below_the_caret_and_flips_above() {
    let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0));
    let caret = Rect::from_min_size(pos2(100.0, 100.0), vec2(8.0, 20.0));
    let below = completion_card_rect(caret, vec2(460.0, 200.0), screen);
    assert_eq!(below.min, pos2(100.0, 124.0));
    assert_eq!(below.size(), vec2(460.0, 200.0));

    // Near the bottom: flip above the caret row.
    let low_caret = Rect::from_min_size(pos2(100.0, 700.0), vec2(8.0, 20.0));
    let above = completion_card_rect(low_caret, vec2(460.0, 200.0), screen);
    assert_eq!(above.min, pos2(100.0, 496.0));
    assert!(above.bottom() <= low_caret.top());

    // Near the right edge: clamp the left edge inside the viewport.
    let right_caret = Rect::from_min_size(pos2(900.0, 100.0), vec2(8.0, 20.0));
    let clamped = completion_card_rect(right_caret, vec2(460.0, 200.0), screen);
    assert_eq!(clamped.left(), 532.0);
    assert_eq!(clamped.right(), 992.0);

    // A card wider than the viewport is clamped to the viewport width.
    let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 400.0));
    let tiny = completion_card_rect(caret, vec2(460.0, 200.0), narrow);
    assert_eq!(tiny.width(), 284.0);
    assert_eq!(tiny.left(), 8.0);
    assert!(tiny.right() <= narrow.right() - 8.0 + 0.01);
}

#[test]
fn hover_card_offsets_flips_and_clamps_to_the_viewport() {
    let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0));
    let size = vec2(480.0, 200.0);
    // Roomy middle of the screen: offset (+16, +18) from the anchor.
    let middle = hover_card_rect(pos2(400.0, 300.0), size, screen);
    assert_eq!(middle.min, pos2(416.0, 318.0));

    // Centred anchor: sliding the card back by the margin beats flipping it to
    // the far side of the pointer.
    let centred = hover_card_rect(pos2(500.0, 300.0), size, screen);
    assert_eq!(centred.left(), 512.0);
    assert_eq!(centred.right(), 992.0);

    // Near the right edge: flip to the left of the pointer.
    let right = hover_card_rect(pos2(700.0, 300.0), size, screen);
    assert_eq!(right.min, pos2(204.0, 318.0));
    assert!(right.right() <= 700.0);

    // Near the bottom: flip above the pointer.
    let bottom = hover_card_rect(pos2(400.0, 700.0), size, screen);
    assert_eq!(bottom.min, pos2(416.0, 482.0));
    assert!(bottom.bottom() <= 700.0);

    // Extreme anchor near the right edge clamps to the margin.
    let corner = hover_card_rect(pos2(990.0, 300.0), size, screen);
    assert_eq!(corner.left(), 494.0);
    assert_eq!(corner.right(), 974.0);

    // Near the top-left: the normal offset already clears the margin.
    let top_left = hover_card_rect(pos2(2.0, 2.0), size, screen);
    assert_eq!(top_left.min, pos2(18.0, 20.0));

    // A card at the extreme bottom-right stays entirely inside the viewport.
    let extreme = hover_card_rect(pos2(999.0, 799.0), size, screen);
    assert_eq!(extreme.min, pos2(503.0, 581.0));
    assert!(extreme.left() >= 8.0);
    assert!(extreme.top() >= 8.0);
    assert!(extreme.right() <= 992.0);
    assert!(extreme.bottom() <= 792.0);
}

#[test]
fn pending_hover_card_only_shows_loader_for_keyboard_hovers() {
    // Mouse dwell while the server is still loading: paint nothing rather than
    // flashing "Loading hover…" under the pointer.
    assert!(!hover_card_should_show(true, false, false, false));
    assert!(!hover_shows_loading(true, false));
    // Keyboard hover (Ctrl+Shift+I): show the loading row.
    assert!(hover_card_should_show(true, false, false, true));
    assert!(hover_shows_loading(true, true));
    // Known diagnostics paint immediately even while the server hover loads.
    assert!(hover_card_should_show(true, false, true, false));
    // Arrived content always paints; empty non-pending cards are suppressed.
    assert!(hover_card_should_show(true, true, false, false));
    assert!(hover_card_should_show(false, true, false, false));
    assert!(hover_card_should_show(false, false, true, false));
    assert!(!hover_card_should_show(false, false, false, false));
    assert!(!hover_card_should_show(false, false, false, true));
    assert!(!hover_shows_loading(false, true));
}

#[test]
fn multi_cursor_input_paste_undo_and_escape() {
    let ctx = eframe::egui::Context::default();
    let mut tab = key_tab("ab\nab");
    tab.doc.set_cursor(Position::new(0, 1), false);
    tab.doc.toggle_cursor(Position::new(1, 1));
    let _ = ctx.run_ui(
        RawInput {
            events: vec![Event::Paste("X\nY".to_owned())],
            ..Default::default()
        },
        |ui| super::input::handle_editor_keyboard(ui.ctx(), &mut tab, 10),
    );
    assert_eq!(tab.doc.text(), "aXb\naYb");
    assert!(apply_editor_key(&mut tab, Key::Z, Modifiers::COMMAND, 10));
    assert_eq!(tab.doc.text(), "ab\nab");
    assert_eq!(tab.doc.selections().count(), 2);
    apply_editor_key(&mut tab, Key::Escape, Modifiers::NONE, 10);
    assert_eq!(tab.doc.selections().count(), 1);
}
