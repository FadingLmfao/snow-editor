//! Undo/redo: change records, the central mutation path and typing-burst
//! coalescing.
//!
//! Every document mutation funnels through [`Document::apply_replace`], which
//! applies the buffer edit, records a [`Change`], updates the selection and
//! bumps the dirty/version state. Undo and redo then replay the recorded range
//! replacements in the opposite direction. Keeping the recording in one place
//! is what keeps undo grouping exact across all editing commands.

use std::time::{Duration, Instant};

use super::Document;
use crate::editor::Position;
use crate::editor::selection::Selection;

const MAX_UNDO_ENTRIES: usize = 1000;
/// Consecutive single-character edits closer together than this join one undo
/// entry. A pause starts a new entry.
pub(super) const COALESCE_WINDOW: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChangeKind {
    Insert,
    Backspace,
    Other,
}

/// One undoable range replacement.
///
/// `start`, `old_end` and `new_end` are stored in both coordinate spaces so
/// undo and redo can restore the buffer and the selection without re-deriving
/// positions from the edit.
#[derive(Clone, Debug)]
pub(super) struct Change {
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
    secondary_before: Vec<Selection>,
    secondary_after: Vec<Selection>,
    parts: Vec<Change>,
    /// When the edit was recorded; used by the coalescing window.
    pub(super) at: Instant,
}

impl Document {
    /// Core mutation: replace a range, record undo data, update selection and
    /// invalidate render caches.
    ///
    /// `coalescable` allows a single-character insertion or backspace to join
    /// the previous undo entry when it is the same kind of edit and arrives
    /// within [`COALESCE_WINDOW`]. `after` overrides the resulting selection
    /// for commands that position the caret themselves (pairs, auto-indent,
    /// indentation and line moves).
    pub(super) fn apply_replace(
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
        self.multiple_goals.clear();
        let before = self.selection;
        let secondary_before = if self.editing_multiple {
            Vec::new()
        } else {
            self.secondary.clone()
        };
        let offsets = self.secondary_offsets();
        let start_offset = self.position_to_byte(start);
        let end_offset = self.position_to_byte(end);
        let old_text = self.buffer.replace_range(start, end, replacement);
        let start_byte = self.buffer.position_to_byte(start);
        let new_end = self
            .buffer
            .byte_to_position(start_byte.saturating_add(replacement.len()));
        let after = self.clamp_selection(after.unwrap_or_else(|| Selection::caret(new_end)));

        self.remap_secondary(offsets, start_offset, end_offset, replacement.len());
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
            secondary_before,
            secondary_after: if self.editing_multiple {
                Vec::new()
            } else {
                self.secondary.clone()
            },
            parts: Vec::new(),
            at: now,
        };
        let merged = coalescable && !self.editing_multiple && self.try_coalesce(&change, now);
        if !merged {
            self.undo_stack.push(change);
            if !self.editing_multiple && self.undo_stack.len() > MAX_UNDO_ENTRIES {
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

    pub(super) fn finish_multiple(
        &mut self,
        before: Selection,
        secondary_before: Vec<Selection>,
        mut history: Vec<Change>,
        redo: Vec<Change>,
    ) {
        let parts = std::mem::take(&mut self.undo_stack);
        if let Some(first) = parts.first() {
            let mut group = first.clone();
            group.before = before;
            group.after = self.selection;
            group.secondary_before = secondary_before;
            group.secondary_after = self.secondary.clone();
            group.kind = ChangeKind::Other;
            group.parts = parts;
            history.push(group);
            if history.len() > MAX_UNDO_ENTRIES {
                history.remove(0);
            }
            self.redo_stack.clear();
        } else {
            self.redo_stack = redo;
        }
        self.undo_stack = history;
        self.coalesce = false;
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

    /// Revert the most recent undo step. Returns false when there is nothing
    /// to undo.
    pub fn undo(&mut self) -> bool {
        let Some(change) = self.undo_stack.pop() else {
            return false;
        };
        if change.parts.is_empty() {
            self.buffer
                .replace_range(change.start, change.new_end, &change.old_text);
        } else {
            for part in change.parts.iter().rev() {
                self.buffer
                    .replace_range(part.start, part.new_end, &part.old_text);
            }
        }
        self.secondary = change.secondary_before.clone();
        self.selection = self.clamp_selection(change.before);
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
        self.coalesce = false;
        self.multiple_goals.clear();
        self.desired_column = None;
        self.redo_stack.push(change);
        true
    }

    /// Reapply the most recently undone step. Returns false when there is
    /// nothing to redo.
    pub fn redo(&mut self) -> bool {
        let Some(change) = self.redo_stack.pop() else {
            return false;
        };
        if change.parts.is_empty() {
            self.buffer
                .replace_range(change.start, change.old_end, &change.new_text);
        } else {
            for part in &change.parts {
                self.buffer
                    .replace_range(part.start, part.old_end, &part.new_text);
            }
        }
        self.secondary = change.secondary_after.clone();
        self.selection = self.clamp_selection(change.after);
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
        self.coalesce = false;
        self.multiple_goals.clear();
        self.desired_column = None;
        self.undo_stack.push(change);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn document(text: &str) -> Document {
        Document::from_text(text)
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
