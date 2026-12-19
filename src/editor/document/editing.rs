//! Cursor-relative text editing: insertion, bracket/quote pairing, newline
//! auto-indent, deletion and indentation commands.
//!
//! Every mutation here goes through [`Document::apply_replace`], which owns
//! undo recording, selection updates and dirty/version bookkeeping. This file
//! only decides what text replaces which range and where the caret should end
//! up. Line-oriented commands (comments, moving/duplicating lines, replace-all)
//! live in [`super::line_ops`].

use super::Document;
use super::motion::{next_grapheme_column, prev_grapheme_column};
use super::undo::ChangeKind;
use crate::editor::Position;
use crate::editor::line_ending;
use crate::editor::selection::Selection;

impl Document {
    /// Insert text at the cursor, replacing the selection. Line endings in
    /// pasted or dropped text are normalized to LF.
    pub fn insert_text(&mut self, text: &str) {
        if self.for_each_selection(|doc| doc.insert_text(text)) {
            return;
        }
        let normalized = line_ending::normalize_newlines(text);
        if normalized.is_empty() {
            return;
        }
        let (start, end) = self.selection.ordered();
        let typed_single = self.selection.is_empty()
            && normalized.chars().count() == 1
            && !normalized.contains('\n');
        let kind = if typed_single {
            ChangeKind::Insert
        } else {
            ChangeKind::Other
        };
        self.apply_replace(start, end, &normalized, kind, typed_single, None);
    }

    /// Type a single character with editor-aware pair handling:
    ///
    /// * typing a closing bracket or quote when the same character is already
    ///   at the cursor steps over it instead of duplicating it;
    /// * typing an opening bracket or a quote inserts the matching closer and
    ///   leaves the cursor between the pair;
    /// * typing an opener directly before its closer inserts only the opener;
    /// * quotes next to word characters are treated as ordinary characters so
    ///   apostrophes in prose do not spawn pairs.
    ///
    /// Normal characters go through the same path as [`Self::insert_text`] and
    /// coalesce into typing bursts in the undo stack.
    pub fn type_char(&mut self, character: char) {
        if self.for_each_selection(|doc| doc.type_char(character)) {
            return;
        }
        if self.selection.is_empty() {
            let cursor = self.cursor();
            let line_text = self.buffer.line(cursor.line);
            let next = line_text.chars().nth(cursor.column);
            let previous = if cursor.column > 0 {
                line_text.chars().nth(cursor.column - 1)
            } else {
                None
            };

            if matches!(character, ')' | ']' | '}' | '"' | '\'') && next == Some(character) {
                self.set_cursor(Position::new(cursor.line, cursor.column + 1), false);
                return;
            }

            let closing = match character {
                '(' => Some(')'),
                '[' => Some(']'),
                '{' => Some('}'),
                '"' => Some('"'),
                '\'' => Some('\''),
                _ => None,
            };
            if let Some(closer) = closing {
                let is_quote = matches!(character, '"' | '\'');
                let quote_allowed = !is_quote
                    || (!next.is_some_and(|next| next.is_alphanumeric() || next == character)
                        && !previous.is_some_and(|previous| previous.is_alphanumeric()));
                if quote_allowed {
                    if next == Some(closer) {
                        // The closer is already there: insert only the opener.
                        self.insert_text(&character.to_string());
                    } else {
                        let pair = format!("{character}{closer}");
                        let after = Selection::caret(Position::new(cursor.line, cursor.column + 1));
                        self.apply_replace(
                            cursor,
                            cursor,
                            &pair,
                            ChangeKind::Other,
                            false,
                            Some(after),
                        );
                    }
                    return;
                }
            }
        }
        self.insert_text(&character.to_string());
    }

