//! Command execution, keyboard shortcut handling and explorer-driven
//! filesystem mutations (rename/delete/create).
//!
//! The command catalogue and binding resolution live in [`super::commands`];
//! this module owns the `SnowApp` side that dispatches a [`CommandId`] to the
//! relevant tab, settings, workspace or panel operation. Handlers here only
//! coordinate; filesystem work stays in `workspace` and document mutation stays
//! in `editor`/`tabs`.

use std::path::{Path, PathBuf};

use eframe::egui::Context;

use crate::workspace;
use crate::workspace::watch::FileStamp;

use super::commands::{self, CommandId};
use super::palette::{Dialog, PaletteMode, PaletteState};
use super::state::{Activity, ShortcutEditorState, SnowApp, StatusKind};
use super::widgets;

impl SnowApp {
    // ---------------------------------------------------------------------
    // Keyboard shortcuts and commands
    // ---------------------------------------------------------------------

    pub(super) fn handle_shortcuts(&mut self, ctx: &Context) {
        if self.dialog.is_some()
            || self.palette_overlay.is_some()
            || self.context_menu.is_some()
            || self.diff_view.is_some()
        {
            return;
        }
        let bindings = commands::effective_shortcut_bindings(&self.settings.keybindings);
        let chosen = ctx.input_mut(|input| {
            for (modifiers, key, command) in &bindings {
                if input.consume_key(*modifiers, *key) {
                    return Some(*command);
                }
            }
            None
        });
        if let Some(id) = chosen {
            self.execute_command(id, ctx);
        }
    }

