//! The editor engine: text storage, editing operations, selection and undo.
//!
//! The UI layer only talks to [`document::Document`]. Every text mutation goes
//! through the document so undo, dirty tracking and hit-testing stay coherent.

pub mod buffer;
pub mod document;
pub mod search;

pub use document::{Document, DocumentError};
pub use search::LiteralMatch;

/// A zero-based `(line, char column)` location in a document.
///
/// Columns count Unicode scalar values, not bytes or display cells. The UI
/// converts columns to display positions when laying out a line (tabs, wide
/// characters), which keeps the engine independent of any font metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

impl Position {
    pub const ZERO: Self = Self { line: 0, column: 0 };

    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

/// An anchor and a moving head. The cursor is always at `head`; the selection
/// spans the text between the two, regardless of direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    pub const fn new(anchor: Position, head: Position) -> Self {
        Self { anchor, head }
    }

    pub const fn caret(position: Position) -> Self {
        Self {
            anchor: position,
            head: position,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn cursor(&self) -> Position {
        self.head
    }

    /// Selection ordered from the start of the document to the end.
    pub fn ordered(&self) -> (Position, Position) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// Cursor motions understood by the document. Key bindings and page-size
/// decisions live in the UI; the document owns the resulting movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    DocStart,
    DocEnd,
    PageUp(usize),
    PageDown(usize),
    /// Move to the start of a specific line (used by "go to line").
    GotoLine(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    /// Detect the dominant ending by counting CRLF and lone LF terminators.
    /// Lone CR line endings are normalized to LF; a tie resolves to LF.
    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut crlf = 0usize;
        let mut lf = 0usize;
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                crlf += 1;
                index += 2;
            } else {
                if bytes[index] == b'\n' {
                    lf += 1;
                }
                index += 1;
            }
        }
        if crlf > lf { Self::Crlf } else { Self::Lf }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_ordering_and_caret() {
        let a = Position::new(2, 4);
        let b = Position::new(1, 9);
        let selection = Selection::new(a, b);
        assert_eq!(selection.ordered(), (b, a));
        assert_eq!(selection.cursor(), b);
        assert!(!selection.is_empty());

        let caret = Selection::caret(a);
        assert!(caret.is_empty());
        assert_eq!(caret.cursor(), a);
    }

    #[test]
    fn line_ending_detection_uses_the_majority_not_any_crlf() {
        assert_eq!(LineEnding::detect("a\nb\nc\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\nc\r\n"), LineEnding::Crlf);
        assert_eq!(
            LineEnding::detect("a\r\nb\nc\nd\n"),
            LineEnding::Lf,
            "one stray CRLF must not rewrite an LF file"
        );
        assert_eq!(
            LineEnding::detect("a\nb\r\nc\r\n"),
            LineEnding::Crlf,
            "the CRLF majority wins"
        );
        assert_eq!(
            LineEnding::detect("a\r\nb\n"),
            LineEnding::Lf,
            "ties resolve to LF"
        );
        assert_eq!(LineEnding::detect("no newline"), LineEnding::Lf);
    }

    #[test]
    fn positions_order_by_line_then_column() {
        assert!(Position::new(1, 2) < Position::new(1, 3));
        assert!(Position::new(1, 99) < Position::new(2, 0));
    }

    #[test]
    fn line_ending_detection() {
        assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::Crlf);
        assert_eq!(LineEnding::detect("no newline"), LineEnding::Lf);
        assert_eq!(LineEnding::Crlf.as_str(), "\r\n");
        assert_eq!(LineEnding::Lf.label(), "LF");
    }
}
