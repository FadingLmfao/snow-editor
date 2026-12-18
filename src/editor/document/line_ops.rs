//! Line-oriented editing commands and whole-document replacement.
//!
//! These commands operate on whole lines touched by the selection rather than
//! on the caret position: toggling line comments, moving lines up/down and
//! duplicating lines. [`Document::replace_all`] rewrites the whole document as
//! one undo step. All of them go through [`Document::apply_replace`] and adjust
//! the selection so the user keeps their place.

use super::Document;
use super::undo::ChangeKind;
use crate::editor::Position;
use crate::editor::buffer::TextBuffer;
use crate::editor::line_ending;
use crate::editor::search;
use crate::editor::selection::Selection;

impl Document {
    /// The inclusive range of lines touched by the selection (or the line of
    /// the caret for an empty selection). A selection ending at column zero of
    /// a later line does not include that final line.
    fn selected_line_range(&self) -> (usize, usize) {
        let (start, end) = self.selection.ordered();
        let mut last = end.line;
        if !self.selection.is_empty() && end.column == 0 && end.line > start.line {
            last = last.saturating_sub(1);
        }
        (start.line, last.max(start.line))
    }

    /// Toggle a line-comment token (`//`, `#`, …) on every touched line.
    /// Returns false when the selection has no non-blank line.
    ///
    /// If every non-blank line already starts with the token (after leading
    /// whitespace), the token and one optional following space are removed;
    /// otherwise the token is inserted after the existing indentation. Blank
    /// lines are left alone.
    pub fn toggle_line_comments(&mut self, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        let selection = self.selection;
        let (first, last) = self.selected_line_range();
        let token_chars = token.chars().count();
        let mut all_commented = true;
        let mut has_content = false;
        for line_index in first..=last {
            let line = self.buffer.line(line_index);
            if line.trim().is_empty() {
                continue;
            }
            has_content = true;
            if !line.trim_start().starts_with(token) {
                all_commented = false;
            }
        }
        if !has_content {
            return false;
        }

        let mut new_lines: Vec<(String, isize)> = Vec::with_capacity(last - first + 1);
        for line_index in first..=last {
            let line = self.buffer.line(line_index);
            if line.trim().is_empty() {
                new_lines.push((line.to_owned(), 0));
                continue;
            }
            let indent_chars = line
                .chars()
                .take_while(|character| *character == ' ' || *character == '\t')
                .count();
            let indent: String = line.chars().take(indent_chars).collect();
            let rest: String = line.chars().skip(indent_chars).collect();
            if all_commented {
                if let Some(after_token) = rest.strip_prefix(token) {
                    let remove_space = after_token.starts_with(' ');
                    let remaining = if remove_space {
                        &after_token[1..]
                    } else {
                        after_token
                    };
                    let removed = token_chars + usize::from(remove_space);
                    new_lines.push((format!("{indent}{remaining}"), -(removed as isize)));
                } else {
                    new_lines.push((line.to_owned(), 0));
                }
            } else {
                let added = token_chars + 1;
                new_lines.push((format!("{indent}{token} {rest}"), added as isize));
            }
        }

        let new_block = new_lines
            .iter()
            .map(|(line, _)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let range_start = Position::new(first, 0);
        let range_end = Position::new(last, self.line_len(last));
        if self.buffer.slice(range_start, range_end) == new_block {
            return false;
        }
        let adjust = |position: Position| -> Position {
            if position.line < first || position.line > last {
                return position;
            }
            let delta = new_lines[position.line - first].1;
            Position::new(
                position.line,
                (position.column as isize + delta).max(0) as usize,
            )
        };
        let after = Selection::new(adjust(selection.anchor), adjust(selection.head));
        self.apply_replace(
            range_start,
            range_end,
            &new_block,
            ChangeKind::Other,
            false,
            Some(after),
        );
        true
    }

    /// Move the touched lines up or down by one line, as a single undo step.
    /// Returns false at the document edge.
    pub fn move_lines(&mut self, up: bool) -> bool {
        let (first, last) = self.selected_line_range();
        let total = self.line_count();
        if last >= total || (up && first == 0) || (!up && last + 1 >= total) {
            return false;
        }
        let block = (first..=last)
            .map(|line_index| self.buffer.line(line_index).to_owned())
            .collect::<Vec<_>>()
            .join("\n");
        let delta: isize = if up { -1 } else { 1 };
        let (range_start, range_end, replacement) = if up {
            let previous = self.buffer.line(first - 1).to_owned();
            (
                Position::new(first - 1, 0),
                Position::new(last, self.line_len(last)),
                format!("{block}\n{previous}"),
            )
        } else {
            let next = self.buffer.line(last + 1).to_owned();
            (
                Position::new(first, 0),
                Position::new(last + 1, self.line_len(last + 1)),
                format!("{next}\n{block}"),
            )
        };
        let selection = self.selection;
        let after = if selection.is_empty() {
            let cursor = selection.head;
            let new_line = (cursor.line as isize + delta) as usize;
            let column = cursor.column.min(self.line_len(cursor.line));
            Selection::caret(Position::new(new_line, column))
        } else {
            let new_first = (first as isize + delta) as usize;
            let new_last = (last as isize + delta) as usize;
            let start = Position::new(new_first, 0);
            let end = Position::new(new_last, self.line_len(last));
            if selection.anchor <= selection.head {
                Selection::new(start, end)
            } else {
                Selection::new(end, start)
            }
        };
        self.apply_replace(
            range_start,
            range_end,
            &replacement,
            ChangeKind::Other,
            false,
            Some(after),
        );
        true
    }

    /// Duplicate the touched lines directly below themselves. With an empty
    /// selection the caret moves to the copy; an existing selection stays on
    /// the original lines.
    pub fn duplicate_lines(&mut self) -> bool {
        let (first, last) = self.selected_line_range();
        if last >= self.line_count() {
            return false;
        }
        let block = (first..=last)
            .map(|line_index| self.buffer.line(line_index).to_owned())
            .collect::<Vec<_>>()
            .join("\n");
        let insert_at = Position::new(last, self.line_len(last));
        let replacement = format!("\n{block}");
        let selection = self.selection;
        let after = if selection.is_empty() {
            let cursor = selection.head;
            let column = cursor.column.min(self.line_len(last));
            Selection::caret(Position::new(last + 1, column))
        } else {
            selection
        };
        self.apply_replace(
            insert_at,
            insert_at,
            &replacement,
            ChangeKind::Other,
            false,
            Some(after),
        );
        true
    }

    /// Replace every literal occurrence of `query`. Returns the number of
    /// replacements. The whole operation is a single undo step.
    pub fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) -> usize {
        let replacement = line_ending::normalize_newlines(replacement);
        let Some((new_text, count)) =
            search::replace_all(self.buffer.as_str(), query, &replacement, case_sensitive)
        else {
            return 0;
        };
        let old_end = self.buffer.end_position();
        let after_selection = clamp_selection_to_text(&new_text, self.selection);
        self.apply_replace(
            Position::ZERO,
            old_end,
            &new_text,
            ChangeKind::Other,
            false,
            Some(after_selection),
        );
        count
    }
}