    pub(super) fn execute_command(&mut self, id: CommandId, ctx: &Context) {
        self.lsp_dismiss_popups();
        match id {
            CommandId::NewTextFile => {
                widgets::clear_text_focus(ctx);
                self.new_untitled();
            }
            CommandId::OpenFile => {
                widgets::clear_text_focus(ctx);
                self.open_file_dialog(ctx);
            }
            CommandId::OpenFolder => {
                widgets::clear_text_focus(ctx);
                self.open_folder_dialog(ctx);
            }
            CommandId::Save => self.save_active(),
            CommandId::SaveAs => {
                if let Some(index) = self.active_tab {
                    let _ = self.save_as_dialog(index);
                } else {
                    self.push_status("No file is open to save", StatusKind::Info);
                }
            }
            CommandId::SaveAll => self.save_all(),
            CommandId::RevertFile => self.request_revert_active_file(),
            CommandId::CloseTab => self.request_close_active_tab(),
            CommandId::QuickOpen => self.open_palette(PaletteMode::Files),
            CommandId::CommandPalette => self.open_palette(PaletteMode::Commands),
            CommandId::Find => self.open_find(false),
            CommandId::Replace => self.open_find(true),
            CommandId::GoToLine => self.open_go_to_line(),
            CommandId::ToggleSidebar => {
                widgets::clear_text_focus(ctx);
                self.toggle_sidebar();
            }
            CommandId::ToggleTheme => self.toggle_theme(ctx),
            CommandId::IncreaseFontSize => {
                self.adjust_font_size(1.0);
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::DecreaseFontSize => {
                self.adjust_font_size(-1.0);
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::ResetFontSize => {
                self.reset_font_size();
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::ShowExplorer => {
                widgets::clear_text_focus(ctx);
                self.active_activity = Activity::Explorer;
                self.sidebar_visible = true;
                self.context_menu = None;
            }
            CommandId::SearchInFiles => {
                self.active_activity = Activity::Search;
                self.sidebar_visible = true;
                self.search.needs_focus = true;
                self.context_menu = None;
                self.suppress_editor_input = true;
            }
            CommandId::OpenSettings => {
                widgets::clear_text_focus(ctx);
                self.open_settings();
            }
            CommandId::ReloadFolder => self.start_refresh(),
            CommandId::KeyboardShortcuts => {
                self.shortcut_editor = ShortcutEditorState::default();
                self.dialog = Some(Dialog::Shortcuts);
                self.suppress_editor_input = true;
            }
            CommandId::ToggleLineComment => self.toggle_line_comment(),
            CommandId::MoveLineUp => self.move_active_lines(true),
            CommandId::MoveLineDown => self.move_active_lines(false),
            CommandId::DuplicateLine => self.duplicate_active_lines(),
            CommandId::GoToSymbol => {
                if self.active_tab.is_some() {
                    self.open_palette(PaletteMode::Symbols);
                } else {
                    self.push_status("Open a file to jump to a symbol", StatusKind::Info);
                }
            }
            CommandId::RunDefaultTask => self.run_default_task(),
            CommandId::RunCargoCheck => self.run_task(crate::tasks::TaskKind::CargoCheck),
            CommandId::RunCargoTest => self.run_task(crate::tasks::TaskKind::CargoTest),
            CommandId::RunCargoRun => self.run_task(crate::tasks::TaskKind::CargoRun),
            CommandId::RunCurrentFile => self.run_task(crate::tasks::TaskKind::CurrentFile),
            CommandId::RunWorkspaceTask => {
                self.open_workspace_task_picker();
            }
            CommandId::StopTask => self.stop_task(),
            CommandId::ToggleOutput => self.toggle_output(),
            CommandId::OpenConsole => self.focus_console(),
            CommandId::ClearOutput => self.clear_output(),
            CommandId::ShowGit => {
                widgets::clear_text_focus(ctx);
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                self.context_menu = None;
                self.request_git_refresh();
            }
            CommandId::RefreshGit => {
                if self.workspace.is_some() {
                    self.request_git_refresh();
                    self.push_status("Refreshing Git status…", StatusKind::Info);
                } else {
                    self.push_status("Open a folder to refresh Git status", StatusKind::Info);
                }
            }
            CommandId::ShowDiff => self.show_active_file_diff(),
            CommandId::GoToDefinition => self.lsp_go_to_definition(),
            CommandId::ShowHover => self.lsp_show_hover_at_caret(),
            CommandId::TriggerCompletion => self.lsp_trigger_completion(),
            CommandId::FormatDocument => self.lsp_format_document(),
            CommandId::NextDiagnostic => self.lsp_step_diagnostic(true),
            CommandId::PreviousDiagnostic => self.lsp_step_diagnostic(false),
            CommandId::RestartLanguageServers => self.restart_language_servers(),
        }
    }

    pub(super) fn open_palette(&mut self, mode: PaletteMode) {
        self.palette_overlay = Some(PaletteState::new(mode));
        self.context_menu = None;
        self.suppress_editor_input = true;
    }

    // ---------------------------------------------------------------------
    // Dialog and filesystem mutation handlers
    // ---------------------------------------------------------------------

    pub(super) fn handle_rename(&mut self, target: &Path, new_name: &str) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let new_name = validate_entry_name(new_name)?;
        let relative = target
            .strip_prefix(&root)
            .map_err(|_| "That item is outside the open folder.".to_owned())?;
        if relative.as_os_str().is_empty() {
            return Err("The workspace root cannot be renamed.".to_owned());
        }
        let new_path = workspace::rename_path(&root, relative, &new_name)
            .map_err(|error| error.to_string())?;
        let settings = self.settings.clone();
        for tab in &mut self.tabs {
            let Some(path) = tab.doc.path().map(Path::to_path_buf) else {
                continue;
            };
            let updated = if path == target {
                Some(new_path.clone())
            } else if path.starts_with(target) {
                path.strip_prefix(target)
                    .ok()
                    .map(|suffix| new_path.join(suffix))
            } else {
                None
            };
            if let Some(updated) = updated {
                tab.doc.update_path(updated.clone());
                tab.sync_after_path_change(&updated, &settings);
                tab.disk_stamp = FileStamp::read(&updated);
                tab.disk_conflict = false;
            }
        }
        let remapped: Vec<(PathBuf, PathBuf)> = self
            .expanded_dirs
            .iter()
            .filter(|path| *path == target || path.starts_with(target))
            .map(|path| {
                let updated = if path == target {
                    new_path.clone()
                } else {
                    path.strip_prefix(target)
                        .map(|suffix| new_path.join(suffix))
                        .unwrap_or_else(|_| path.clone())
                };
                (path.clone(), updated)
            })
            .collect();
        for (old, new) in remapped {
            self.expanded_dirs.remove(&old);
            self.expanded_dirs.insert(new);
        }
        if let Some(selected) = &self.selected_entry {
            if selected == target {
                self.selected_entry = Some(new_path.clone());
            } else if selected.starts_with(target)
                && let Ok(suffix) = selected.strip_prefix(target)
            {
                self.selected_entry = Some(new_path.join(suffix));
            }
        }
        self.persist_session();
        self.start_refresh();
        self.push_status("Renamed item", StatusKind::Success);
        Ok(())
    }

    pub(super) fn handle_delete(&mut self, target: &Path) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let relative = target
            .strip_prefix(&root)
            .map_err(|_| "That item is outside the open folder.".to_owned())?;
        if relative.as_os_str().is_empty() {
            return Err("The workspace root cannot be deleted.".to_owned());
        }
        let affected = |path: &Path| path == target || path.starts_with(target);
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.is_dirty() && tab.doc.path().is_some_and(affected))
        {
            return Err(
                "Save or close unsaved files inside that item before deleting it.".to_owned(),
            );
        }
        workspace::delete_path(&root, relative).map_err(|error| error.to_string())?;
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| tab.doc.path().is_some_and(affected))
            .map(|tab| tab.id)
            .collect();
        for id in ids {
            self.close_tab_by_id(id);
        }
        self.expanded_dirs
            .retain(|path| path != target && !path.starts_with(target));
        if self.selected_entry.as_deref().is_some_and(affected) {
            self.selected_entry = None;
        }
        self.start_refresh();
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_owned());
        self.push_status(format!("Deleted {name}"), StatusKind::Success);
        Ok(())
    }

    pub(super) fn handle_new_entry(
        &mut self,
        parent: &Path,
        is_dir: bool,
        raw_name: &str,
    ) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let name = validate_entry_name(raw_name)?;
        let parent_relative = parent
            .strip_prefix(&root)
            .map_err(|_| "That folder is outside the open workspace.".to_owned())?;
        let relative = parent_relative.join(&name);
        let created = if is_dir {
            workspace::create_dir(&root, &relative).map_err(|error| error.to_string())?
        } else {
            workspace::create_file(&root, &relative).map_err(|error| error.to_string())?
        };
        self.expanded_dirs.insert(parent.to_path_buf());
        self.selected_entry = Some(created.clone());
        self.start_refresh();
        if !is_dir {
            self.open_file(&created);
            self.push_status(format!("Created {name}"), StatusKind::Success);
        } else {
            self.push_status(format!("Created folder {name}"), StatusKind::Success);
        }
        Ok(())
    }

    /// Parent directory used when the explorer's "new file/folder" actions are
    /// triggered without a context menu.
    pub(super) fn new_entry_parent(&self) -> Option<PathBuf> {
        let workspace = self.workspace.as_ref()?;
        let root = workspace.index.root.clone();
        let Some(selected) = &self.selected_entry else {
            return Some(root);
        };
        if workspace.index.dirs.contains_key(selected) {
            Some(selected.clone())
        } else {
            selected
                .parent()
                .filter(|parent| parent.starts_with(&root))
                .map(Path::to_path_buf)
                .or(Some(root))
        }
    }
}

/// Reject empty names, path separators and traversal segments before calling
/// into the workspace layer (which repeats these checks defensively).
pub(super) fn validate_entry_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Enter a name.".to_owned());
    }
    if name == "." || name == ".." {
        return Err("`.` and `..` are not valid names.".to_owned());
    }
    if name.contains(['/', '\\', '\0']) {
        return Err("Names cannot contain path separators.".to_owned());
    }
    if name.chars().any(|character| character.is_control()) {
        return Err("Names cannot contain control characters.".to_owned());
    }
    if name.len() > 240 {
        return Err("That name is too long.".to_owned());
    }
    if cfg!(windows) && name.ends_with(['.', ' ']) {
        return Err("Windows file names cannot end with a space or period.".to_owned());
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_name_validation_rejects_traversal_and_separators() {
        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name("   ").is_err());
        assert!(validate_entry_name(".").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("a\\b").is_err());
        assert!(validate_entry_name("bad\0name").is_err());
        assert!(validate_entry_name("line\nbreak").is_err());
        assert_eq!(validate_entry_name("  main.rs  ").unwrap(), "main.rs");
        assert_eq!(validate_entry_name("notes 2.txt").unwrap(), "notes 2.txt");
    }
}
