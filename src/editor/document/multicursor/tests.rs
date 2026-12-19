//! Regression coverage for grouped edits and multi-selection coordinates.

use crate::editor::{Document, Motion, Position, Selection};

fn p(line: usize, column: usize) -> Position {
    Position::new(line, column)
}

#[test]
fn typing_pairs_and_undo_restore_every_cursor() {
    let mut doc = Document::from_text("ab\ncd");
    doc.set_cursor(p(0, 1), false);
    doc.toggle_cursor(p(1, 1));
    let before: Vec<_> = doc.selections().collect();
    doc.type_char('(');
    assert_eq!(doc.text(), "a()b\nc()d");
    let after: Vec<_> = doc.selections().collect();
    assert_eq!(
        after,
        vec![Selection::caret(p(1, 2)), Selection::caret(p(0, 2))]
    );
    assert!(doc.undo());
    assert_eq!(doc.text(), "ab\ncd");
    assert_eq!(doc.selections().collect::<Vec<_>>(), before);
    assert!(!doc.can_undo());
    assert!(doc.redo());
    assert_eq!(doc.text(), "a()b\nc()d");
    assert_eq!(doc.selections().collect::<Vec<_>>(), after);
}

#[test]
fn edits_on_the_same_line_map_processed_cursors() {
    let mut doc = Document::from_text("abcd");
    doc.set_cursor(p(0, 1), false);
    doc.toggle_cursor(p(0, 3));
    doc.insert_text("😀\r\n");
    assert_eq!(doc.text(), "a😀\nbc😀\nd");
    assert_eq!(
        doc.selections().collect::<Vec<_>>(),
        vec![Selection::caret(p(2, 0)), Selection::caret(p(1, 0))]
    );
    doc.backspace();
    assert_eq!(doc.text(), "a😀bc😀d");
    doc.undo();
    assert_eq!(doc.text(), "a😀\nbc😀\nd");
    doc.undo();
    assert_eq!(doc.text(), "abcd");
}

#[test]
fn column_selection_replaces_in_both_directions_and_distributes_paste() {
    let mut doc = Document::from_text("abc\nabc\nabc");
    doc.select_columns(p(0, 2), p(2, 1), 4);
    assert_eq!(doc.selected_text_all(), "b\nb\nb");
    doc.paste_text("X\r\nY\r\nZ");
    assert_eq!(doc.text(), "aXc\naYc\naZc");
    doc.undo();
    assert_eq!(doc.text(), "abc\nabc\nabc");
    assert_eq!(doc.selected_text_all(), "b\nb\nb");
    doc.cut_selections();
    assert_eq!(doc.text(), "ac\nac\nac");
    doc.undo();
    doc.insert_text("!");
    assert_eq!(doc.text(), "a!c\na!c\na!c");
}

#[test]
fn column_selection_clamps_short_lines_and_uses_display_columns() {
    let mut doc = Document::from_text("\twide\nx\n😀abc");
    doc.select_columns(p(0, 1), p(2, 3), 4);
    let mut selections: Vec<_> = doc.selections().collect();
    selections.sort_by_key(|s| s.head);
    assert_eq!(
        selections,
        vec![
            Selection::caret(p(0, 1)),
            Selection::caret(p(1, 1)),
            Selection::caret(p(2, 3))
        ]
    );
    doc.insert_text("!");
    assert_eq!(doc.text(), "\t!wide\nx!\n😀ab!c");
}

#[test]
fn unicode_deletion_is_grouped_and_deduplicates_collapsed_cursors() {
    let mut doc = Document::from_text("e\u{301}😀x");
    doc.set_cursor(p(0, 2), false);
    doc.toggle_cursor(p(0, 3));
    doc.backspace();
    assert_eq!(doc.text(), "x");
    assert_eq!(doc.selections().count(), 1);
    doc.undo();
    assert_eq!(doc.text(), "e\u{301}😀x");
    assert_eq!(doc.selections().count(), 2);
}

#[test]
fn movements_keep_independent_preferred_columns_and_escape_clears() {
    let mut doc = Document::from_text("abcdef\nx\nabcdef\nabcdef\nx\nabcdef");
    doc.set_cursor(p(0, 5), false);
    doc.toggle_cursor(p(3, 3));
    doc.move_cursor(Motion::Down, false);
    doc.move_cursor(Motion::Down, false);
    assert_eq!(
        doc.selections().collect::<Vec<_>>(),
        vec![Selection::caret(p(5, 3)), Selection::caret(p(2, 5))]
    );
    doc.set_cursor(doc.cursor(), false);
    assert_eq!(doc.selections().count(), 1);
}

#[test]
fn no_op_preserves_redo_and_cursor_toggle_removes_both_kinds() {
    let mut doc = Document::from_text("a\nb");
    doc.insert_text("z");
    doc.undo();
    doc.toggle_cursor(p(1, 0));
    doc.outdent();
    assert!(doc.can_redo());
    doc.toggle_cursor(p(1, 0));
    assert_eq!(doc.selections().count(), 1);
    doc.toggle_cursor(p(1, 0));
    doc.toggle_cursor(p(0, 0));
    assert_eq!(doc.selections().count(), 1);
}

#[test]
fn cut_leaves_empty_carets_untouched() {
    let mut doc = Document::from_text("abc\nxyz");
    doc.set_selection(p(0, 0), p(0, 2));
    doc.toggle_cursor(p(1, 2));
    doc.cut_selections();
    assert_eq!(doc.text(), "c\nxyz");
    doc.undo();
    assert_eq!(doc.text(), "abc\nxyz");
}

#[test]
fn outdent_shared_lines_once_and_keep_each_column() {
    let mut doc = Document::from_text("    abc");
    doc.set_cursor(p(0, 5), false);
    doc.toggle_cursor(p(0, 7));
    doc.outdent();
    assert_eq!(doc.text(), "abc");
    assert_eq!(
        doc.selections().collect::<Vec<_>>(),
        vec![Selection::caret(p(0, 3)), Selection::caret(p(0, 1))]
    );
    doc.undo();
    assert_eq!(doc.text(), "    abc");
    assert_eq!(doc.selections().count(), 2);
}

#[test]
fn newlines_and_forward_delete_use_each_cursor() {
    let mut doc = Document::from_text("{}\n{}");
    doc.set_cursor(p(0, 1), false);
    doc.toggle_cursor(p(1, 1));
    doc.insert_newline();
    assert_eq!(doc.text(), "{\n    \n}\n{\n    \n}");
    doc.undo();
    doc.delete_forward();
    assert_eq!(doc.text(), "{\n{");
    doc.undo();
    assert_eq!(doc.text(), "{}\n{}");
}

#[test]
fn overlap_merges_and_plain_selection_resets_extra_cursors() {
    let mut doc = Document::from_text("abcd");
    doc.set_selection(p(0, 0), p(0, 3));
    doc.toggle_cursor(p(0, 1));
    assert_eq!(doc.selections().count(), 1);
    doc.insert_text("X");
    assert_eq!(doc.text(), "Xd");
    doc.toggle_cursor(p(0, 0));
    doc.select_all();
    assert_eq!(doc.selections().count(), 1);
    assert_eq!(doc.selected_text(), "Xd");
}
