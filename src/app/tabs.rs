//! Tab lifecycle and tab-specific operations: open/activate/close/save/save
//! as/revert/reload, unsaved-close flows, line comment/move/duplicate
//! operations, file dialogs and find/go-to-line entry points.
//!
//! Document content editing and rendering belong to `editor` / `editor_view`;
//! this module coordinates tab state and the prompts/filesystem steps around
//! it. Close prompts are rendered by `palette`/`dialogs`; the flow methods here
//! decide which prompt to show and what to do when it resolves.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{Context, ViewportCommand};

use crate::editor::{Document, Position};
use crate::workspace::watch::FileStamp;

use super::displayable_path;
use super::palette::{Dialog, PathPurpose};
use super::state::{
    PendingClose, SaveOutcome, SnowApp, StatusKind, Tab, ToastKind, apply_editor_settings,
};
use super::widgets;

impl SnowApp {
    // ---------------------------------------------------------------------
    // Tabs and files
    // ---------------------------------------------------------------------

    pub(super) fn activate_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.active_tab != Some(index) {
            self.active_tab = Some(index);
            self.tabs[index].blink_reset = Instant::now();
        }
        if let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) {
            self.reveal_in_tree(&path);
        }
        self.context_menu = None;
        self.persist_session();
        self.flush_drafts_now();
    }

    pub(super) fn new_untitled(&mut self) {
        let title = format!("Untitled-{}", self.next_untitled);
        self.next_untitled += 1;
        let doc = Document::from_text("");
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = Tab::new(id, doc, title.clone(), &self.settings);
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        self.active_tab = Some(index);
        self.tabs[index].reveal_cursor = true;
        self.suppress_editor_input = true;
        self.push_status(format!("Created {title}"), StatusKind::Info);
        self.persist_session();
    }

    pub(super) fn open_file(&mut self, path: &Path) {
        let canonical = match fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) => {
                self.push_toast(
                    ToastKind::Error,
                    format!(
                        "Could not open `{}`: {error}",
                        displayable_path(path).display()
                    ),
                );
                return;
            }
        };
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.doc.path() == Some(canonical.as_path()))
        {
            self.activate_tab(index);
            return;
        }
        match Document::from_path(&canonical) {
            Ok(doc) => {
                let title = canonical
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| displayable_path(&canonical).display().to_string());
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let mut tab = Tab::new(id, doc, title, &self.settings);
                tab.reveal_cursor = true;
                self.tabs.push(tab);
                let index = self.tabs.len() - 1;
                self.active_tab = Some(index);
                self.reveal_in_tree(&canonical);
                self.suppress_editor_input = true;
                self.persist_session();
            }
            Err(error) => {
                self.push_toast(ToastKind::Error, format!("Could not open file: {error}"));
            }
        }
    }

    /// Close a tab without prompting. Callers must handle dirty-state prompts
    /// first (see [`Self::request_close_tab`]).
    pub(super) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab_id = self.tabs[index].id;
        let was_active = self.active_tab == Some(index);
        self.tabs.remove(index);
        self.lsp_close_tab(tab_id);
        match self.active_tab {
            Some(active) if self.tabs.is_empty() => {
                self.active_tab = None;
                let _ = active;
            }
            Some(active) if active == index => {
                let next = index.min(self.tabs.len() - 1);
                self.active_tab = Some(next);
            }
            Some(active) if active > index => {
                self.active_tab = Some(active - 1);
            }
            _ => {}
        }
        if was_active {
            if let Some(path) = self
                .active_tab_ref()
                .and_then(|tab| tab.doc.path().map(Path::to_path_buf))
            {
                self.reveal_in_tree(&path);
            } else {
                self.selected_entry = None;
            }
        }
        self.context_menu = None;
        self.persist_session();
    }

    pub(super) fn close_tab_by_id(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            self.close_tab(index);
        }
    }

    pub(super) fn request_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.doc.is_dirty() {
            let id = tab.id;
            let name = tab.title.clone();
            self.pending_close = Some(PendingClose::Tab(id));
            self.dialog = Some(Dialog::unsaved(id, PendingClose::Tab(id), name));
            self.suppress_editor_input = true;
        } else {
            self.close_tab(index);
        }
    }

    pub(super) fn request_close_active_tab(&mut self) {
        if let Some(index) = self.active_tab {
            self.request_close_tab(index);
        }
    }

    pub(super) fn request_close_app(&mut self, ctx: &Context) {
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.is_dirty() && !self.discard_on_close.contains(&tab.id))
        {
            self.pending_close = Some(PendingClose::App);
            self.continue_app_close(ctx);
        } else {
            self.closing_now = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Show the unsaved-changes prompt for the next dirty tab, or close the
    /// window when none remain.
    pub(super) fn continue_app_close(&mut self, ctx: &Context) {
        self.palette_overlay = None;
        self.context_menu = None;
        self.discard_on_close
            .retain(|id| self.tabs.iter().any(|tab| tab.id == *id));
        let next = self
            .tabs
            .iter()
            .find(|tab| tab.doc.is_dirty() && !self.discard_on_close.contains(&tab.id))
            .map(|tab| (tab.id, tab.title.clone()));
        if let Some((tab_id, name)) = next {
            self.pending_close = Some(PendingClose::App);
            self.dialog = Some(Dialog::unsaved(tab_id, PendingClose::App, name));
            self.suppress_editor_input = true;
        } else {
            self.dialog = None;
            self.pending_close = None;
            self.closing_now = true;
            self.flush_drafts_now();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    pub(super) fn finish_saved_close(&mut self, tab_id: u64, pending: PendingClose, ctx: &Context) {
        match pending {
            PendingClose::Tab(_) => {
                self.dialog = None;
                self.pending_close = None;
                self.close_tab_by_id(tab_id);
                widgets::clear_text_focus(ctx);
            }
            PendingClose::App => {
                self.discard_on_close.remove(&tab_id);
                self.continue_app_close(ctx);
            }
        }
    }

    pub(super) fn finish_discarded_close(
        &mut self,
        tab_id: u64,
        pending: PendingClose,
        ctx: &Context,
    ) {
        match pending {
            PendingClose::Tab(_) => {
                self.dialog = None;
                self.pending_close = None;
                self.close_tab_by_id(tab_id);
                widgets::clear_text_focus(ctx);
            }
            PendingClose::App => {
                self.discard_on_close.insert(tab_id);
                self.continue_app_close(ctx);
            }
        }
    }

    pub(super) fn cancel_close_flow(&mut self, ctx: &Context) {
        if self.pending_close == Some(PendingClose::App) {
            self.discard_on_close.clear();
        }
        self.dialog = None;
        self.pending_close = None;
        widgets::clear_text_focus(ctx);
    }

    pub(super) fn save_tab(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get(index) else {
            return Err("That editor tab is no longer open.".to_owned());
        };
        if tab.doc.path().is_none() {
            return Err("This file has not been saved yet.".to_owned());
        }
        // Format with the language server before writing when enabled; a
        // failure/timeout falls back to saving the current text unchanged.
        self.lsp_format_before_save(index);
        let Some(tab) = self.tabs.get_mut(index) else {
            return Err("That editor tab is no longer open.".to_owned());
        };
        match tab.doc.save() {
            Ok(()) => {
                let name = tab.title.clone();
                let saved_path = tab.doc.path().map(Path::to_path_buf);
                tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
                tab.disk_conflict = false;
                if let Some(path) = saved_path {
                    self.update_tree_watch_parent(&path);
                }
                self.lsp_on_saved(index);
                self.push_status(format!("Saved {name}"), StatusKind::Success);
                // On-disk contents changed: any visible project-search hits are
                // now potentially stale, so let the worker re-run.
                self.search.invalidate_results();
                self.request_git_refresh();
                Ok(())
            }
            Err(error) => {
                let message = format!("Could not save: {error}");
                self.push_toast(ToastKind::Error, message.clone());
                Err(message)
            }
        }
    }

    pub(super) fn save_active(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status("No file is open to save", StatusKind::Info);
            return;
        };
        if self.tabs[index].doc.path().is_none() {
            let _ = self.save_as_dialog(index);
        } else {
            let _ = self.save_tab(index);
        }
    }

    pub(super) fn save_all(&mut self) {
        let dirty: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.doc.path().is_some() && tab.doc.is_dirty())
            .map(|(index, _)| index)
            .collect();
        if dirty.is_empty() {
            self.push_status("No unsaved changes to save", StatusKind::Info);
            return;
        }
        let mut saved = 0usize;
        let mut failed = 0usize;
        for index in dirty {
            match self.save_tab(index) {
                Ok(()) => saved += 1,
                Err(_) => failed += 1,
            }
        }
        let mut summary = format!("Saved {saved} file{}", if saved == 1 { "" } else { "s" });
        if failed > 0 {
            summary.push_str(&format!(" · {failed} failed"));
        }
        self.push_status(
            summary,
            if failed > 0 {
                StatusKind::Error
            } else {
                StatusKind::Success
            },
        );
    }

    pub(super) fn request_revert_active_file(&mut self) {
        let Some(tab) = self.active_tab_ref() else {
            self.push_status("No file is open to revert", StatusKind::Info);
            return;
        };
        if tab.doc.path().is_none() {
            self.push_status(
                "Save the untitled document before reverting",
                StatusKind::Info,
            );
            return;
        }
        let tab_id = tab.id;
        let name = tab.title.clone();
        self.dialog = Some(Dialog::Revert {
            tab_id,
            name,
            error: None,
        });
        self.suppress_editor_input = true;
    }

    /// Reload a tab from its on-disk file, discarding in-memory edits and
    /// resetting undo/highlight caches.
    pub(super) fn revert_tab(&mut self, tab_id: u64) -> Result<(), String> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return Err("That document is no longer open.".to_owned());
        };
        let path = self.tabs[index]
            .doc
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| "This document has never been saved.".to_owned())?;
        let mut document = Document::from_path(&path).map_err(|error| error.to_string())?;
        apply_editor_settings(&mut document, self.tabs[index].language, &self.settings);
        let title = self.tabs[index].title.clone();
        let tab = &mut self.tabs[index];
        tab.doc = document;
        tab.highlight.clear();
        tab.find.invalidate();
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        tab.max_cols_version = u64::MAX;
        tab.bracket_cache = None;
        tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
        tab.disk_conflict = false;
        self.lsp_resync_tab(tab_id);
        self.push_status(format!("Reverted {title}"), StatusKind::Success);
        self.request_git_refresh();
        Ok(())
    }

    /// Reload a tab from disk while keeping its cursor near where it was.
    /// Used by external-change reloads and project-wide replace; clears
    /// highlight/find/bracket caches and leaves the undo history fresh.
    pub(super) fn reload_tab_preserving_cursor(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get(index) else {
            return Err("That document is no longer open.".to_owned());
        };
        let path = tab
            .doc
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| "This document has never been saved.".to_owned())?;
        let tab_id = tab.id;
        let language = tab.language;
        let old_cursor = tab.doc.cursor();
        let mut document = Document::from_path(&path).map_err(|error| error.to_string())?;
        apply_editor_settings(&mut document, language, &self.settings);
        let line = old_cursor.line.min(document.line_count().saturating_sub(1));
        let column = old_cursor.column.min(document.line(line).chars().count());
        document.set_cursor(Position::new(line, column), false);
        let tab = &mut self.tabs[index];
        tab.doc = document;
        tab.highlight.clear();
        tab.find.invalidate();
        tab.blink_reset = Instant::now();
        tab.max_cols_version = u64::MAX;
        tab.bracket_cache = None;
        tab.disk_stamp = FileStamp::read(&path);
        tab.disk_conflict = false;
        self.lsp_resync_tab(tab_id);
        Ok(())
    }

    pub(super) fn save_as_dialog(&mut self, index: usize) -> SaveOutcome {
        let Some(tab) = self.tabs.get(index) else {
            return SaveOutcome::Failed;
        };
        let suggested = tab.title.clone();
        let start = tab
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(displayable_path)
            .or_else(|| self.workspace_root().map(displayable_path));

        if !cfg!(windows) {
            self.dialog = Some(Dialog::path_prompt(
                PathPurpose::SaveAsTab(index),
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
            return SaveOutcome::Cancelled;
        }

        match crate::ui::platform::pick_save_path(&suggested, start.as_deref()) {
            Some(path) => self.save_tab_as_path(index, &path),
            None => SaveOutcome::Cancelled,
        }
    }

    pub(super) fn save_tab_as_path(&mut self, index: usize, path: &Path) -> SaveOutcome {
        if index >= self.tabs.len() {
            return SaveOutcome::Failed;
        }
        let canonical = canonical_file_path(path);
        if self
            .tabs
            .iter()
            .enumerate()
            .any(|(other, tab)| other != index && tab.doc.path() == Some(canonical.as_path()))
        {
            let message = format!(
                "`{}` is already open in another tab. Close that tab before saving here.",
                displayable_path(&canonical).display()
            );
            self.push_toast(ToastKind::Error, message);
            return SaveOutcome::Failed;
        }
        // Untitled documents have no LSP URI yet; existing files format before
        // being written under their new name.
        self.lsp_format_before_save(index);
        let Some(tab) = self.tabs.get_mut(index) else {
            return SaveOutcome::Failed;
        };
        if let Err(error) = tab.doc.save_as(path) {
            let message = format!("Could not save: {error}");
            self.push_toast(ToastKind::Error, message);
            return SaveOutcome::Failed;
        }
        {
            let Some(tab) = self.tabs.get_mut(index) else {
                return SaveOutcome::Failed;
            };
            tab.doc.update_path(canonical.clone());
            tab.sync_after_path_change(&canonical, &self.settings);
            tab.disk_stamp = FileStamp::read(&canonical);
            tab.disk_conflict = false;
        }
        self.update_tree_watch_parent(&canonical);
        self.selected_entry = Some(canonical.clone());
        if self
            .workspace_root()
            .is_some_and(|root| canonical.starts_with(root))
        {
            self.reveal_in_tree(&canonical);
            self.start_refresh();
        }
        self.lsp_on_saved(index);
        self.persist_session();
        self.flush_drafts_now();
        let name = self
            .tabs
            .get(index)
            .map(|tab| tab.title.clone())
            .unwrap_or_default();
        self.push_status(format!("Saved {name}"), StatusKind::Success);
        SaveOutcome::Saved
    }

    // ---------------------------------------------------------------------
    // Line operations
    // ---------------------------------------------------------------------

    pub(super) fn toggle_line_comment(&mut self) {
        let Some(index) = self.active_tab else {
            return;
        };
        let Some(token) = self
            .tabs
            .get(index)
            .and_then(|tab| tab.language.line_comment())
        else {
            self.push_status(
                "Line comments are not available for this language",
                StatusKind::Info,
            );
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.toggle_line_comments(token)
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    pub(super) fn move_active_lines(&mut self, up: bool) {
        let Some(index) = self.active_tab else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.move_lines(up)
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    pub(super) fn duplicate_active_lines(&mut self) {
        let Some(index) = self.active_tab else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.duplicate_lines()
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    // ---------------------------------------------------------------------
    // File dialogs
    // ---------------------------------------------------------------------

    pub(super) fn open_file_dialog(&mut self, _ctx: &Context) {
        let start = self.workspace_root().map(displayable_path).or_else(|| {
            self.active_tab_ref()
                .and_then(|tab| tab.doc.path())
                .and_then(Path::parent)
                .map(displayable_path)
        });
        if cfg!(windows) {
            if let Some(path) = crate::ui::platform::pick_file(start.as_deref()) {
                self.open_file(&path);
            }
        } else {
            self.dialog = Some(Dialog::path_prompt(
                PathPurpose::OpenFile,
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
        }
    }

    pub(super) fn open_folder_dialog(&mut self, _ctx: &Context) {
        let start = self.workspace_root().map(displayable_path);
        if cfg!(windows) {
            if let Some(path) = crate::ui::platform::pick_folder(start.as_deref()) {
                self.start_open_folder(path);
            }
        } else {
            self.dialog = Some(Dialog::path_prompt(
                PathPurpose::OpenFolder,
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
        }
    }

    // ---------------------------------------------------------------------
    // Find / replace / go to line
    // ---------------------------------------------------------------------

    pub(super) fn open_find(&mut self, replace: bool) {
        let Some(tab) = self.active_tab_mut() else {
            self.push_status("Open a file before searching", StatusKind::Info);
            return;
        };
        let selected = tab.doc.selected_text();
        if !selected.is_empty() && !selected.contains('\n') && selected.chars().count() <= 200 {
            tab.find.query = selected;
        }
        tab.find.open = true;
        tab.find.replace_open = replace;
        tab.find.needs_focus = true;
        tab.find.invalidate();
        tab.find.refresh(&tab.doc);
        self.suppress_editor_input = true;
    }

    pub(super) fn close_find(&mut self, ctx: &Context) {
        if let Some(tab) = self.active_tab_mut() {
            tab.find.open = false;
            tab.find.replace_open = false;
            tab.find.needs_focus = false;
        }
        widgets::clear_text_focus(ctx);
    }

    pub(super) fn open_go_to_line(&mut self) {
        let Some(tab) = self.active_tab_ref() else {
            self.push_status("Open a file before jumping to a line", StatusKind::Info);
            return;
        };
        let line_count = tab.doc.line_count();
        self.dialog = Some(Dialog::GoToLine {
            input: String::new(),
            error: None,
            needs_focus: true,
            line_count,
        });
        self.suppress_editor_input = true;
    }

    pub(super) fn jump_to_line(&mut self, one_based_line: usize) -> Result<(), String> {
        let Some(tab) = self.active_tab_mut() else {
            return Err("No editor is open.".to_owned());
        };
        let line_count = tab.doc.line_count();
        if one_based_line == 0 || one_based_line > line_count {
            return Err(format!(
                "Line {one_based_line} is outside this file (1–{line_count})."
            ));
        }
        tab.doc
            .set_cursor(Position::new(one_based_line - 1, 0), false);
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        Ok(())
    }
}

/// Canonical identity for a file that may not exist yet.
fn canonical_file_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    path.to_path_buf()
}
