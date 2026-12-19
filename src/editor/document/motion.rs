//! Cursor and selection movement: [`Motion`] resolution and preferred-column
//! tracking for vertical movement.
//!
//! Grapheme- and word-boundary helpers live here because they define how
//! cursor movement steps through text; editing borrows the grapheme helpers so
//! backspace and forward-delete also remove whole graphemes. Key bindings and
//! page sizes stay in the UI; the document owns the resulting movement.

use unicode_segmentation::UnicodeSegmentation;

use super::Document;
use crate::editor::Position;
use crate::editor::position;
use crate::editor::selection::{Motion, Selection};

impl Document {
    /// Move the cursor, optionally extending the selection from the anchor.
    pub fn set_cursor(&mut self, position: Position, extend: bool) {
        if !self.editing_multiple {
            self.secondary.clear();
            self.multiple_goals.clear();
        }
        let position = self.clamp_position(position);
        self.selection.head = position;
        if !extend {
            self.selection.anchor = position;
        }
        self.desired_column = None;
    }

    /// Set both ends of the selection, clamped to the document.
    pub fn set_selection(&mut self, anchor: Position, head: Position) {
        if !self.editing_multiple {
            self.secondary.clear();
            self.multiple_goals.clear();
        }
        self.selection = self.clamp_selection(Selection::new(anchor, head));
        self.desired_column = None;
    }

    pub fn select_all(&mut self) {
        if !self.editing_multiple {
            self.secondary.clear();
            self.multiple_goals.clear();
        }
        self.selection = Selection::new(Position::ZERO, self.end_position());
        self.desired_column = None;
    }

    /// Move according to a [`Motion`], optionally extending the selection.
    pub fn move_cursor(&mut self, motion: Motion, extend: bool) {
        if !self.editing_multiple && !self.secondary.is_empty() {
            let goals = std::mem::take(&mut self.multiple_goals);
            let mut updated = std::collections::BTreeMap::new();
            self.for_each_selection(|doc| {
                doc.desired_column = goals.get(&doc.cursor()).copied();
                doc.move_cursor(motion, extend);
                if let Some(goal) = doc.desired_column {
                    updated.insert(doc.cursor(), goal);
                }
            });
            self.multiple_goals = updated;
            return;
        }
        let old_cursor = self.cursor();

        // Without Shift, Left/Right collapse a selection to its relevant edge.
        if !extend && !self.selection.is_empty() {
            match motion {
                Motion::Left => {
                    let (start, _) = self.selection.ordered();
                    self.set_cursor(start, false);
                    return;
                }
                Motion::Right => {
                    let (_, end) = self.selection.ordered();
                    self.set_cursor(end, false);
                    return;
                }
                _ => {}
            }
        }

        let line_len = |line: usize| self.buffer.line_char_len(line);
        let last_line = self.buffer.line_count().saturating_sub(1);
        let vertical = matches!(
            motion,
            Motion::Up | Motion::Down | Motion::PageUp(_) | Motion::PageDown(_)
        );
        let goal_column = if vertical {
            self.desired_column.unwrap_or(old_cursor.column)
        } else {
            old_cursor.column
        };

        let target = match motion {
            Motion::Left => {
                if old_cursor.column > 0 {
                    let line = self.buffer.line(old_cursor.line);
                    Position::new(
                        old_cursor.line,
                        prev_grapheme_column(line, old_cursor.column),
                    )
                } else if old_cursor.line > 0 {
                    let line = old_cursor.line - 1;
                    Position::new(line, line_len(line))
                } else {
                    Position::ZERO
                }
            }
            Motion::Right => {
                let line = self.buffer.line(old_cursor.line);
                if old_cursor.column < line_len(old_cursor.line) {
                    Position::new(
                        old_cursor.line,
                        next_grapheme_column(line, old_cursor.column),
                    )
                } else if old_cursor.line < last_line {
                    Position::new(old_cursor.line + 1, 0)
                } else {
                    Position::new(old_cursor.line, line_len(old_cursor.line))
                }
            }
            Motion::Up => {
                let line = old_cursor.line.saturating_sub(1);
                Position::new(line, goal_column.min(line_len(line)))
            }
            Motion::Down => {
                let line = (old_cursor.line + 1).min(last_line);
                Position::new(line, goal_column.min(line_len(line)))
            }
            Motion::WordLeft => {
                let line_text = self.buffer.line(old_cursor.line);
                let column = word_left_column(line_text, old_cursor.column);
                if column == 0 && old_cursor.column > 0 {
                    Position::new(old_cursor.line, 0)
                } else if column == 0 && old_cursor.column == 0 && old_cursor.line > 0 {
                    let line = old_cursor.line - 1;
                    Position::new(line, line_len(line))
                } else {
                    Position::new(old_cursor.line, column)
                }
            }
            Motion::WordRight => {
                let line_text = self.buffer.line(old_cursor.line);
                let column = word_right_column(line_text, old_cursor.column);
                if column == line_len(old_cursor.line)
                    && old_cursor.column < line_len(old_cursor.line)
                {
                    Position::new(old_cursor.line, column)
                } else if column == line_len(old_cursor.line)
                    && old_cursor.column == line_len(old_cursor.line)
                    && old_cursor.line < last_line
                {
                    Position::new(old_cursor.line + 1, 0)
                } else {
                    Position::new(old_cursor.line, column)
                }
            }
            Motion::Home => {
                let line_text = self.buffer.line(old_cursor.line);
                let first = first_non_whitespace_column(line_text);
                if !extend && old_cursor.column == first && first > 0 {
                    Position::new(old_cursor.line, 0)
                } else {
                    Position::new(old_cursor.line, first)
                }
            }
            Motion::End => Position::new(old_cursor.line, line_len(old_cursor.line)),
            Motion::DocStart => Position::ZERO,
            Motion::DocEnd => self.end_position(),
            Motion::PageUp(rows) => {
                let line = old_cursor.line.saturating_sub(rows);
                Position::new(line, goal_column.min(line_len(line)))
            }
            Motion::PageDown(rows) => {
                let line = old_cursor.line.saturating_add(rows).min(last_line);
                Position::new(line, goal_column.min(line_len(line)))
            }
            Motion::GotoLine(line) => Position::new(line.min(last_line), 0),
        };

        let target = self.clamp_position(target);
        if vertical {
            self.desired_column = Some(goal_column);
        } else {
            self.desired_column = None;
        }
        self.selection.head = target;
        if !extend {
            self.selection.anchor = target;
        }
    }
}

