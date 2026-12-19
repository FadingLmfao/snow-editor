//! Multiple selections, column selection and grouped editing.
//!
//! Existing single-selection commands run from the bottom of the document up.
//! The central replacement path maps inactive selections through each edit.
//! Undo retains the individual replacements as one group, avoiding full-buffer
//! snapshots for every multi-cursor keystroke.

use super::Document;
use crate::editor::{Position, Selection};

impl Document {
    /// Primary selection followed by the additional selections.
    pub fn selections(&self) -> impl Iterator<Item = Selection> + '_ {
        std::iter::once(self.selection).chain(self.secondary.iter().copied())
    }

    /// Add a caret, or remove an existing additional caret at that position.
    pub fn toggle_cursor(&mut self, position: Position) {
        let position = self.clamp_position(position);
        if let Some(index) = self
            .secondary
            .iter()
            .position(|s| *s == Selection::caret(position))
        {
            self.secondary.remove(index);
        } else if self.selection == Selection::caret(position) && !self.secondary.is_empty() {
            if let Some(selection) = self.secondary.pop() {
                self.selection = selection;
            }
        } else if self.selection != Selection::caret(position) {
            self.secondary.push(self.selection);
            self.selection = Selection::caret(position);
        }
        self.normalize_selections();
        self.coalesce = false;
        self.desired_column = None;
        self.multiple_goals.clear();
    }

    /// Select a rectangular display-column range, snapping tabs and Unicode
    /// graphemes through the same coordinate boundary as normal hit testing.
    pub fn select_columns(&mut self, anchor: Position, head: Position, tab_width: usize) {
        let anchor = self.clamp_position(anchor);
        let head = self.clamp_position(head);
        let left = self.display_column(anchor, tab_width);
        let right = self.display_column(head, tab_width);
        let first = anchor.line.min(head.line);
        let last = anchor.line.max(head.line).min(self.line_count() - 1);
        self.secondary.clear();
        for line in first..=last {
            let selection = Selection::new(
                self.position_from_display_column(line, left, tab_width),
                self.position_from_display_column(line, right, tab_width),
            );
            if line == head.line {
                self.selection = selection;
            } else {
                self.secondary.push(selection);
            }
        }
        self.normalize_selections();
        self.coalesce = false;
        self.desired_column = None;
        self.multiple_goals.clear();
    }

    fn normalize_selections(&mut self) {
        let mut selections: Vec<_> = self
            .selections()
            .enumerate()
            .map(|(i, s)| (s, i == 0))
            .collect();
        selections.sort_by_key(|(s, _)| s.ordered());
        let mut merged: Vec<(Selection, bool)> = Vec::new();
        for (selection, primary) in selections {
            let (start, end) = selection.ordered();
            if let Some((previous, was_primary)) = merged.last_mut() {
                let (old_start, old_end) = previous.ordered();
                if start <= old_end {
                    let forward = if primary {
                        selection.anchor <= selection.head
                    } else {
                        previous.anchor <= previous.head
                    };
                    let end = end.max(old_end);
                    *previous = if forward {
                        Selection::new(old_start, end)
                    } else {
                        Selection::new(end, old_start)
                    };
                    *was_primary |= primary;
                    continue;
                }
            }
            merged.push((selection, primary));
        }
        self.secondary.clear();
        for (selection, primary) in merged {
            if primary {
                self.selection = selection;
            } else {
                self.secondary.push(selection);
            }
        }
    }

    pub(super) fn secondary_offsets(&self) -> Vec<(usize, usize)> {
        self.secondary
            .iter()
            .map(|s| {
                (
                    self.position_to_byte(s.anchor),
                    self.position_to_byte(s.head),
                )
            })
            .collect()
    }

    pub(super) fn remap_secondary(
        &mut self,
        offsets: Vec<(usize, usize)>,
        start: usize,
        end: usize,
        inserted: usize,
    ) {
        let map = |offset: usize| {
            if offset < start {
                offset
            } else if offset >= end {
                start + inserted + offset - end
            } else {
                start + inserted
            }
        };
        self.secondary = offsets
            .into_iter()
            .map(|(anchor, head)| {
                Selection::new(
                    self.byte_to_position(map(anchor)),
                    self.byte_to_position(map(head)),
                )
            })
            .collect();
    }

    pub(super) fn for_each_selection(&mut self, mut operation: impl FnMut(&mut Self)) -> bool {
        if self.editing_multiple || self.secondary.is_empty() {
            return false;
        }
        self.normalize_selections();
        let before = self.selection;
        let secondary_before = self.secondary.clone();
        let history = std::mem::take(&mut self.undo_stack);
        let redo = std::mem::take(&mut self.redo_stack);
        let mut order: Vec<_> = self
            .selections()
            .enumerate()
            .map(|(i, s)| (s.ordered(), i))
            .collect();
        order.sort_by_key(|(range, _)| std::cmp::Reverse(*range));
        self.reindented_lines.clear();
        self.editing_multiple = true;
        for (_, index) in order {
            if index > 0 {
                std::mem::swap(&mut self.selection, &mut self.secondary[index - 1]);
            }
            self.coalesce = false;
            self.desired_column = None;
            operation(self);
            if index > 0 {
                std::mem::swap(&mut self.selection, &mut self.secondary[index - 1]);
            }
        }
        self.editing_multiple = false;
        self.reindented_lines.clear();
        self.normalize_selections();
        self.finish_multiple(before, secondary_before, history, redo);
        true
    }

    /// Copy selections in document order with a newline between them.
    pub fn selected_text_all(&self) -> String {
        if self.selections().all(|selection| selection.is_empty()) {
            return String::new();
        }
        let mut selections: Vec<_> = self.selections().collect();
        selections.sort_by_key(|s| s.ordered());
        selections
            .iter()
            .map(|s| {
                let (start, end) = s.ordered();
                self.buffer.slice(start, end)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Distribute copied lines when their count matches the cursor count.
    /// Otherwise insert the complete clipboard text at every selection.
    pub fn paste_text(&mut self, text: &str) {
        let normalized = crate::editor::line_ending::normalize_newlines(text);
        let mut pieces: Vec<_> = normalized.split('\n').collect();
        if pieces.len() > 1 && pieces.len() == self.selections().count() {
            self.for_each_selection(|doc| {
                if let Some(piece) = pieces.pop() {
                    if piece.is_empty() {
                        doc.cut_selections();
                    } else {
                        doc.insert_text(piece);
                    }
                }
            });
        } else {
            self.insert_text(&normalized);
        }
    }

    /// Cut selected ranges, leaving empty carets untouched.
    pub fn cut_selections(&mut self) {
        if self.for_each_selection(|doc| {
            if !doc.selection.is_empty() {
                doc.backspace();
            }
        }) {
            return;
        }
        if !self.selection.is_empty() {
            self.backspace();
        }
    }
}

#[cfg(test)]
mod tests;
