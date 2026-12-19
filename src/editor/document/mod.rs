//! Editable document: state, cursor/selection, editing, undo and persistence.
//!
//! [`Document`] owns the text buffer, the cursor/selection, the undo history
//! and the on-disk metadata (path, line ending, BOM). The implementation is
//! split by responsibility into child modules; this file holds the state and
//! the read-only accessors:
//!
//! | Module | Responsibility |
//! |---|---|
//! | `file` | Loading/saving, BOM and line-ending serialization, [`DocumentError`]. |
//! | `motion` | Cursor/selection movement ([`crate::editor::Motion`]) and preferred-column tracking. |
//! | `editing` | Text entry, bracket pairing, auto-indent, deletion and indentation. |
//! | `line_ops` | Line-oriented commands (comments, move/duplicate) and replace-all. |
//! | `multicursor` | Additional selections, column selection, cursor mapping and grouped edit orchestration. |
//! | `undo` | Change records, undo/redo and typing-burst coalescing. |
//!
//! # Undo model
//!
//! Every mutation is recorded as a change: the replaced range in both the
//! pre-edit (`old_end`) and post-edit (`new_end`) coordinate spaces, plus the
//! removed and inserted text. This makes undo and redo simple range
//! replacements and keeps selection restoration exact.
//!
//! Consecutive single-character typing and single-character backspaces within
//! a short window are coalesced into one change so `Ctrl+Z` removes a burst
//! rather than one keystroke. Every other operation is its own undo step.
//!
//! # Coordinates
//!
//! Cursor positions are [`Position`] values (line, Unicode scalar column).
//! Conversions to byte offsets live in [`crate::editor::position`]; the
//! document exposes them as [`Document::position_to_byte`],
//! [`Document::byte_to_position`], [`Document::to_utf16_position`],
//! [`Document::from_utf16_position`], [`Document::display_column`] and
//! [`Document::position_from_display_column`] so callers never need to know
//! how the buffer indexes lines. All `Document` fields are private to this
//! module tree.
//!
//! # Tests
//!
//! Tests live next to the code they exercise (`motion`, `editing`, `line_ops`,
//! `undo`, `file`) plus a small set for queries and coordinate conversions in
//! this file. They use `Document`'s public API and inspect the undo stack only
//! to verify coalescing.

mod editing;
mod file;
mod line_ops;
mod motion;
mod multicursor;
mod undo;

pub use self::file::{DocumentError, MAX_FILE_BYTES};

use std::path::{Path, PathBuf};

use self::undo::Change;
use super::buffer::TextBuffer;
use super::line_ending::{self, LineEnding};
use super::position::{self, Position, Utf16Position};
use super::selection::Selection;

/// A single open text buffer.
#[derive(Debug)]
pub struct Document {
    path: Option<PathBuf>,
    buffer: TextBuffer,
    line_ending: LineEnding,
    has_bom: bool,
    selection: Selection,
    secondary: Vec<Selection>,
    editing_multiple: bool,
    reindented_lines: std::collections::BTreeSet<usize>,
    multiple_goals: std::collections::BTreeMap<Position, usize>,
    /// Preferred column while moving vertically through shorter lines.
    desired_column: Option<usize>,
    dirty: bool,
    /// Incremented on every content mutation; used to invalidate render caches.
    version: u64,
    undo_stack: Vec<Change>,
    redo_stack: Vec<Change>,
    /// Whether the next single-character edit may join the last undo entry.
    coalesce: bool,
    indent_width: usize,
    indent_with_tabs: bool,
    colon_indent: bool,
}

impl Document {
    // ---------------------------------------------------------------------
    // Construction
    // ---------------------------------------------------------------------

    /// Build an untitled document from text with any line endings.
    ///
    /// The buffer is normalised to LF; the detected dominant [`LineEnding`] is
    /// remembered so saving reproduces the file's original style.
    pub fn from_text(text: &str) -> Self {
        let line_ending = LineEnding::detect(text);
        let normalized = line_ending::normalize_newlines(text);
        Self {
            path: None,
            buffer: TextBuffer::from_text(&normalized),
            line_ending,
            has_bom: false,
            selection: Selection::default(),
            secondary: Vec::new(),
            editing_multiple: false,
            reindented_lines: std::collections::BTreeSet::new(),
            multiple_goals: std::collections::BTreeMap::new(),
            desired_column: None,
            dirty: false,
            version: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            coalesce: false,
            indent_width: 4,
            indent_with_tabs: false,
            colon_indent: false,
        }
    }

