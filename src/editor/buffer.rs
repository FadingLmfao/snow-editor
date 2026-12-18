//! A flat, UTF-8 text buffer with a cached line index.
//!
//! The buffer stores text exactly as edited (LF line endings only) and keeps a
//! sorted vector of line-start byte offsets. Positions are `(line, char column)`
//! pairs, which keeps UI math independent of UTF-8 byte lengths while the buffer
//! handles the conversions. Edits are deliberately simple: replacing a range
//! rebuilds the line index in one linear pass. For editor-sized files this is
//! well under a millisecond; the expensive part of editing (layout) only runs
//! for visible lines.
//!
//! Document-level position/byte conversions live in [`super::position`]; this
//! module keeps the cached line index and delegates the line-local arithmetic
//! to it, so the conversion rules have a single owner. The whole-document
//! rules for other coordinate spaces (UTF-16, display columns) live there too.

use super::Position;
use super::position::{byte_to_column, column_to_byte};

/// Line terminators are normalized to LF by the owning document before
/// construction, which keeps the line index a simple newline scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextBuffer {
    text: String,
    /// Byte offset of the start of every line. Always non-empty and starts at 0.
    line_starts: Vec<usize>,
}

impl TextBuffer {
    pub fn from_text(text: &str) -> Self {
        let line_starts = compute_line_starts(text);
        Self {
            text: text.to_owned(),
            line_starts,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Number of logical lines. A trailing newline creates a final empty line,
    /// matching how every mainstream editor models it.
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line(&self, index: usize) -> &str {
        if index >= self.line_starts.len() {
            return "";
        }
        let start = self.line_starts[index];
        let end = if index + 1 < self.line_starts.len() {
            // Exclude the '\n' that terminates this line.
            self.line_starts[index + 1] - 1
        } else {
            self.text.len()
        };
        &self.text[start..end]
    }

    /// Length of a line in Unicode scalar values.
    pub fn line_char_len(&self, index: usize) -> usize {
        self.line(index).chars().count()
    }

    pub fn position_to_byte(&self, position: Position) -> usize {
        if self.line_starts.is_empty() {
            return 0;
        }
        let line = position.line.min(self.line_starts.len() - 1);
        let start = self.line_starts[line];
        let end = if line + 1 < self.line_starts.len() {
            self.line_starts[line + 1] - 1
        } else {
            self.text.len()
        };
        start + column_to_byte(&self.text[start..end], position.column)
    }

    pub fn byte_to_position(&self, byte: usize) -> Position {
        let mut byte = byte.min(self.text.len());
        while byte > 0 && !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        let line = self
            .line_starts
            .partition_point(|&start| start <= byte)
            .saturating_sub(1);
        let start = self.line_starts[line];
        let content_end = if line + 1 < self.line_starts.len() {
            self.line_starts[line + 1] - 1
        } else {
            self.text.len()
        };
        let clamped = byte.clamp(start, content_end);
        Position {
            line,
            column: byte_to_column(&self.text[start..content_end], clamped - start),
        }
    }

    /// Position just after the last character of the buffer.
    pub fn end_position(&self) -> Position {
        self.byte_to_position(self.text.len())
    }

    /// Replace `[start, end)` with `replacement`, returning the removed text.
    /// Inputs are clamped to valid positions; if `start > end` they are swapped.
    pub fn replace_range(&mut self, start: Position, end: Position, replacement: &str) -> String {
        let start = self.clamp_position(start);
        let end = self.clamp_position(end);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let start_byte = self.position_to_byte(start);
        let end_byte = self.position_to_byte(end);
        let removed = self.text[start_byte..end_byte].to_owned();

        if self.line_starts.is_empty() {
            self.text.replace_range(start_byte..end_byte, replacement);
            self.line_starts = compute_line_starts(&self.text);
            return removed;
        }

        // Update the line index incrementally instead of rescanning the whole
        // buffer on every keystroke. Line starts up to the edited line are
        // untouched; new starts come from newlines in the replacement; starts
        // after the edited range shift by the edit's byte delta. This keeps a
        // single-character edit O(lines after the edit) rather than O(file).
        let first_line = start.line.min(self.line_starts.len() - 1);
        let last_line = end.line.min(self.line_starts.len() - 1);
        let delta_bytes = replacement.len() as isize - (end_byte - start_byte) as isize;
        let inserted_newlines = replacement.bytes().filter(|byte| *byte == b'\n').count();
        let mut updated_starts = Vec::with_capacity(
            self.line_starts.len() - (last_line - first_line) + inserted_newlines,
        );
        updated_starts.extend_from_slice(&self.line_starts[..=first_line]);
        for (offset, byte) in replacement.bytes().enumerate() {
            if byte == b'\n' {
                updated_starts.push(start_byte + offset + 1);
            }
        }
        for &line_start in &self.line_starts[last_line + 1..] {
            let shifted = line_start as isize + delta_bytes;
            updated_starts.push(shifted as usize);
        }
        self.text.replace_range(start_byte..end_byte, replacement);
        self.line_starts = updated_starts;
        removed
    }

    pub fn clamp_position(&self, position: Position) -> Position {
        let line = position.line.min(self.line_starts.len().saturating_sub(1));
        let column = position.column.min(self.line_char_len(line));
        Position { line, column }
    }

    /// Copy a range out of the buffer without modifying it.
    pub fn slice(&self, start: Position, end: Position) -> String {
        let start = self.clamp_position(start);
        let end = self.clamp_position(end);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let start_byte = self.position_to_byte(start);
        let end_byte = self.position_to_byte(end);
        self.text[start_byte..end_byte].to_owned()
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::with_capacity(text.len() / 32 + 1);
    starts.push(0);
    starts.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .map(|(index, _)| index + 1),
    );
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(line: usize, column: usize) -> Position {
        Position { line, column }
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        let buffer = TextBuffer::from_text("");
        assert_eq!(buffer.line_count(), 1);
        assert_eq!(buffer.line(0), "");
        assert_eq!(buffer.line(1), "");
        assert_eq!(buffer.byte_to_position(0), pos(0, 0));
        assert_eq!(buffer.position_to_byte(pos(0, 0)), 0);
        assert_eq!(buffer.end_position(), pos(0, 0));
    }

    #[test]
    fn trailing_newline_creates_empty_last_line() {
        let buffer = TextBuffer::from_text("a\nb\n");
        assert_eq!(buffer.line_count(), 3);
        assert_eq!(buffer.line(0), "a");
        assert_eq!(buffer.line(1), "b");
        assert_eq!(buffer.line(2), "");
        assert_eq!(buffer.end_position(), pos(2, 0));
    }

    #[test]
    fn positions_round_trip_ascii_and_unicode() {
        let buffer = TextBuffer::from_text("let x = 1;\nlet café = \"🦀\";\n");
        assert_eq!(buffer.line_count(), 3);

        for line in 0..buffer.line_count() {
            let chars = buffer.line_char_len(line);
            for column in 0..=chars + 2 {
                let p = pos(line, column.min(chars));
                let byte = buffer.position_to_byte(p);
                assert!(buffer.as_str().is_char_boundary(byte));
                assert_eq!(buffer.byte_to_position(byte), p);
            }
        }

        // The 4-byte emoji counts as one column, not four bytes.
        let crab_col = buffer.line(1).chars().position(|c| c == '🦀').unwrap();
        let before = pos(1, crab_col);
        let after = pos(1, crab_col + 1);
        assert_eq!(
            buffer.position_to_byte(after) - buffer.position_to_byte(before),
            4
        );
    }

    #[test]
    fn replace_range_updates_line_index() {
        let mut buffer = TextBuffer::from_text("one\ntwo\nthree");
        let old = buffer.replace_range(pos(1, 1), pos(2, 2), "X\nY\nZ");
        assert_eq!(old, "wo\nth");
        assert_eq!(buffer.as_str(), "one\ntX\nY\nZree");
        assert_eq!(buffer.line_count(), 4);
        assert_eq!(buffer.line(3), "Zree");
    }

    #[test]
    fn replace_range_clamps_and_swaps_invalid_positions() {
        let mut buffer = TextBuffer::from_text("abc");
        let old = buffer.replace_range(pos(0, 99), pos(0, 1), "Z");
        assert_eq!(old, "bc");
        assert_eq!(buffer.as_str(), "aZ");

        let mut buffer = TextBuffer::from_text("abc");
        let old = buffer.replace_range(pos(5, 5), pos(0, 1), "!");
        assert_eq!(old, "bc");
        assert_eq!(buffer.as_str(), "a!");
    }

    #[test]
    fn delete_entire_buffer_leaves_one_empty_line() {
        let mut buffer = TextBuffer::from_text("a\nb");
        buffer.replace_range(pos(0, 0), buffer.end_position(), "");
        assert_eq!(buffer.as_str(), "");
        assert_eq!(buffer.line_count(), 1);
        assert_eq!(buffer.end_position(), pos(0, 0));
    }

    #[test]
    fn slicing_returns_exact_ranges() {
        let buffer = TextBuffer::from_text("hello\nworld\n");
        assert_eq!(buffer.slice(pos(0, 1), pos(1, 3)), "ello\nwor");
        assert_eq!(buffer.slice(pos(2, 0), pos(0, 0)), "hello\nworld\n");
    }

    #[test]
    fn incremental_line_index_matches_full_rebuild_after_random_edits() {
        let replacements = ["", "x", "\n", "ab\ncd", "\n\n", "é", "🙂", "\r\n", "line"];
        let mut buffer = TextBuffer::from_text("one\ntwo\nthree\n\nfive\n");
        let mut state = 0x1234_5678u32;
        for step in 0..600 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let len = buffer.len();
            let mut start_byte = (state as usize) % (len + 1);
            while !buffer.as_str().is_char_boundary(start_byte) {
                start_byte -= 1;
            }
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let mut end_byte = (state as usize) % (len + 1);
            while !buffer.as_str().is_char_boundary(end_byte) {
                end_byte -= 1;
            }
            if start_byte > end_byte {
                std::mem::swap(&mut start_byte, &mut end_byte);
            }
            let replacement = replacements[(state as usize) % replacements.len()];
            let before = buffer.as_str().to_owned();
            let expected_removed = &before[start_byte..end_byte];
            let removed = buffer.replace_range(
                buffer.byte_to_position(start_byte),
                buffer.byte_to_position(end_byte),
                replacement,
            );
            assert_eq!(removed, expected_removed, "removed text at step {step}");
            assert_eq!(
                buffer.line_starts,
                compute_line_starts(buffer.as_str()),
                "line index diverged at step {step}"
            );
            let expected_lines: Vec<&str> = buffer.as_str().split('\n').collect();
            assert_eq!(buffer.line_count(), expected_lines.len());
            for (index, line) in expected_lines.iter().enumerate() {
                assert_eq!(buffer.line(index), *line, "line {index} at step {step}");
            }
            for line in 0..buffer.line_count() {
                for column in 0..=buffer.line_char_len(line) {
                    let position = pos(line, column);
                    let byte = buffer.position_to_byte(position);
                    assert_eq!(buffer.byte_to_position(byte), position);
                }
            }
        }
    }
}
