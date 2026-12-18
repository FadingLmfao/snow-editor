//! Cursor and selection vocabulary.
//!
//! [`Selection`] is an anchor and a moving head: the cursor is always at
//! `head`, and the selection spans the text between the two regardless of
//! direction. [`Motion`] names the cursor movements understood by the
//! document. This module owns the data only; how a motion resolves against
//! the text lives with the document in [`crate::editor::document`], and key
//! bindings and page sizes stay in the UI.

use super::Position;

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
    fn reversed_selection_still_orders_from_start_to_end() {
        let anchor = Position::new(3, 2);
        let head = Position::new(1, 4);
        let selection = Selection::new(anchor, head);
        assert_eq!(selection.anchor, anchor);
        assert_eq!(selection.head, head);
        assert_eq!(selection.ordered(), (head, anchor));
        assert_eq!(selection.cursor(), head);

        let default = Selection::default();
        assert!(default.is_empty());
        assert_eq!(default.ordered(), (Position::ZERO, Position::ZERO));
    }
}