    /// Build an unsaved, dirty untitled document from a recovery draft. The
    /// buffer behaves like a new untitled tab: it has no path, no undo
    /// history, and closing it prompts to save.
    pub fn from_recovered_text(text: &str) -> Self {
        let mut document = Self::from_text(text);
        document.dirty = true;
        document.version = 1;
        document
    }

    // ---------------------------------------------------------------------
    // Metadata
    // ---------------------------------------------------------------------

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Adopt a new path after an external rename. Does not touch content or
    /// the dirty flag: the buffer still holds the same text that is on disk.
    pub fn update_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Change the on-disk line ending. This marks the document dirty because
    /// the file's bytes will change on the next save.
    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        if self.line_ending != line_ending {
            self.line_ending = line_ending;
            self.dirty = true;
            self.coalesce = false;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    // ---------------------------------------------------------------------
    // Queries
    // ---------------------------------------------------------------------

    /// The document text with LF line endings (what the editor renders).
    pub fn text(&self) -> &str {
        self.buffer.as_str()
    }

    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }

    pub fn line(&self, index: usize) -> &str {
        self.buffer.line(index)
    }

    pub fn line_len(&self, index: usize) -> usize {
        self.buffer.line_char_len(index)
    }

    pub fn end_position(&self) -> Position {
        self.buffer.end_position()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn cursor(&self) -> Position {
        self.selection.cursor()
    }

    pub fn has_selection(&self) -> bool {
        !self.selection.is_empty()
    }

    /// Selected text, or an empty string when there is no selection.
    pub fn selected_text(&self) -> String {
        if self.selection.is_empty() {
            return String::new();
        }
        let (start, end) = self.selection.ordered();
        self.buffer.slice(start, end)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    // ---------------------------------------------------------------------
    // Coordinate conversions
    // ---------------------------------------------------------------------

    /// Byte offset of a [`Position`] in the LF-normalized document text.
    ///
    /// The position is clamped first. See
    /// [`position::position_to_byte_offset`] for the exact rules.
    pub fn position_to_byte(&self, position: Position) -> usize {
        self.buffer.position_to_byte(position)
    }

    /// [`Position`] of a byte offset in the LF-normalized document text.
    ///
    /// Offsets past the end clamp to the end; offsets inside a scalar round
    /// down to its start. See [`position::byte_offset_to_position`].
    pub fn byte_to_position(&self, byte: usize) -> Position {
        self.buffer.byte_to_position(byte)
    }

    /// Convert a document position into an LSP-style UTF-16 position.
    ///
    /// Out-of-range positions are clamped; a scalar outside the Basic
    /// Multilingual Plane occupies two UTF-16 columns. See
    /// [`position::to_utf16_position`].
    pub fn to_utf16_position(&self, position: Position) -> Utf16Position {
        position::to_utf16_position(self.text(), position)
    }

    /// Convert an LSP-style UTF-16 position back into a [`Position`].
    ///
    /// Lines past the end clamp to the last line; a column inside a surrogate
    /// pair rounds down to the start of that scalar. See
    /// [`position::from_utf16_position`].
    pub fn from_utf16_position(&self, position: Utf16Position) -> Position {
        position::from_utf16_position(self.text(), position)
    }

    /// Monospace display column of `position` for `tab_width`.
    ///
    /// Tabs advance to the next tab stop, wide glyphs take two cells and
    /// combining marks take none (see [`position::display_column`]). The
    /// position is clamped first. This is the status bar's column readout.
    pub fn display_column(&self, position: Position, tab_width: usize) -> usize {
        let position = self.clamp_position(position);
        position::display_column(self.line(position.line), position.column, tab_width)
    }

    /// Scalar position on `line` nearest to a monospace display column.
    ///
    /// Snaps within tabs and wide glyphs and never lands between a base
    /// character and its combining mark; see
    /// [`position::column_from_display`]. `line` is clamped to the document.
    pub fn position_from_display_column(
        &self,
        line: usize,
        display_column: usize,
        tab_width: usize,
    ) -> Position {
        let line = line.min(self.line_count().saturating_sub(1));
        Position::new(
            line,
            position::column_from_display(self.line(line), display_column, tab_width),
        )
    }

    // ---------------------------------------------------------------------
    // Configuration
    // ---------------------------------------------------------------------

    /// Configure tab/indent behaviour. `width` is clamped to 1..=16.
    pub fn set_indent(&mut self, width: usize, with_tabs: bool) {
        self.indent_width = width.clamp(1, 16);
        self.indent_with_tabs = with_tabs;
    }

    pub fn set_colon_indent(&mut self, enabled: bool) {
        self.colon_indent = enabled;
    }

    fn indent_unit(&self) -> String {
        if self.indent_with_tabs {
            "\t".to_owned()
        } else {
            " ".repeat(self.indent_width)
        }
    }

    // ---------------------------------------------------------------------
    // Internal helpers shared by the child modules
    // ---------------------------------------------------------------------

    fn clamp_position(&self, position: Position) -> Position {
        self.buffer.clamp_position(position)
    }

    fn clamp_selection(&self, selection: Selection) -> Selection {
        Selection::new(
            self.clamp_position(selection.anchor),
            self.clamp_position(selection.head),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    #[test]
    fn selection_text_spans_multiple_lines() {
        let mut doc = document("one\ntwo\nthree");
        doc.set_selection(Position::new(0, 1), Position::new(2, 2));
        assert_eq!(doc.selected_text(), "ne\ntwo\nth");
    }

    #[test]
    fn document_coordinate_conversions_round_trip() {
        let doc = document("let café = \"🦀\";\n\t中文 mixed\n");

        // Every scalar boundary round-trips through byte offsets and UTF-16.
        for line in 0..doc.line_count() {
            for column in 0..=doc.line_len(line) {
                let position = Position::new(line, column);
                assert_eq!(
                    doc.byte_to_position(doc.position_to_byte(position)),
                    position
                );
                let utf16 = doc.to_utf16_position(position);
                assert_eq!(doc.from_utf16_position(utf16), position);
            }
        }

        // The emoji is one scalar but two UTF-16 code units.
        let crab = doc.line(0).chars().position(|c| c == '🦀').unwrap();
        let before = Position::new(0, crab);
        let after = Position::new(0, crab + 1);
        assert_eq!(doc.to_utf16_position(before), Utf16Position::new(0, crab));
        assert_eq!(
            doc.to_utf16_position(after),
            Utf16Position::new(0, crab + 2)
        );
        assert_eq!(
            doc.from_utf16_position(Utf16Position::new(0, crab + 1)),
            before,
            "a column inside the surrogate pair rounds down to the emoji start"
        );
        assert_eq!(
            doc.from_utf16_position(Utf16Position::new(0, crab + 2)),
            after
        );

        // Display columns: tab stops, wide glyphs and snapping within them.
        assert_eq!(doc.display_column(Position::new(1, 1), 4), 4);
        assert_eq!(doc.display_column(Position::new(1, 3), 4), 8);
        assert_eq!(
            doc.position_from_display_column(1, 8, 4),
            Position::new(1, 3)
        );
        assert_eq!(
            doc.position_from_display_column(1, 5, 4),
            Position::new(1, 2),
            "the second cell of a wide glyph snaps after it"
        );

        // Out-of-range positions clamp to the end of the document.
        assert_eq!(
            doc.to_utf16_position(Position::new(9, 9)),
            Utf16Position::new(2, 0)
        );
        assert_eq!(
            doc.from_utf16_position(Utf16Position::new(9, 9)),
            Position::new(2, 0)
        );
        assert_eq!(doc.display_column(Position::new(9, 9), 4), 0);
        assert_eq!(
            doc.position_from_display_column(99, 0, 4),
            Position::new(2, 0)
        );
    }
}
