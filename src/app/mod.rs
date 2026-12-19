//! SnowEditor application shell.
//!
//! `SnowApp` (defined in `state`) owns all long-lived state (workspace index,
//! tabs, overlays, dialogs, toasts). This module is the entry point: it
//! declares the application submodules, constructs `SnowApp` at startup and
//! implements [`eframe::App`] to drive per-frame orchestration.
//!
//! Behaviour is split by responsibility so the frame loop reads as high-level
//! coordination:
//! - `state`: state types, constants, `SnowApp` fields and accessors.
//! - `tabs`: tab lifecycle, save/revert/reload, line operations, find/go-to-line.
//! - `session`: session persistence, draft recovery and auto-save.
//! - `settings`: preferences, theme/font/indent, sidebar and settings panel.
//! - `workspace_sync`: folder scanning, file/tree watching and task reload.
//! - `dispatch`: command execution, shortcuts and explorer file operations.
//! - `commands`: command catalogue and shortcut binding resolution.
//!
//! Painting stays in the sibling UI modules (`chrome`, `explorer`,
//! `editor_view`, `palette`, `dialogs`, `git_view`, `output`, `diff_view`).

#![allow(clippy::field_reassign_with_default)]

mod chrome;
mod commands;
mod dialogs;
mod diff_view;
mod dispatch;
mod editor_view;
mod explorer;
#[cfg(debug_assertions)]
mod fixture;
mod git_view;
mod lsp;
mod output;
mod palette;
mod session;
mod settings;
mod state;
mod tabs;
mod widgets;
mod workspace_sync;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Frame, Rect, ViewportCommand};

use crate::config::Settings;
use crate::tasks::config::TaskConfig;
use crate::ui::theme::{apply_theme, install_fonts};

pub(super) use commands::encode_shortcut;
use lsp::LspState;
use palette::Dialog;
pub(super) use state::ShortcutEditorState;
pub use state::{
    Activity, BracketCache, CONTENT_MARGIN, EDITOR_HEADER_HEIGHT, Launch, PANEL_GAP, PANEL_RADIUS,
    PendingClose, SIDEBAR_WIDTH, SaveOutcome, ScanJob, ScanKind, SnowApp, StatusKind,
    StatusMessage, TAB_STRIP_HEIGHT, TITLEBAR_HEIGHT, Tab, Toast, ToastKind, WorkspaceState,
};

#[cfg(debug_assertions)]
use fixture::FixtureScreenshot;

impl SnowApp {
    /// Construct the application: install fonts, load preferences and apply the
    /// saved theme, then open the launch target or restore the previous
    /// session (last folder, open files and active document) unless disabled.
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> Self {
        install_fonts(&cc.egui_ctx);
        let outcome = Settings::load();
        let settings = outcome.settings;
        apply_theme(&cc.egui_ctx, settings.theme.palette());
        let mut app = Self {
            applied_theme: settings.theme,
            settings,
            workspace: None,
            expanded_dirs: HashSet::new(),
            scan_job: None,
            refresh_after_open: false,
            workspace_generation: 0,
            active_activity: Activity::Explorer,
            sidebar_visible: true,
            selected_entry: None,
            context_menu: None,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            next_untitled: 1,
            palette_overlay: None,
            dialog: None,
            diff_view: None,
            search: explorer::ProjectSearchState::default(),
            git: git_view::GitState::default(),
            task: output::TaskPanel::default(),
            task_config: TaskConfig::default(),
            lsp: LspState::default(),
            shortcut_editor: ShortcutEditorState::default(),
            toasts: Vec::new(),
            status: None,
            pending_close: None,
            discard_on_close: HashSet::new(),
            closing_now: false,
            window_maximized: false,
            editor_rect: Rect::NOTHING,
            suppress_editor_input: false,
            last_title: String::new(),
            last_disk_poll: Instant::now(),
            tree_watch: Vec::new(),
            last_tree_poll: Instant::now(),
            auto_save_last: Instant::now(),
            draft_recovery: launch.restore,
            saved_drafts: Vec::new(),
            last_draft_flush: Instant::now(),
            draft_write_failed: false,
            #[cfg(debug_assertions)]
            fixture_screenshot: None,
            #[cfg(debug_assertions)]
            fixture_lsp: None,
            #[cfg(debug_assertions)]
            fixture_lsp_ready: None,
        };
        if let Some(warning) = outcome.warning {
            app.push_toast(ToastKind::Warning, warning);
        }
        #[cfg(debug_assertions)]
        {
            if let Ok(fixture) = std::env::var("SNOW_UI_FIXTURE")
                && !fixture.trim().is_empty()
            {
                if let Some(path) = std::env::var_os("SNOW_SCREENSHOT") {
                    let delay_ms = std::env::var("SNOW_SCREENSHOT_DELAY_MS")
                        .ok()
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(1200);
                    app.fixture_screenshot = Some(FixtureScreenshot {
                        path: PathBuf::from(path),
                        deadline: Instant::now() + Duration::from_millis(delay_ms),
                        requested: false,
                    });
                }
                app.apply_ui_fixture(launch.path.as_deref(), &fixture, &cc.egui_ctx);
                return app;
            }
        }
        if let Some(path) = launch.path {
            if path.is_dir() {
                app.start_open_folder(path);
            } else if path.is_file() {
                app.open_file(&path);
            } else {
                app.push_toast(
                    ToastKind::Error,
                    format!("The path `{}` does not exist.", path.display()),
                );
            }
        } else if launch.restore {
            if let Some(folder) = app.settings.last_folder().map(Path::to_path_buf)
                && folder.is_dir()
            {
                app.start_open_folder(folder);
            }
            let session_files = app.settings.session_files.clone();
            let active_file = app.settings.active_file.clone();
            for path in session_files {
                if path.is_file() {
                    app.open_file(&path);
                }
            }
            if let Some(active) = active_file
                && let Some(index) = app
                    .tabs
                    .iter()
                    .position(|tab| tab.doc.path() == Some(active.as_path()))
            {
                app.activate_tab(index);
            }
            app.persist_session();
        }
        if app.draft_recovery {
            app.restore_untitled_drafts();
        }
        app
    }

