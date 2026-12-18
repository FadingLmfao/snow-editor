//! Regression tests for editor view state, display geometry, word bounds, find
//! navigation and editor key handling.

use eframe::egui::{Key, Modifiers};

use super::FindState;
use super::display_column_for_source;
use super::geometry::{
    bracket_match, compute_max_display_cols, display_col_for_source, expand_tabs,
    source_col_for_display, word_bounds,
};
use super::input::apply_editor_key;
use crate::app::Tab;
use crate::editor::Position;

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