/// Clamp a selection to valid positions in `text`.
fn clamp_selection_to_text(text: &str, selection: Selection) -> Selection {
    let buffer = TextBuffer::from_text(text);
    Selection::new(
        buffer.clamp_position(selection.anchor),
        buffer.clamp_position(selection.head),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::search::find_matches;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    #[test]
    fn toggle_line_comments_handles_single_mixed_and_blank_lines() {
        let mut doc = document("fn main() {\n    let x = 1;\n\n}");
        doc.set_cursor(Position::new(1, 6), false);
        assert!(doc.toggle_line_comments("//"));
        assert_eq!(doc.text(), "fn main() {\n    // let x = 1;\n\n}");
        assert_eq!(doc.cursor(), Position::new(1, 9));
        // Toggling again removes the token and its following space.
        assert!(doc.toggle_line_comments("//"));
        assert_eq!(doc.text(), "fn main() {\n    let x = 1;\n\n}");
        assert_eq!(doc.cursor(), Position::new(1, 6));

        // A multi-line selection comments every non-blank line; blank lines
        // stay blank. One undo step restores the whole block.
        doc.set_selection(Position::new(0, 0), Position::new(3, 1));
        assert!(doc.toggle_line_comments("//"));
        assert_eq!(doc.text(), "// fn main() {\n    // let x = 1;\n\n// }");
        assert!(doc.undo());
        assert_eq!(doc.text(), "fn main() {\n    let x = 1;\n\n}");

        // Mixed input comments the uncommented line too, and then the whole
        // block is recognised as commented when toggled back.
        let mut doc = document("// a\nb");
        doc.set_selection(Position::new(0, 0), Position::new(1, 1));
        assert!(doc.toggle_line_comments("//"));
        assert_eq!(doc.text(), "// // a\n// b");
        assert!(doc.toggle_line_comments("//"));
        assert_eq!(doc.text(), "// a\nb");
    }

    #[test]
    fn toggle_line_comments_noops_on_blank_selection_and_uses_hash_for_python() {
        let mut doc = document("   \n\t");
        doc.set_selection(Position::new(0, 0), Position::new(1, 1));
        assert!(!doc.toggle_line_comments("#"));
        assert!(!doc.is_dirty());

        let mut doc = document("def run():\n    return 1\n");
        doc.set_cursor(Position::new(1, 4), false);
        assert!(doc.toggle_line_comments("#"));
        assert_eq!(doc.text(), "def run():\n    # return 1\n");
        assert!(doc.toggle_line_comments("#"));
        assert_eq!(doc.text(), "def run():\n    return 1\n");
    }

    #[test]
    fn move_lines_swaps_with_neighbour_and_tracks_selection() {
        let mut doc = document("one\ntwo\nthree");
        doc.set_cursor(Position::new(1, 2), false);
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "two\none\nthree");
        assert_eq!(doc.cursor(), Position::new(0, 2));
        assert!(doc.move_lines(false));
        assert_eq!(doc.text(), "one\ntwo\nthree");
        assert_eq!(doc.cursor(), Position::new(1, 2));
        // At the edges nothing changes and no undo step is pushed.
        let version = doc.version();
        doc.set_cursor(Position::new(0, 1), false);
        assert!(!doc.move_lines(true));
        doc.set_cursor(Position::new(2, 1), false);
        assert!(!doc.move_lines(false));
        assert_eq!(doc.version(), version);

        // Moving a multi-line selection keeps the selection on the moved block.
        let mut doc = document("a\nb\nc\nd");
        doc.set_selection(Position::new(1, 0), Position::new(2, 1));
        assert!(doc.move_lines(false));
        assert_eq!(doc.text(), "a\nd\nb\nc");
        let (start, end) = doc.selection().ordered();
        assert_eq!((start, end), (Position::new(2, 0), Position::new(3, 1)));
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "a\nb\nc\nd");
        doc.set_selection(Position::new(1, 0), Position::new(2, 0));
        assert!(doc.move_lines(true));
        assert_eq!(doc.text(), "b\na\nc\nd");
        assert!(doc.undo());
        assert_eq!(doc.text(), "a\nb\nc\nd");
    }

    #[test]
    fn duplicate_lines_copies_selection_or_current_line() {
        let mut doc = document("let a = 1;\nlet b = 2;");
        doc.set_cursor(Position::new(0, 4), false);
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "let a = 1;\nlet a = 1;\nlet b = 2;");
        assert_eq!(doc.cursor(), Position::new(1, 4));

        let mut doc = document("a\nb\nc");
        doc.set_selection(Position::new(0, 0), Position::new(2, 0));
        assert!(doc.duplicate_lines());
        assert_eq!(doc.text(), "a\nb\na\nb\nc");
        let (start, end) = doc.selection().ordered();
        assert_eq!((start, end), (Position::new(0, 0), Position::new(2, 0)));
        assert!(doc.undo());
        assert_eq!(doc.text(), "a\nb\nc");
    }

    #[test]
    fn replace_range_and_replace_all_are_undoable() {
        let mut doc = document("foo bar foo\nfoo");
        let matches = find_matches(doc.text(), "foo", true);
        assert_eq!(matches.len(), 3);
        doc.replace_text_range(matches[0].start, matches[0].end, "baz");
        assert_eq!(doc.text(), "baz bar foo\nfoo");

        let count = doc.replace_all("foo", "qux", false);
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "baz bar qux\nqux");
        doc.undo();
        assert_eq!(doc.text(), "baz bar foo\nfoo");
        doc.undo();
        assert_eq!(doc.text(), "foo bar foo\nfoo");
    }

    #[test]
    fn replace_all_handles_dollar_signs_literally_and_keeps_selection_in_bounds() {
        let mut doc = document("aaa\nbbb");
        doc.set_selection(Position::new(1, 2), Position::new(1, 3));
        let count = doc.replace_all("aaa", "$1\\n", true);
        assert_eq!(count, 1);
        assert_eq!(doc.text(), "$1\\n\nbbb");
        let selection = doc.selection();
        assert!(selection.head.line < doc.line_count());
        assert!(selection.head.column <= doc.line_len(selection.head.line));
    }

    #[test]
    fn replace_all_returns_zero_when_no_matches() {
        let mut doc = document("hello");
        assert_eq!(doc.replace_all("zzz", "x", false), 0);
        assert_eq!(doc.text(), "hello");
        assert_eq!(doc.undo_stack.len(), 0);
    }
}