    fn compute_title(&self) -> String {
        let mut title = String::from("SnowEditor");
        if let Some(workspace) = &self.workspace {
            title.push_str(" — ");
            title.push_str(&workspace.index.root_name);
        }
        if let Some(tab) = self.active_tab_ref() {
            title.push_str(" — ");
            if tab.doc.is_dirty() {
                title.push_str("● ");
            }
            title.push_str(&tab.title);
        }
        title
    }
}

impl eframe::App for SnowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.window_maximized = ctx
            .input(|input| input.viewport().maximized)
            .unwrap_or(self.window_maximized);
        #[cfg(debug_assertions)]
        self.advance_fixture_screenshot(ctx);
        if self.applied_theme != self.settings.theme {
            apply_theme(ctx, self.settings.theme.palette());
            self.applied_theme = self.settings.theme;
        }

        self.poll_workspace_scan(ctx);
        self.advance_task(ctx);
        self.advance_git(ctx);
        self.advance_project_search(ctx);
        self.advance_project_replace(ctx);
        self.advance_file_watch(ctx);
        self.advance_auto_save(ctx);
        self.advance_draft_recovery(ctx);
        self.advance_tree_watch(ctx);
        self.prune_transient(ctx);
        self.advance_lsp(ctx);

        if ctx.input(|input| input.viewport().close_requested()) && !self.closing_now {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.dialog.is_some()
                || self.palette_overlay.is_some()
                || self.context_menu.is_some()
            {
                // A close request while an overlay is open dismisses the topmost
                // overlay instead of being silently swallowed.
                if matches!(self.dialog, Some(Dialog::Unsaved { .. })) {
                    self.cancel_close_flow(ctx);
                } else if self.dialog.is_some() {
                    self.dismiss_dialog(ctx);
                } else if self.palette_overlay.is_some() {
                    self.palette_overlay = None;
                    widgets::clear_text_focus(ctx);
                } else {
                    self.context_menu = None;
                }
            } else if self.pending_close.is_none() {
                self.pending_close = Some(PendingClose::App);
                self.continue_app_close(ctx);
            }
        }

        self.handle_lsp_popup_keys(ctx);
        self.handle_shortcuts(ctx);

        let palette = self.palette();
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.canvas))
            .show(ui, |ui| {
                self.show_root(ui);
            });

        self.handle_resize_edges(ctx);
        self.show_context_menu(ctx);
        self.show_find_overlay(ctx);
        self.show_lsp_overlays(ctx);
        self.show_palette_overlay(ctx);
        self.show_dialog(ctx);
        self.show_diff_overlay(ctx);
        self.show_toasts(ctx);

        let title = self.compute_title();
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        if self.scan_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        self.suppress_editor_input = false;
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let color = self.palette().canvas;
        [
            color.r() as f32 / 255.0,
            color.g() as f32 / 255.0,
            color.b() as f32 / 255.0,
            1.0,
        ]
    }
}

/// Remove the Windows `\\?\` verbatim prefix for display and recent-folder
/// storage. The canonical form is still used for all path identity checks.
pub(super) fn displayable_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displayable_path_strips_verbatim_prefix() {
        assert_eq!(
            displayable_path(Path::new(r"\\?\C:\work\snow")),
            PathBuf::from(r"C:\work\snow")
        );
        assert_eq!(
            displayable_path(Path::new(r"\\?\UNC\server\share\snow")),
            PathBuf::from(r"\\server\share\snow")
        );
        assert_eq!(
            displayable_path(Path::new("relative/path")),
            PathBuf::from("relative/path")
        );
    }
}