    /// Insert a newline with bracket- and indentation-aware behaviour:
    ///
    /// * the new line inherits the current line's leading whitespace;
    /// * lines ending in `{`, `(`, `[` (or `:` when enabled) gain one indent;
    /// * pressing Enter between a pair like `{|}` opens a blank indented line
    ///   with the closing brace on its own line.
    pub fn insert_newline(&mut self) {
        if self.for_each_selection(|doc| doc.insert_newline()) {
            return;
        }
        let (start, end) = self.selection.ordered();
        let had_selection = !self.selection.is_empty();
        let line_text = self.buffer.line(start.line);
        let prefix: String = line_text.chars().take(start.column).collect();
        let base_indent: String = prefix
            .chars()
            .take_while(|character| *character == ' ' || *character == '\t')
            .collect();
        let trimmed_before = prefix.trim_end();
        let last_before = trimmed_before.chars().last();
        let opens_block = matches!(last_before, Some('{') | Some('(') | Some('['))
            || (self.colon_indent && last_before == Some(':'));
        let closer = match last_before {
            Some('{') => Some('}'),
            Some('(') => Some(')'),
            Some('[') => Some(']'),
            _ => None,
        };
        let extra_unit = if base_indent.contains('\t') || self.indent_with_tabs {
            "\t".to_owned()
        } else {
            " ".repeat(self.indent_width)
        };
        let extra = if opens_block { extra_unit.as_str() } else { "" };

        let next_char = if !had_selection {
            line_text.chars().nth(start.column)
        } else {
            None
        };
        let split_pair = closer.is_some() && next_char == closer;

        let mut insertion = format!("\n{base_indent}{extra}");
        let mut after = None;
        if split_pair {
            insertion.push('\n');
            insertion.push_str(&base_indent);
            let column = base_indent.chars().count() + extra.chars().count();
            after = Some(Selection::caret(Position::new(start.line + 1, column)));
        }

        self.apply_replace(start, end, &insertion, ChangeKind::Other, false, after);
    }

    /// Delete the character before the cursor, or the selection if there is
    /// one. At the start of a line this joins it with the previous line.
    pub fn backspace(&mut self) {
        if self.for_each_selection(|doc| doc.backspace()) {
            return;
        }
        if !self.selection.is_empty() {
            let (start, end) = self.selection.ordered();
            self.apply_replace(start, end, "", ChangeKind::Other, false, None);
            return;
        }
        let cursor = self.cursor();
        if cursor == Position::ZERO {
            return;
        }
        if cursor.column > 0 {
            let line_text = self.buffer.line(cursor.line);
            let previous_column = prev_grapheme_column(line_text, cursor.column);
            let start = Position::new(cursor.line, previous_column);
            let single_char = cursor.column - previous_column == 1
                && line_text
                    .chars()
                    .nth(previous_column)
                    .is_some_and(|c| c != '\n');
            let kind = if single_char {
                ChangeKind::Backspace
            } else {
                ChangeKind::Other
            };
            self.apply_replace(start, cursor, "", kind, single_char, None);
        } else {
            let previous_line = cursor.line - 1;
            let previous_end = Position::new(previous_line, self.line_len(previous_line));
            self.apply_replace(previous_end, cursor, "", ChangeKind::Other, false, None);
        }
    }

    /// Delete the character after the cursor, or the selection if there is one.
    pub fn delete_forward(&mut self) {
        if self.for_each_selection(|doc| doc.delete_forward()) {
            return;
        }
        if !self.selection.is_empty() {
            let (start, end) = self.selection.ordered();
            self.apply_replace(start, end, "", ChangeKind::Other, false, None);
            return;
        }
        let cursor = self.cursor();
        let line_len = self.line_len(cursor.line);
        if cursor.column < line_len {
            let line_text = self.buffer.line(cursor.line);
            let next_column = next_grapheme_column(line_text, cursor.column);
            let end = Position::new(cursor.line, next_column);
            self.apply_replace(cursor, end, "", ChangeKind::Other, false, None);
        } else if cursor.line + 1 < self.line_count() {
            let end = Position::new(cursor.line + 1, 0);
            self.apply_replace(cursor, end, "", ChangeKind::Other, false, None);
        }
    }

    /// Tab: inserts indentation at an empty cursor, or indents all touched
    /// lines when there is a selection.
    pub fn indent(&mut self) {
        if self.for_each_selection(|doc| doc.indent()) {
            return;
        }
        if !self.selection.is_empty() {
            self.reindent_lines(true);
            return;
        }
        let cursor = self.cursor();
        let insertion = if self.indent_with_tabs {
            "\t".to_owned()
        } else {
            let offset = cursor.column % self.indent_width;
            let count = if offset == 0 {
                self.indent_width
            } else {
                self.indent_width - offset
            };
            " ".repeat(count)
        };
        self.apply_replace(cursor, cursor, &insertion, ChangeKind::Other, false, None);
    }

