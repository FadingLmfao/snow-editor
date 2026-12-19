//! Tabs, breadcrumbs, the custom virtualized code editor and the find widget.
//!
//! The editor only lays out and paints lines intersecting the viewport. Line
//! numbers, syntax spans, search highlights and selection are painted directly
//! with egui's painter, giving full control over the visual language while
//! keeping large files cheap: per-frame work is proportional to visible rows,
//! not file size.
//!
//! The module is split by responsibility:
//!
//! - this file owns per-tab state (`HighlightCache`, `FindState`) and the `Tab`
//!   find/replace operations used by the application;
//! - `chrome` paints the editor card's tab strip, header and footer;
//! - `render` lays out and paints the virtualized code surface;
//! - `input` handles editor keyboard shortcuts and the find/replace overlay;
//! - `lsp_overlays` paints the LSP completion and hover cards and consumes
//!   their navigation keys; `hover_markdown` lays out hover prose/code and
//!   `diagnostics` shares diagnostic projection and severity presentation with
//!   the render pass and the header problem chip;
//! - `geometry` owns editor layout metrics, hit testing and text-navigation
//!   helpers; tab and display-column conversions delegate to the editor model's
//!   `editor::position` boundary.

mod chrome;
mod diagnostics;
mod geometry;
mod hover_markdown;
mod input;
mod lsp_overlays;
mod render;
#[cfg(test)]
mod tests;

use std::time::Instant;

use super::Tab;
use crate::editor::position::expand_tabs;
use crate::editor::{LiteralMatch, search};
use crate::syntax::{Highlighter, LineState};

// `EditorLayout` and `display_column_for_source` were `pub(super)` on the old
// single-file module; re-export them here so those `app`-visible paths remain.
pub(super) use crate::editor::position::display_column as display_column_for_source;
#[allow(unused_imports)] // compatibility re-export: no `app` caller names it yet
pub(super) use geometry::EditorLayout;

// -------------------------------------------------------------------------
// Caches and find state
// -------------------------------------------------------------------------

/// Per-tab cache of lexer state at line boundaries. Invalidated whenever the
/// document version or language changes. States are computed lazily up to the
/// furthest visible line.
pub struct HighlightCache {
    version: u64,
    language: Option<crate::syntax::Language>,
    states: Vec<LineState>,
}

impl Default for HighlightCache {
    fn default() -> Self {
        Self {
            version: u64::MAX,
            language: None,
            states: Vec::new(),
        }
    }
}

impl HighlightCache {
    pub fn clear(&mut self) {
        self.version = u64::MAX;
        self.language = None;
        self.states.clear();
    }

    /// State at the start of `line` (the state after the previous line).
    fn start_state(
        &mut self,
        highlighter: &Highlighter,
        doc: &crate::editor::Document,
        line: usize,
        tab_width: usize,
    ) -> LineState {
        let language = highlighter.language();
        if self.version != doc.version() || self.language != Some(language) {
            self.states.clear();
            self.version = doc.version();
            self.language = Some(language);
        }
        while self.states.len() < line {
            let current = self.states.len();
            let start = self.states.last().copied().unwrap_or_default();
            let display = expand_tabs(doc.line(current), tab_width);
            let (_, end) = highlighter.highlight_line(&display, start);
            self.states.push(end);
        }
        if line == 0 {
            LineState::default()
        } else {
            self.states.get(line - 1).copied().unwrap_or_default()
        }
    }
}

/// Find/replace state for a single tab.
pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub matches: Vec<LiteralMatch>,
    pub active: Option<usize>,
    pub needs_focus: bool,
    matches_version: u64,
    matches_query: String,
    matches_case: bool,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            open: false,
            replace_open: false,
            query: String::new(),
            replacement: String::new(),
            case_sensitive: false,
            matches: Vec::new(),
            active: None,
            needs_focus: false,
            matches_version: u64::MAX,
            matches_query: String::new(),
            matches_case: false,
        }
    }
}

impl FindState {
    pub fn invalidate(&mut self) {
        self.matches_version = u64::MAX;
    }

    /// Recompute matches when the document, query or case option changed.
    /// Active navigation state resets whenever results change so the next
    /// Enter/Shift+Enter starts relative to the cursor.
    pub fn refresh(&mut self, doc: &crate::editor::Document) {
        if !self.open {
            return;
        }
        let dirty = self.matches_version != doc.version()
            || self.matches_query != self.query
            || self.matches_case != self.case_sensitive;
        if !dirty {
            return;
        }
        self.matches = search::find_matches(doc.text(), &self.query, self.case_sensitive);
        self.matches_version = doc.version();
        self.matches_query = self.query.clone();
        self.matches_case = self.case_sensitive;
        self.active = None;
    }

    pub fn active_match(&self) -> Option<LiteralMatch> {
        self.active
            .and_then(|index| self.matches.get(index))
            .copied()
    }

    /// Move to the next/previous match and select it. Returns false when there
    /// is nothing to select.
    pub fn step(&mut self, doc: &mut crate::editor::Document, forward: bool) -> bool {
        self.refresh(doc);
        let count = self.matches.len();
        if count == 0 {
            self.active = None;
            return false;
        }
        let cursor = doc.cursor();
        let index = match (self.active, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => self
                .matches
                .iter()
                .position(|found| found.start >= cursor)
                .unwrap_or(0),
            (None, false) => self
                .matches
                .iter()
                .rposition(|found| found.start < cursor)
                .unwrap_or(count - 1),
        };
        self.active = Some(index);
        self.select_active(doc);
        true
    }

    pub fn select_active(&mut self, doc: &mut crate::editor::Document) {
        if let Some(found) = self.active_match() {
            doc.set_selection(found.start, found.end);
        }
    }

    /// Pick the active match, or the next one at/after the cursor.
    fn active_or_next(&mut self, doc: &crate::editor::Document) -> Option<usize> {
        self.refresh(doc);
        if self.matches.is_empty() {
            self.active = None;
            return None;
        }
        if let Some(index) = self.active.filter(|index| *index < self.matches.len()) {
            return Some(index);
        }
        let cursor = doc.cursor();
        let index = self
            .matches
            .iter()
            .position(|found| found.start >= cursor)
            .unwrap_or(0);
        self.active = Some(index);
        Some(index)
    }
}

impl Tab {
    pub fn find_step(&mut self, forward: bool) -> bool {
        let stepped = self.find.step(&mut self.doc, forward);
        if stepped {
            self.reveal_cursor = true;
            self.blink_reset = Instant::now();
        }
        stepped
    }

    /// Replace the current (or next) match and advance to the following one.
    pub fn replace_current_match(&mut self) -> bool {
        let Some(index) = self.find.active_or_next(&self.doc) else {
            return false;
        };
        let Some(found) = self.find.matches.get(index).copied() else {
            return false;
        };
        let replacement = self.find.replacement.clone();
        self.doc
            .replace_text_range(found.start, found.end, &replacement);
        self.find.invalidate();
        self.find.refresh(&self.doc);
        self.find.active = None;
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        // Advance to the next remaining match, wrapping if needed.
        self.find.step(&mut self.doc, true);
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        true
    }

    pub fn replace_all_matches(&mut self) -> usize {
        let count = self.doc.replace_all(
            &self.find.query,
            &self.find.replacement,
            self.find.case_sensitive,
        );
        self.find.invalidate();
        self.find.refresh(&self.doc);
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        count
    }
}