/// Column just before the grapheme that ends at `column`, clamped to 0.
///
/// A column inside a grapheme (for example between a base character and its
/// combining mark) steps to the start of that grapheme. Shared with editing so
/// backspace deletes whole graphemes.
pub(super) fn prev_grapheme_column(text: &str, column: usize) -> usize {
    let end_byte = position::column_to_byte(text, column);
    let prefix = &text[..end_byte];
    prefix
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(byte, _)| text[..byte].chars().count())
}

/// Column just after the grapheme that starts at `column`.
///
/// Returns `column` at the end of the text. Shared with editing so
/// forward-delete removes whole graphemes.
pub(super) fn next_grapheme_column(text: &str, column: usize) -> usize {
    let start_byte = position::column_to_byte(text, column);
    let suffix = &text[start_byte..];
    suffix
        .graphemes(true)
        .next()
        .map_or(column, |grapheme| column + grapheme.chars().count())
}

fn first_non_whitespace_column(line: &str) -> usize {
    line.chars()
        .take_while(|character| character.is_whitespace())
        .count()
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn word_left_column(line: &str, column: usize) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut index = column.min(chars.len());
    if index == 0 {
        return 0;
    }
    if is_word_char(chars[index - 1]) {
        while index > 0 && is_word_char(chars[index - 1]) {
            index -= 1;
        }
    } else {
        while index > 0 && !is_word_char(chars[index - 1]) {
            index -= 1;
        }
        while index > 0 && is_word_char(chars[index - 1]) {
            index -= 1;
        }
    }
    index
}

