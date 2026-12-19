//! Session persistence, crash-recovery drafts and periodic auto-save.
//!
//! Open document paths and the active document are remembered in
//! `settings.json`; unsaved Untitled buffers are mirrored to the drafts file so
//! they can be recovered on the next launch. Auto-save only touches documents
//! that already have a path and skips tabs flagged with a disk conflict.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::Context;

use crate::config::drafts;
use crate::editor::{Document, Position};
use crate::workspace::watch::FileStamp;

use super::state::{SnowApp, StatusKind, Tab, ToastKind};

impl SnowApp {
    /// Periodically save dirty documents that already have a file path.
    /// Tabs showing a disk-change conflict are skipped so auto-save never
    /// silently overwrites external edits.
    pub(super) fn advance_auto_save(&mut self, ctx: &Context) {
        if !self.settings.auto_save {
            return;
        }
        let has_candidate = self
            .tabs
            .iter()
            .any(|tab| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict);
        if !has_candidate {
            return;
        }
        let interval = Duration::from_millis(1200);
        let elapsed = self.auto_save_last.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.auto_save_last = Instant::now();
        let indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict)
            .map(|(index, _)| index)
            .collect();
        let mut saved = 0usize;
        let mut first_error: Option<String> = None;
        let mut saved_paths: Vec<PathBuf> = Vec::new();
        let mut saved_indices: Vec<usize> = Vec::new();
        for index in indices {
            let Some(tab) = self.tabs.get_mut(index) else {
                continue;
            };
            match tab.doc.save() {
                Ok(()) => {
                    tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
                    tab.disk_conflict = false;
                    if let Some(path) = tab.doc.path() {
                        saved_paths.push(path.to_path_buf());
                    }
                    saved += 1;
                    saved_indices.push(index);
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                }
            }
        }
        for path in saved_paths {
            self.update_tree_watch_parent(&path);
        }
        for index in saved_indices {
            self.lsp_on_saved(index);
        }
        if saved > 0 {
            self.push_status(
                format!(
                    "Auto-saved {saved} file{}",
                    if saved == 1 { "" } else { "s" }
                ),
                StatusKind::Info,
            );
            self.search.invalidate_results();
            self.request_git_refresh();
        }
        if let Some(error) = first_error {
            self.push_toast(ToastKind::Error, format!("Auto-save failed: {error}"));
        }
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict)
        {
            ctx.request_repaint_after(interval);
        }
    }

    fn current_drafts(&self) -> Vec<drafts::Draft> {
        self.tabs
            .iter()
            .filter(|tab| !self.discard_on_close.contains(&tab.id))
            .filter(|tab| tab.doc.path().is_none())
            .filter(|tab| tab.doc.is_dirty() || !tab.doc.text().is_empty())
            .map(|tab| {
                let cursor = tab.doc.cursor();
                drafts::Draft {
                    title: tab.title.clone(),
                    content: tab.doc.text().to_owned(),
                    cursor_line: cursor.line,
                    cursor_column: cursor.column,
                }
            })
            .collect()
    }

    /// Write the current Untitled drafts to disk (or remove the drafts file
    /// when none remain). Does nothing when recovery is disabled.
    pub(super) fn flush_drafts_now(&mut self) {
        if !self.draft_recovery {
            return;
        }
        let current = self.current_drafts();
        if current == self.saved_drafts {
            return;
        }
        let result = if current.is_empty() {
            drafts::clear()
        } else {
            drafts::save(&current)
        };
        match result {
            Ok(()) => {
                self.saved_drafts = current;
                self.draft_write_failed = false;
            }
            Err(error) => {
                if !self.draft_write_failed {
                    self.draft_write_failed = true;
                    self.push_toast(
                        ToastKind::Error,
                        format!("Could not save recovery drafts: {error}"),
                    );
                }
            }
        }
    }

    /// Debounced (~500 ms) snapshot of Untitled buffers for crash recovery.
    pub(super) fn advance_draft_recovery(&mut self, ctx: &Context) {
        if !self.draft_recovery {
            return;
        }
        if self.current_drafts() == self.saved_drafts {
            return;
        }
        let interval = Duration::from_millis(500);
        let elapsed = self.last_draft_flush.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.last_draft_flush = Instant::now();
        self.flush_drafts_now();
    }

    /// Reopen Untitled buffers that were captured in the drafts file during the
    /// previous session, restoring their cursors and numbering.
    pub(super) fn restore_untitled_drafts(&mut self) {
        let loaded = drafts::load();
        if loaded.is_empty() {
            return;
        }
        let mut max_untitled = 0u32;
        for draft in &loaded {
            if let Some(number) = draft
                .title
                .strip_prefix("Untitled-")
                .and_then(|value| value.parse::<u32>().ok())
            {
                max_untitled = max_untitled.max(number);
            }
        }
        self.next_untitled = self.next_untitled.max(max_untitled.saturating_add(1));
        let mut created = Vec::new();
        for draft in &loaded {
            let mut document = Document::from_recovered_text(&draft.content);
            let line = draft
                .cursor_line
                .min(document.line_count().saturating_sub(1));
            let column = draft.cursor_column.min(document.line(line).chars().count());
            document.set_cursor(Position::new(line, column), false);
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            let mut tab = Tab::new(id, document, draft.title.clone(), &self.settings);
            tab.reveal_cursor = false;
            self.tabs.push(tab);
            created.push(self.tabs.len() - 1);
        }
        if self.active_tab.is_none()
            && let Some(index) = created.last().copied()
        {
            self.active_tab = Some(index);
        }
        let count = created.len();
        self.saved_drafts = loaded;
        self.push_status(
            format!(
                "Recovered {count} unsaved draft{}",
                if count == 1 { "" } else { "s" }
            ),
            StatusKind::Info,
        );
        self.push_toast(
            ToastKind::Info,
            format!(
                "Recovered {count} unsaved draft{} from the previous session.",
                if count == 1 { "" } else { "s" }
            ),
        );
    }

    /// Remember the open documents for the next launch. Only writes settings
    /// when the document set or active document actually changed.
    pub(super) fn persist_session(&mut self) {
        let files: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let active = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf));
        let previous_files = self.settings.session_files.clone();
        let previous_active = self.settings.active_file.clone();
        self.settings.remember_session(&files, active.as_deref());
        if previous_files != self.settings.session_files
            || previous_active != self.settings.active_file
        {
            self.persist_settings();
        }
    }
}