    /// Shift+Tab: removes one level of indentation from the touched line(s).
    pub fn outdent(&mut self) {
        if self.for_each_selection(|doc| doc.outdent()) {
            return;
        }
        self.reindent_lines(false);
    }

    /// Add or remove one indentation level on every line touched by the
    /// selection (or the current line for an empty selection) as one undo step.
    fn reindent_lines(&mut self, indent: bool) {
        let selection = self.selection;
        let has_selection = !selection.is_empty();
        let (start, end) = selection.ordered();
        let first = start.line;
        let mut last = if has_selection { end.line } else { start.line };
        // A selection ending at column 0 of a later line does not include that line.
        if has_selection && end.column == 0 && end.line > start.line {
            last = last.saturating_sub(1);
        }
        if first > last {
            return;
        }
        if self.editing_multiple {
            for line in (first..=last).rev() {
                if !self.reindented_lines.insert(line) {
                    continue;
                }
                let removed = if indent {
                    0
                } else {
                    leading_whitespace_removed(self.line(line), self.indent_width)
                };
                let insertion = if indent {
                    self.indent_unit()
                } else {
                    String::new()
                };
                if removed == 0 && insertion.is_empty() {
                    continue;
                }
                let delta = insertion.chars().count() as isize - removed as isize;
                let adjust = |p: Position| {
                    if p.line == line {
                        Position::new(line, p.column.saturating_add_signed(delta))
                    } else {
                        p
                    }
                };
                let after =
                    Selection::new(adjust(self.selection.anchor), adjust(self.selection.head));
                self.apply_replace(
                    Position::new(line, 0),
                    Position::new(line, removed),
                    &insertion,
                    ChangeKind::Other,
                    false,
                    Some(after),
                );
            }
            return;
        }
        let unit = self.indent_unit();
        let unit_chars = unit.chars().count();

        let mut new_block = String::new();
        let mut deltas: Vec<isize> = Vec::with_capacity(last - first + 1);
        for line_index in first..=last {
            if line_index > first {
                new_block.push('\n');
            }
            let line_text = self.buffer.line(line_index);
            if indent {
                new_block.push_str(&unit);
                new_block.push_str(line_text);
                deltas.push(unit_chars as isize);
            } else {
                let removed = leading_whitespace_removed(line_text, self.indent_width);
                // `removed` is a count of chars; slice by char index.
                let rest: String = line_text.chars().skip(removed).collect();
                new_block.push_str(&rest);
                deltas.push(-(removed as isize));
            }
        }

        let range_start = Position::new(first, 0);
        let range_end = Position::new(last, self.line_len(last));
        if self.buffer.slice(range_start, range_end) == new_block {
            // Outdenting an unindented line is a true no-op: it must not mark
            // the document dirty or push an undo step.
            return;
        }
        let adjust = |position: Position| -> Position {
            if position.line < first || position.line > last {
                return position;
            }
            let delta = deltas[position.line - first];
            let column = (position.column as isize + delta).max(0) as usize;
            Position::new(position.line, column)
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
    }

    /// Replace `[start, end)` with literal text as a single undo step.
    /// Returns false if the range is empty and the replacement is empty.
    pub fn replace_text_range(
        &mut self,
        start: Position,
        end: Position,
        replacement: &str,
    ) -> bool {
        let start = self.clamp_position(start);
        let end = self.clamp_position(end);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let normalized = line_ending::normalize_newlines(replacement);
        if start == end && normalized.is_empty() {
            return false;
        }
        self.apply_replace(start, end, &normalized, ChangeKind::Other, false, None);
        true
    }
}

/// Number of leading characters belonging to one indentation level, counting
/// either one tab or up to `tab_width` spaces.
fn leading_whitespace_removed(line: &str, tab_width: usize) -> usize {
    let mut removed = 0;
    for character in line.chars() {
        match character {
            '\t' if removed == 0 => return 1,
            ' ' if removed < tab_width => removed += 1,
            _ => break,
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    fn selection_text(document: &Document) -> String {
        document.selected_text()
    }

    #[test]
    fn insert_replaces_selection() {
        let mut doc = document("hello world");
        doc.set_selection(Position::new(0, 6), Position::new(0, 11));
        assert_eq!(selection_text(&doc), "world");
        doc.insert_text("there");
        assert_eq!(doc.text(), "hello there");
        assert!(!doc.has_selection());
        assert_eq!(doc.cursor(), Position::new(0, 11));
    }

    #[test]
    fn backspace_and_forward_delete_handle_line_joins() {
        let mut doc = document("one\ntwo\nthree");
        doc.set_cursor(Position::new(1, 0), false);
        doc.backspace();
        assert_eq!(doc.text(), "onetwo\nthree");
        assert_eq!(doc.cursor(), Position::new(0, 3));

        let mut doc = document("one\ntwo");
        doc.set_cursor(Position::new(0, 3), false);
        doc.delete_forward();
        assert_eq!(doc.text(), "onetwo");
        assert_eq!(doc.cursor(), Position::new(0, 3));

        doc.delete_forward();
        assert_eq!(doc.text(), "onewo");
        assert_eq!(doc.cursor(), Position::new(0, 3));
    }

    #[test]
    fn backspace_deletes_whole_grapheme() {
        let mut doc = document("e\u{301}x");
        doc.set_cursor(Position::new(0, 2), false);
        doc.backspace();
        assert_eq!(doc.text(), "x");
        assert_eq!(doc.cursor(), Position::ZERO);

        let mut doc = document("a👨‍👩‍👧‍👦b");
        let family_chars = "👨‍👩‍👧‍👦".chars().count();
        doc.set_cursor(Position::new(0, 1 + family_chars), false);
        doc.backspace();
        assert_eq!(doc.text(), "ab");
    }

    #[test]
    fn newline_auto_indents_and_keeps_leading_whitespace() {
        let mut doc = document("fn main() {\n    let x = 1;");
        doc.set_cursor(Position::new(1, 14), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "fn main() {\n    let x = 1;\n    ");
        assert_eq!(doc.cursor(), Position::new(2, 4));
        // Newline is its own undo step, including the inserted indent.
        doc.undo();
        assert_eq!(doc.text(), "fn main() {\n    let x = 1;");
    }

    #[test]
    fn newline_after_opener_adds_extra_indent() {
        let mut doc = document("fn main() {");
        doc.set_cursor(Position::new(0, 11), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "fn main() {\n    ");
        assert_eq!(doc.cursor(), Position::new(1, 4));
    }

    #[test]
    fn newline_between_braces_opens_a_blank_middle_line() {
        let mut doc = document("if ready {}");
        doc.set_cursor(Position::new(0, 10), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "if ready {\n    \n}");
        assert_eq!(doc.cursor(), Position::new(1, 4));
        doc.undo();
        assert_eq!(doc.text(), "if ready {}");
        assert_eq!(doc.cursor(), Position::new(0, 10));
    }

    #[test]
    fn colon_indent_is_opt_in() {
        let mut doc = document("if ready:");
        doc.set_cursor(Position::new(0, 9), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "if ready:\n");

        let mut doc = document("if ready:");
        doc.set_colon_indent(true);
        doc.set_cursor(Position::new(0, 9), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "if ready:\n    ");
    }

    #[test]
    fn newline_copies_tab_indentation_style() {
        let mut doc = document("\tif x {");
        doc.set_cursor(Position::new(0, 7), false);
        doc.insert_newline();
        assert_eq!(doc.text(), "\tif x {\n\t\t");
        assert_eq!(doc.cursor(), Position::new(1, 2));
    }

    #[test]
    fn tab_inserts_to_next_tab_stop_and_outdents_current_line() {
        let mut doc = document("ab");
        doc.set_cursor(Position::new(0, 1), false);
        doc.indent();
        assert_eq!(doc.text(), "a   b");
        assert_eq!(doc.cursor(), Position::new(0, 4));
        doc.undo();
        assert_eq!(doc.text(), "ab");

        let mut doc = document("    indented\n  two");
        doc.set_cursor(Position::new(1, 4), false);
        doc.outdent();
        assert_eq!(doc.text(), "    indented\ntwo");
        assert_eq!(doc.cursor(), Position::new(1, 2));

        let mut doc = document("    indented");
        doc.set_cursor(Position::new(0, 1), false);
        doc.outdent();
        assert_eq!(doc.text(), "indented");
        assert_eq!(doc.cursor(), Position::new(0, 0));
    }

    #[test]
    fn tab_indents_selected_lines_as_one_undo_step() {
        let mut doc = document("a\nb\nc");
        // Select from line 0 col 0 through the start of line 2: line 2 is excluded.
        doc.set_selection(Position::new(0, 0), Position::new(2, 0));
        doc.indent();
        assert_eq!(doc.text(), "    a\n    b\nc");
        assert_eq!(
            doc.selection(),
            Selection::new(Position::new(0, 4), Position::new(2, 0))
        );
        assert_eq!(doc.undo_stack.len(), 1);
        doc.undo();
        assert_eq!(doc.text(), "a\nb\nc");
        assert_eq!(
            doc.selection(),
            Selection::new(Position::new(0, 0), Position::new(2, 0))
        );
    }

    #[test]
    fn outdent_selection_handles_tabs_and_short_indent() {
        let mut doc = document("\ta\n  b\nc");
        doc.set_selection(Position::new(0, 0), Position::new(2, 1));
        doc.outdent();
        assert_eq!(doc.text(), "a\nb\nc");
        assert_eq!(
            doc.selection(),
            Selection::new(Position::new(0, 0), Position::new(2, 1))
        );

        // Tabs mode adds one tab per selected line.
        let mut doc = document("x\ny");
        doc.set_indent(4, true);
        doc.set_selection(Position::new(0, 0), Position::new(1, 1));
        doc.indent();
        assert_eq!(doc.text(), "\tx\n\ty");
        doc.outdent();
        assert_eq!(doc.text(), "x\ny");
    }

    #[test]
    fn outdenting_an_unindented_line_is_a_true_noop() {
        let mut doc = document("fn main() {}");
        doc.set_cursor(Position::new(0, 4), false);
        let version = doc.version();
        doc.outdent();
        assert!(
            !doc.is_dirty(),
            "no-op outdent must not mark the document dirty"
        );
        assert_eq!(doc.version(), version);
        assert_eq!(doc.cursor(), Position::new(0, 4));
        assert!(!doc.undo(), "no-op outdent must not push an undo step");
        assert_eq!(doc.text(), "fn main() {}");
    }

    #[test]
    fn tab_with_tabs_mode_inserts_a_tab() {
        let mut doc = document("");
        doc.set_indent(4, true);
        doc.indent();
        assert_eq!(doc.text(), "\t");
        assert_eq!(doc.cursor(), Position::new(0, 1));
    }

    #[test]
    fn unicode_editing_keeps_positions_consistent() {
        let mut doc = document("const café = \"🦀\";");
        let line = doc.line(0).to_owned();
        let crab_col = line
            .chars()
            .position(|character| character == '🦀')
            .unwrap();
        doc.set_selection(Position::new(0, crab_col), Position::new(0, crab_col + 1));
        assert_eq!(doc.selected_text(), "🦀");
        doc.insert_text("❄️");
        assert_eq!(doc.text(), "const café = \"❄️\";");
        assert_eq!(doc.undo_stack.len(), 1);
        doc.undo();
        assert_eq!(doc.text(), "const café = \"🦀\";");
    }

    #[test]
    fn type_char_pairs_brackets_and_quotes() {
        let mut doc = document("");
        doc.type_char('(');
        assert_eq!(doc.text(), "()");
        assert_eq!(doc.cursor(), Position::new(0, 1));
        doc.type_char(')');
        assert_eq!(doc.text(), "()");
        assert_eq!(doc.cursor(), Position::new(0, 2));

        let mut doc = document("");
        doc.type_char('"');
        assert_eq!(doc.text(), "\"\"");
        assert_eq!(doc.cursor(), Position::new(0, 1));
        doc.type_char('"');
        assert_eq!(doc.text(), "\"\"");
        assert_eq!(doc.cursor(), Position::new(0, 2));
    }

    #[test]
    fn type_char_does_not_double_close_or_pair_apostrophes_in_words() {
        // Existing closer: only the opener is inserted.
        let mut doc = document(")");
        doc.type_char('(');
        assert_eq!(doc.text(), "()");
        assert_eq!(doc.cursor(), Position::new(0, 1));

        // Apostrophe after a letter stays a single character.
        let mut doc = document("don");
        doc.set_cursor(Position::new(0, 3), false);
        doc.type_char('\'');
        assert_eq!(doc.text(), "don'");
        doc.type_char('t');
        assert_eq!(doc.text(), "don't");

        // Quote immediately before a word is not auto-closed.
        let mut doc = document("word");
        doc.type_char('"');
        assert_eq!(doc.text(), "\"word");
        assert_eq!(doc.cursor(), Position::new(0, 1));
    }
}