fn word_right_column(line: &str, column: usize) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut index = column.min(chars.len());
    if index >= chars.len() {
        return chars.len();
    }
    if is_word_char(chars[index]) {
        while index < chars.len() && is_word_char(chars[index]) {
            index += 1;
        }
    } else {
        while index < chars.len() && !is_word_char(chars[index]) {
            index += 1;
        }
        while index < chars.len() && is_word_char(chars[index]) {
            index += 1;
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    #[test]
    fn cursor_movement_across_lines_and_graphemes() {
        let mut doc = document("ab\ncde");
        doc.set_cursor(Position::new(0, 2), false);
        doc.move_cursor(Motion::Right, false);
        assert_eq!(doc.cursor(), Position::new(1, 0));
        doc.move_cursor(Motion::Left, false);
        assert_eq!(doc.cursor(), Position::new(0, 2));
        doc.move_cursor(Motion::DocEnd, false);
        assert_eq!(doc.cursor(), Position::new(1, 3));
        doc.move_cursor(Motion::DocStart, false);
        assert_eq!(doc.cursor(), Position::ZERO);
    }

    #[test]
    fn shift_arrow_extends_and_collapses_selection() {
        let mut doc = document("hello");
        doc.set_cursor(Position::new(0, 1), false);
        doc.move_cursor(Motion::Right, true);
        doc.move_cursor(Motion::Right, true);
        assert_eq!(
            doc.selection(),
            Selection::new(Position::new(0, 1), Position::new(0, 3))
        );
        assert_eq!(doc.selected_text(), "el");

        // Left without shift collapses to selection start.
        doc.move_cursor(Motion::Left, false);
        assert_eq!(doc.cursor(), Position::new(0, 1));
        assert!(!doc.has_selection());

        // Right without shift collapses to selection end.
        doc.set_selection(Position::new(0, 1), Position::new(0, 4));
        doc.move_cursor(Motion::Right, false);
        assert_eq!(doc.cursor(), Position::new(0, 4));
        assert!(!doc.has_selection());
    }

    #[test]
    fn vertical_movement_remembers_preferred_column() {
        let mut doc = document("abcd\nx\nabcdef");
        doc.set_cursor(Position::new(0, 4), false);
        doc.move_cursor(Motion::Down, false);
        assert_eq!(doc.cursor(), Position::new(1, 1));
        doc.move_cursor(Motion::Down, false);
        assert_eq!(doc.cursor(), Position::new(2, 4));
        doc.move_cursor(Motion::Up, false);
        assert_eq!(doc.cursor(), Position::new(1, 1));
        doc.move_cursor(Motion::Up, false);
        assert_eq!(doc.cursor(), Position::new(0, 4));
        // Horizontal movement resets the preferred column.
        doc.move_cursor(Motion::Left, false);
        doc.move_cursor(Motion::Down, false);
        assert_eq!(doc.cursor(), Position::new(1, 1));
    }

    #[test]
    fn home_toggles_between_first_non_whitespace_and_column_zero() {
        let mut doc = document("    fn main() {}");
        doc.set_cursor(Position::new(0, 12), false);
        doc.move_cursor(Motion::Home, false);
        assert_eq!(doc.cursor(), Position::new(0, 4));
        doc.move_cursor(Motion::Home, false);
        assert_eq!(doc.cursor(), Position::ZERO);
        doc.move_cursor(Motion::End, false);
        assert_eq!(doc.cursor(), Position::new(0, 16));
    }

    #[test]
    fn word_movement_jumps_between_words() {
        let mut doc = document("let value = compute(x);");
        doc.set_cursor(Position::ZERO, false);
        doc.move_cursor(Motion::WordRight, false);
        assert_eq!(doc.cursor(), Position::new(0, 3));
        doc.move_cursor(Motion::WordRight, false);
        assert_eq!(doc.cursor(), Position::new(0, 9));
        doc.move_cursor(Motion::WordRight, false);
        assert_eq!(doc.cursor(), Position::new(0, 19));
        doc.move_cursor(Motion::WordRight, false);
        assert_eq!(doc.cursor(), Position::new(0, 21));
        doc.move_cursor(Motion::WordLeft, false);
        assert_eq!(doc.cursor(), Position::new(0, 20));
        doc.move_cursor(Motion::WordLeft, false);
        assert_eq!(doc.cursor(), Position::new(0, 12));
        doc.move_cursor(Motion::WordLeft, false);
        assert_eq!(doc.cursor(), Position::new(0, 4));
        doc.move_cursor(Motion::WordLeft, false);
        assert_eq!(doc.cursor(), Position::new(0, 0));
    }

    #[test]
    fn page_and_goto_line_motions() {
        let text = (0..10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut doc = document(&text);
        doc.set_cursor(Position::new(0, 3), false);
        doc.move_cursor(Motion::PageDown(4), false);
        assert_eq!(doc.cursor(), Position::new(4, 3));
        doc.move_cursor(Motion::PageUp(2), false);
        assert_eq!(doc.cursor(), Position::new(2, 3));
        doc.move_cursor(Motion::GotoLine(9), false);
        assert_eq!(doc.cursor(), Position::new(9, 0));
        doc.move_cursor(Motion::GotoLine(99), false);
        assert_eq!(doc.cursor(), Position::new(9, 0));
    }
}
