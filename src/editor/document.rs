//! Editable document: text, selection, cursor, undo/redo and persistence.
//!
//! # Undo model
//!
//! Every mutation is recorded as a [`Change`]: the replaced range in both the
//! pre-edit (`old_end`) and post-edit (`new_end`) coordinate spaces, plus the
//! removed and inserted text. This makes undo and redo simple range
//! replacements and keeps selection restoration exact.
//!
//! Consecutive single-character typing and single-character backspaces within
//! a short window are coalesced into one change so `Ctrl+Z` removes a burst
//! rather than one keystroke. Every other operation is its own undo step.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use unicode_segmentation::UnicodeSegmentation;

use super::buffer::TextBuffer;
use super::search;
use super::{LineEnding, Motion, Position, Selection};

const MAX_UNDO_ENTRIES: usize = 1000;
const COALESCE_WINDOW: Duration = Duration::from_millis(800);
/// Opening a file larger than this is refused with an explanatory error rather
/// than allocating an unbounded buffer (or duplicating it during normalization).
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const BOM: char = '\u{feff}';

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum DocumentError {
    /// `save()` was called on a buffer that has never been associated with a path.
    NoPath,
    InvalidPath(PathBuf),
    NotUtf8 {
        path: PathBuf,
    },
    Binary {
        path: PathBuf,
    },
    TooLarge {
        path: PathBuf,
        size: u64,
    },
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPath => write!(formatter, "the document has no file path yet"),
            Self::InvalidPath(path) => {
                write!(formatter, "`{}` is not a valid file path", path.display())
            }
            Self::NotUtf8 { path } => write!(
                formatter,
                "`{}` is not valid UTF-8 text, so SnowEditor cannot edit it",
                path.display()
            ),
            Self::Binary { path } => write!(
                formatter,
                "`{}` looks like a binary file (it contains NUL bytes)",
                path.display()
            ),
            Self::TooLarge { path, size } => write!(
                formatter,
                "`{}` is {:.1} MiB, larger than SnowEditor's {} MiB editing limit",
                path.display(),
                *size as f64 / (1024.0 * 1024.0),
                MAX_FILE_BYTES / (1024 * 1024)
            ),
            Self::Io {
                action,
                path,
                source,
            } => write!(
                formatter,
                "failed to {action} `{}`: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for DocumentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangeKind {
    Insert,
    Backspace,
    Other,
}

#[derive(Clone, Debug)]
struct Change {
    /// Start of the replaced range, in coordinates before the edit.
    start: Position,
    /// End of the replaced range, in coordinates before the edit.
    old_end: Position,
    /// End of the inserted text, in coordinates after the edit.
    new_end: Position,
    old_text: String,
    new_text: String,
    before: Selection,
    after: Selection,
    kind: ChangeKind,
    at: Instant,
}

/// A single open text buffer.
#[derive(Debug)]
pub struct Document {
    path: Option<PathBuf>,
    buffer: TextBuffer,
    line_ending: LineEnding,
    has_bom: bool,
    selection: Selection,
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
    // Construction and persistence
    // ---------------------------------------------------------------------

    /// Build an untitled document from LF-normalized text.
    pub fn from_text(text: &str) -> Self {
        let line_ending = LineEnding::detect(text);
        let normalized = normalize_newlines(text);
        Self {
            path: None,
            buffer: TextBuffer::from_text(&normalized),
            line_ending,
            has_bom: false,
            selection: Selection::default(),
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

    /// Load a UTF-8 text file from disk. Binary and non-UTF-8 files are refused
    /// with an explanatory error rather than silently mangled.
    pub fn from_path(path: &Path) -> Result<Self, DocumentError> {
        let metadata = fs::metadata(path).map_err(|source| DocumentError::Io {
            action: "read file",
            path: path.to_owned(),
            source,
        })?;
        if metadata.len() > MAX_FILE_BYTES {
            return Err(DocumentError::TooLarge {
                path: path.to_owned(),
                size: metadata.len(),
            });
        }
        let bytes = fs::read(path).map_err(|source| DocumentError::Io {
            action: "read file",
            path: path.to_owned(),
            source,
        })?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(DocumentError::TooLarge {
                path: path.to_owned(),
                size: bytes.len() as u64,
            });
        }
        let text = String::from_utf8(bytes).map_err(|_| DocumentError::NotUtf8 {
            path: path.to_owned(),
        })?;
        if text.contains('\0') {
            return Err(DocumentError::Binary {
                path: path.to_owned(),
            });
        }

        let has_bom = text.starts_with(BOM);
        let text = text.strip_prefix(BOM).unwrap_or(&text);
        let line_ending = LineEnding::detect(text);
        let normalized = normalize_newlines(text);
        let mut document = Self::from_text(&normalized);
        document.path = Some(path.to_owned());
        document.line_ending = line_ending;
        document.has_bom = has_bom;
        Ok(document)
    }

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

    /// The document text with LF line endings (what the editor renders).
    pub fn text(&self) -> &str {
        self.buffer.as_str()
    }

    /// The exact bytes that saving would write, including the BOM and the
    /// configured line ending.
    pub fn to_file_text(&self) -> String {
        let mut out = String::with_capacity(self.buffer.len() + 16);
        if self.has_bom {
            out.push(BOM);
        }
        match self.line_ending {
            LineEnding::Lf => out.push_str(self.buffer.as_str()),
            LineEnding::Crlf => {
                // Reserve room for the extra '\r' bytes on every line.
                out.reserve(self.buffer.len());
                for (index, part) in self.buffer.as_str().split('\n').enumerate() {
                    if index > 0 {
                        out.push_str("\r\n");
                    }
                    out.push_str(part);
                }
            }
        }
        out
    }

    /// Save to the current path. Fails with [`DocumentError::NoPath`] for
    /// untitled buffers.
    pub fn save(&mut self) -> Result<(), DocumentError> {
        let path = self.path.clone().ok_or(DocumentError::NoPath)?;
        let content = self.to_file_text();
        write_atomic(&path, &content)?;
        self.dirty = false;
        self.coalesce = false;
        Ok(())
    }

    /// Save to a new path and adopt it on success. The previous path and dirty
    /// state are untouched if the write fails.
    pub fn save_as(&mut self, path: &Path) -> Result<(), DocumentError> {
        let content = self.to_file_text();
        write_atomic(path, &content)?;
        self.path = Some(path.to_owned());
        self.dirty = false;
        self.coalesce = false;
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Queries
    // ---------------------------------------------------------------------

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

    pub fn position_to_byte(&self, position: Position) -> usize {
        self.buffer.position_to_byte(position)
    }

    pub fn byte_to_position(&self, byte: usize) -> Position {
        self.buffer.byte_to_position(byte)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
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
    // Selection and cursor movement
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

    /// Move the cursor, optionally extending the selection from the anchor.
    pub fn set_cursor(&mut self, position: Position, extend: bool) {
        let position = self.clamp_position(position);
        self.selection.head = position;
        if !extend {
            self.selection.anchor = position;
        }
        self.desired_column = None;
    }

    /// Set both ends of the selection, clamped to the document.
    pub fn set_selection(&mut self, anchor: Position, head: Position) {
        self.selection = self.clamp_selection(Selection::new(anchor, head));
        self.desired_column = None;
    }

    pub fn select_all(&mut self) {
        self.selection = Selection::new(Position::ZERO, self.end_position());
        self.desired_column = None;
    }

    /// Move according to a [`Motion`], optionally extending the selection.
    pub fn move_cursor(&mut self, motion: Motion, extend: bool) {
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

    // ---------------------------------------------------------------------
    // Editing
    // ---------------------------------------------------------------------

    /// Insert text at the cursor, replacing the selection. Line endings in
    /// pasted or dropped text are normalized to LF.
    pub fn insert_text(&mut self, text: &str) {
        let normalized = normalize_newlines(text);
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
        let normalized = normalize_newlines(replacement);
        if start == end && normalized.is_empty() {
            return false;
        }
        self.apply_replace(start, end, &normalized, ChangeKind::Other, false, None);
        true
    }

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
        let replacement = normalize_newlines(replacement);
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

    /// Core mutation: replace a range, record undo data, update selection and
    /// invalidate render caches.
    fn apply_replace(
        &mut self,
        start: Position,
        end: Position,
        replacement: &str,
        kind: ChangeKind,
        coalescable: bool,
        after: Option<Selection>,
    ) -> bool {
        let start = self.clamp_position(start);
        let end = self.clamp_position(end);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let before = self.selection;
        let old_text = self.buffer.replace_range(start, end, replacement);
        let start_byte = self.buffer.position_to_byte(start);
        let new_end = self
            .buffer
            .byte_to_position(start_byte.saturating_add(replacement.len()));
        let after = self.clamp_selection(after.unwrap_or_else(|| Selection::caret(new_end)));

        let now = Instant::now();
        let change = Change {
            start,
            old_end: end,
            new_end,
            old_text,
            new_text: replacement.to_owned(),
            before,
            after,
            kind,
            at: now,
        };
        let merged = coalescable && self.try_coalesce(&change, now);
        if !merged {
            self.undo_stack.push(change);
            if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.coalesce = coalescable;
        self.selection = after;
        self.desired_column = None;
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
        true
    }

    /// Try to merge a single-character edit into the previous undo entry.
    /// Returns true when merged.
    fn try_coalesce(&mut self, change: &Change, now: Instant) -> bool {
        if !self.coalesce {
            return false;
        }
        let Some(last) = self.undo_stack.last_mut() else {
            return false;
        };
        if now.duration_since(last.at) > COALESCE_WINDOW || last.kind != change.kind {
            return false;
        }
        match change.kind {
            ChangeKind::Insert => {
                if last.old_text.is_empty()
                    && change.old_text.is_empty()
                    && change.start == last.new_end
                    && !last.new_text.contains('\n')
                    && !change.new_text.contains('\n')
                {
                    last.new_end = change.new_end;
                    last.new_text.push_str(&change.new_text);
                    last.after = change.after;
                    last.at = now;
                    return true;
                }
            }
            ChangeKind::Backspace => {
                // The new deletion must sit immediately before the previous
                // one in the original coordinate space; `last.old_end` stays put.
                if last.new_end == last.start
                    && change.new_end == change.start
                    && change.old_end == last.start
                    && change.old_end > change.start
                    && !last.old_text.contains('\n')
                    && !change.old_text.contains('\n')
                    && change.old_text.chars().count() == 1
                {
                    last.start = change.start;
                    last.new_end = change.new_end;
                    last.old_text = format!("{}{}", change.old_text, last.old_text);
                    last.after = change.after;
                    last.at = now;
                    return true;
                }
            }
            ChangeKind::Other => {}
        }
        false
    }

    // ---------------------------------------------------------------------
    // Undo / redo
    // ---------------------------------------------------------------------

    pub fn undo(&mut self) -> bool {
        let Some(change) = self.undo_stack.pop() else {
            return false;
        };
        self.buffer
            .replace_range(change.start, change.new_end, &change.old_text);
        self.selection = self.clamp_selection(change.before);
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
        self.coalesce = false;
        self.desired_column = None;
        self.redo_stack.push(change);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(change) = self.redo_stack.pop() else {
            return false;
        };
        self.buffer
            .replace_range(change.start, change.old_end, &change.new_text);
        self.selection = self.clamp_selection(change.after);
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
        self.coalesce = false;
        self.desired_column = None;
        self.undo_stack.push(change);
        true
    }
}

// -------------------------------------------------------------------------
// Helpers
// -------------------------------------------------------------------------

fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else {
            normalized.push(character);
        }
    }
    normalized
}

fn clamp_selection_to_text(text: &str, selection: Selection) -> Selection {
    let buffer = TextBuffer::from_text(text);
    Selection::new(
        buffer.clamp_position(selection.anchor),
        buffer.clamp_position(selection.head),
    )
}

/// Byte offset of the given char column in `text`.
fn char_to_byte(text: &str, column: usize) -> usize {
    text.char_indices()
        .nth(column)
        .map_or(text.len(), |(byte, _)| byte)
}

fn prev_grapheme_column(text: &str, column: usize) -> usize {
    let end_byte = char_to_byte(text, column);
    let prefix = &text[..end_byte];
    prefix
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(byte, _)| text[..byte].chars().count())
}

fn next_grapheme_column(text: &str, column: usize) -> usize {
    let start_byte = char_to_byte(text, column);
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

/// Write via a sibling temporary file and rename, so an interrupted write
/// cannot truncate the user's existing file.
fn write_atomic(path: &Path, content: &str) -> Result<(), DocumentError> {
    // Saving through a symlink updates the target and keeps the link; renaming
    // over the link path would silently replace it with a regular file.
    let write_path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    };
    if write_path.file_name().is_none() {
        return Err(DocumentError::InvalidPath(path.to_owned()));
    }
    let parent = write_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = write_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let existing_permissions = fs::metadata(&write_path)
        .ok()
        .map(|metadata| metadata.permissions());
    let pid = std::process::id();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);

    let result = (|| -> io::Result<()> {
        // A crashed process can leave a temp file with the same PID behind, so
        // retry with fresh names on AlreadyExists instead of failing the save.
        let mut created = None;
        for attempt in 0..16u32 {
            let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(
                ".{file_name}.snow-{pid}-{stamp}-{sequence}-{attempt}.tmp"
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    created = Some((candidate, file));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        let Some((temp_path, mut file)) = created else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a temporary save file",
            ));
        };
        let write_result = (|| -> io::Result<()> {
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        if let Some(permissions) = existing_permissions
            && let Err(error) = fs::set_permissions(&temp_path, permissions)
        {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        if let Err(error) = fs::rename(&temp_path, &write_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        Ok(())
    })();

    result.map_err(|source| DocumentError::Io {
        action: "write file",
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::search::find_matches;
    use std::io::ErrorKind;

    fn document(text: &str) -> Document {
        Document::from_text(text)
    }

    /// The DSH sandbox denies directory creation in the user temp folder, so
    /// test scratch space lives inside the workspace's `target` directory.
    fn test_dir() -> tempfile::TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        tempfile::tempdir_in(base).unwrap()
    }

    fn selection_text(document: &Document) -> String {
        document.selected_text()
    }

    #[test]
    fn inserts_and_undoes_typing_bursts() {
        let mut doc = document("");
        for character in "hello".chars() {
            doc.insert_text(&character.to_string());
        }
        assert_eq!(doc.text(), "hello");
        assert_eq!(doc.cursor(), Position::new(0, 5));
        assert_eq!(doc.selected_text(), "");
        assert!(doc.is_dirty());
        assert!(doc.can_undo());

        // The burst is one undo step.
        assert!(doc.undo());
        assert_eq!(doc.text(), "");
        assert_eq!(doc.cursor(), Position::ZERO);
        assert!(doc.can_redo());
        assert!(!doc.can_undo());

        assert!(doc.redo());
        assert_eq!(doc.text(), "hello");
        assert_eq!(doc.cursor(), Position::new(0, 5));
        assert!(!doc.can_redo());
    }

    #[test]
    fn typing_after_pause_starts_new_undo_step() {
        let mut doc = document("");
        doc.insert_text("a");
        if let Some(last) = doc.undo_stack.last_mut() {
            last.at = Instant::now() - COALESCE_WINDOW - Duration::from_millis(10);
        }
        doc.insert_text("b");
        assert_eq!(doc.undo_stack.len(), 2);
        doc.undo();
        assert_eq!(doc.text(), "a");
        doc.undo();
        assert_eq!(doc.text(), "");
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut doc = document("abc");
        doc.insert_text("X");
        doc.undo();
        assert!(doc.can_redo());
        doc.insert_text("Y");
        assert!(!doc.can_redo());
        assert_eq!(doc.text(), "Yabc");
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
    fn paste_normalizes_crlf_and_is_not_coalesced() {
        let mut doc = document("ab");
        doc.set_cursor(Position::new(0, 1), false);
        doc.insert_text("1\r\n2\r3");
        assert_eq!(doc.text(), "a1\n2\n3b");
        assert_eq!(doc.cursor(), Position::new(2, 1));
        assert_eq!(doc.undo_stack.len(), 1);
        doc.undo();
        assert_eq!(doc.text(), "ab");
        assert_eq!(doc.cursor(), Position::new(0, 1));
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
    fn backspace_coalesces_but_does_not_cross_lines() {
        let mut doc = document("abc");
        doc.set_cursor(Position::new(0, 3), false);
        doc.backspace();
        doc.backspace();
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.undo_stack.len(), 1);
        doc.undo();
        assert_eq!(doc.text(), "abc");
        assert_eq!(doc.cursor(), Position::new(0, 3));

        let mut doc = document("a\nb");
        doc.set_cursor(Position::new(1, 1), false);
        doc.backspace(); // deletes 'b'
        doc.backspace(); // joins lines
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.undo_stack.len(), 2);
        doc.undo();
        assert_eq!(doc.text(), "a\n");
        doc.undo();
        assert_eq!(doc.text(), "a\nb");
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
    fn tab_with_tabs_mode_inserts_a_tab() {
        let mut doc = document("");
        doc.set_indent(4, true);
        doc.indent();
        assert_eq!(doc.text(), "\t");
        assert_eq!(doc.cursor(), Position::new(0, 1));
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

    #[test]
    fn selection_text_spans_multiple_lines() {
        let mut doc = document("one\ntwo\nthree");
        doc.set_selection(Position::new(0, 1), Position::new(2, 2));
        assert_eq!(doc.selected_text(), "ne\ntwo\nth");
    }

    #[test]
    fn save_and_reload_round_trip_crlf_and_bom() {
        let dir = test_dir();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "\u{feff}one\r\ntwo\r\n").unwrap();

        let mut doc = Document::from_path(&path).unwrap();
        assert_eq!(doc.text(), "one\ntwo\n");
        assert_eq!(doc.line_ending(), LineEnding::Crlf);
        assert_eq!(doc.line_count(), 3);
        assert!(!doc.is_dirty());

        doc.set_cursor(Position::new(1, 3), false);
        doc.insert_text("!");
        assert!(doc.is_dirty());
        doc.save().unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}one\r\ntwo!\r\n"
        );

        let reloaded = Document::from_path(&path).unwrap();
        assert_eq!(reloaded.text(), "one\ntwo!\n");
        assert_eq!(reloaded.line_ending(), LineEnding::Crlf);
    }

    #[test]
    fn save_as_adopts_path_and_failure_keeps_old_state() {
        let dir = test_dir();
        let path = dir.path().join("new.txt");
        let mut doc = document("hello");
        doc.insert_text("!");
        doc.save_as(&path).unwrap();
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(!doc.is_dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "!hello");
        assert!(doc.save().is_ok());

        let missing_parent = dir.path().join("missing").join("file.txt");
        doc.insert_text("?");
        let error = doc.save_as(&missing_parent).unwrap_err();
        assert!(matches!(error, DocumentError::Io { .. }));
        assert_eq!(doc.path(), Some(path.as_path()));
        assert!(doc.is_dirty());
    }

    #[test]
    fn save_untitled_without_path_is_an_error() {
        let mut doc = document("hello");
        assert!(matches!(doc.save(), Err(DocumentError::NoPath)));
    }

    #[test]
    fn loading_rejects_binary_and_invalid_utf8() {
        let dir = test_dir();
        let binary = dir.path().join("binary.dat");
        fs::write(&binary, b"abc\0def").unwrap();
        assert!(matches!(
            Document::from_path(&binary),
            Err(DocumentError::Binary { .. })
        ));

        let invalid = dir.path().join("invalid.txt");
        fs::write(&invalid, [0xff, 0xfe, 0xfd]).unwrap();
        let error = Document::from_path(&invalid).unwrap_err();
        assert!(matches!(error, DocumentError::NotUtf8 { .. }));
        assert!(error.to_string().contains("valid UTF-8"));

        let missing = dir.path().join("nope.txt");
        let error = Document::from_path(&missing).unwrap_err();
        assert!(matches!(error, DocumentError::Io { .. }));
        if let DocumentError::Io { source, .. } = error {
            assert_eq!(source.kind(), ErrorKind::NotFound);
        }
    }

    #[test]
    fn loading_refuses_files_above_the_size_limit() {
        let dir = test_dir();
        let huge = dir.path().join("huge.log");
        let file = fs::File::create(&huge).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        let error = Document::from_path(&huge).unwrap_err();
        assert!(matches!(error, DocumentError::TooLarge { .. }));
        assert!(error.to_string().contains("editing limit"));
    }

    #[test]
    fn line_ending_switch_marks_dirty_and_changes_saved_bytes() {
        let dir = test_dir();
        let path = dir.path().join("lf.txt");
        fs::write(&path, "a\nb\n").unwrap();
        let mut doc = Document::from_path(&path).unwrap();
        assert_eq!(doc.line_ending(), LineEnding::Lf);
        doc.set_line_ending(LineEnding::Crlf);
        assert!(doc.is_dirty());
        assert_eq!(doc.to_file_text(), "a\r\nb\r\n");
        doc.save().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\r\nb\r\n");
    }

    #[test]
    fn version_increments_on_edits_undo_and_redo_but_not_motion_or_save() {
        let dir = test_dir();
        let mut doc = document("abc");
        let initial = doc.version();
        doc.set_cursor(Position::new(0, 1), false);
        doc.move_cursor(Motion::Right, false);
        assert_eq!(doc.version(), initial);
        doc.insert_text("x");
        assert_eq!(doc.version(), initial + 1);
        doc.undo();
        assert_eq!(doc.version(), initial + 2);
        doc.redo();
        assert_eq!(doc.version(), initial + 3);
        doc.save_as(&dir.path().join("v.txt")).unwrap();
        assert_eq!(doc.version(), initial + 3);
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
    fn undo_restores_selection_before_edit() {
        let mut doc = document("hello world");
        doc.set_selection(Position::new(0, 0), Position::new(0, 5));
        doc.insert_text("hi");
        assert_eq!(doc.cursor(), Position::new(0, 2));
        doc.undo();
        assert_eq!(doc.text(), "hello world");
        assert_eq!(
            doc.selection(),
            Selection::new(Position::new(0, 0), Position::new(0, 5))
        );
        doc.redo();
        assert_eq!(doc.text(), "hi world");
        assert_eq!(doc.cursor(), Position::new(0, 2));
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

    #[test]
    fn type_char_pair_is_one_undo_step() {
        let mut doc = document("let x = ;");
        doc.set_cursor(Position::new(0, 8), false);
        doc.type_char('(');
        assert_eq!(doc.text(), "let x = ();");
        assert_eq!(doc.cursor(), Position::new(0, 9));
        doc.undo();
        assert_eq!(doc.text(), "let x = ;");
        assert_eq!(doc.cursor(), Position::new(0, 8));
    }
}
