//! Modal dialog definitions, lifecycle dispatch and the shared dialog frame.
//!
//! `SnowApp::dialog` holds at most one modal at a time. `show_dialog` takes it out,
//! renders it, and lets each dialog decide whether to close, restore its state
//! with an error, or hand off to a follow-up dialog (for example an unsaved close
//! that needs Save As). Sibling modules only construct `Dialog` values and store
//! them in `SnowApp::dialog`; rendering and transitions live in this module and
//! its submodules, grouped by dialog family:
//!
//! * `close`: unsaved-changes prompt for closing a tab or the app.
//! * `file_ops`: new entry, rename, delete and revert confirmations.
//! * `git_commit`: commit message prompt for staged changes.
//! * `prompts`: go-to-line and path prompt input dialogs.
//! * `replace_all`: project-wide replace confirmation.
//! * `shortcuts`: keyboard shortcut sheet and rebinding capture flow.

mod close;
mod file_ops;
mod git_commit;
mod prompts;
mod replace_all;
mod shortcuts;

use std::path::PathBuf;

use eframe::egui::{self, Id, Rect, Sense, Ui, pos2, vec2};

use crate::app::widgets;
use crate::app::{PendingClose, SnowApp};
use crate::ui::theme::Palette;

pub(super) enum PathPurpose {
    OpenFolder,
    OpenFile,
    SaveAsTab(usize),
}

pub(super) enum Dialog {
    Unsaved {
        tab_id: u64,
        pending: PendingClose,
        name: String,
        error: Option<String>,
    },
    NewEntry {
        parent: PathBuf,
        is_dir: bool,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
    Rename {
        target: PathBuf,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
    Delete {
        target: PathBuf,
        is_dir: bool,
        error: Option<String>,
    },
    Revert {
        tab_id: u64,
        name: String,
        error: Option<String>,
    },
    ReplaceAll {
        query: String,
        replacement: String,
        case_sensitive: bool,
        use_regex: bool,
        hits: usize,
        files: usize,
    },
    GitCommit {
        message: String,
        needs_focus: bool,
        error: Option<String>,
    },
    GoToLine {
        input: String,
        error: Option<String>,
        needs_focus: bool,
        line_count: usize,
    },
    Shortcuts,
    PathPrompt {
        purpose: PathPurpose,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
}

impl Dialog {
    pub(super) fn unsaved(tab_id: u64, pending: PendingClose, name: String) -> Self {
        Self::Unsaved {
            tab_id,
            pending,
            name,
            error: None,
        }
    }

    pub(super) fn new_entry(parent: PathBuf, is_dir: bool) -> Self {
        Self::NewEntry {
            parent,
            is_dir,
            input: String::new(),
            error: None,
            needs_focus: true,
        }
    }

    pub(super) fn rename(target: PathBuf, current_name: &str) -> Self {
        Self::Rename {
            target,
            input: current_name.to_owned(),
            error: None,
            needs_focus: true,
        }
    }

    pub(super) fn delete(target: PathBuf, is_dir: bool) -> Self {
        Self::Delete {
            target,
            is_dir,
            error: None,
        }
    }

    pub(super) fn path_prompt(purpose: PathPurpose, input: String) -> Self {
        Self::PathPrompt {
            purpose,
            input,
            error: None,
            needs_focus: true,
        }
    }
}

impl SnowApp {
    pub(super) fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.suppress_editor_input = true;
        match dialog {
            Dialog::Unsaved {
                tab_id,
                pending,
                name,
                error,
            } => self.show_unsaved_dialog(ctx, tab_id, pending, name, error),
            Dialog::NewEntry {
                parent,
                is_dir,
                input,
                error,
                needs_focus,
            } => self.show_new_entry_dialog(ctx, parent, is_dir, input, error, needs_focus),
            Dialog::Rename {
                target,
                input,
                error,
                needs_focus,
            } => self.show_rename_dialog(ctx, target, input, error, needs_focus),
            Dialog::Delete {
                target,
                is_dir,
                error,
            } => self.show_delete_dialog(ctx, target, is_dir, error),
            Dialog::Revert {
                tab_id,
                name,
                error,
            } => self.show_revert_dialog(ctx, tab_id, name, error),
            Dialog::ReplaceAll {
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            } => self.show_replace_all_dialog(
                ctx,
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            ),
            Dialog::GitCommit {
                message,
                needs_focus,
                error,
            } => self.show_git_commit_dialog(ctx, message, needs_focus, error),
            Dialog::GoToLine {
                input,
                error,
                needs_focus,
                line_count,
            } => self.show_goto_line_dialog(ctx, input, error, needs_focus, line_count),
            Dialog::Shortcuts => self.show_shortcuts_dialog(ctx),
            Dialog::PathPrompt {
                purpose,
                input,
                error,
                needs_focus,
            } => self.show_path_prompt_dialog(ctx, purpose, input, error, needs_focus),
        }
        if self.dialog.is_some() {
            self.suppress_editor_input = true;
        }
    }

    pub(super) fn dismiss_dialog(&mut self, ctx: &egui::Context) {
        self.dialog = None;
        self.shortcut_editor = Default::default();
        widgets::clear_text_focus(ctx);
        if self.pending_close.is_some() {
            self.pending_close = None;
            self.discard_on_close.clear();
        }
    }
}

/// Common modal backdrop + surface. Returns `(clicked_outside, closure_result)`.
fn dialog_frame<R>(
    ctx: &egui::Context,
    width: f32,
    height: f32,
    palette: &Palette,
    add: impl FnOnce(&mut Ui, Rect) -> R,
) -> (bool, R) {
    let screen = ctx.content_rect();
    let pos = pos2(
        (screen.center().x - width / 2.0).clamp(
            screen.left() + 12.0,
            (screen.right() - width - 12.0).max(screen.left() + 12.0),
        ),
        (screen.center().y - height / 2.0).clamp(
            screen.top() + 12.0,
            (screen.bottom() - height - 12.0).max(screen.top() + 12.0),
        ),
    );
    let rect = Rect::from_min_size(pos, vec2(width, height));
    let mut outside = false;
    egui::Area::new(Id::new("snow-dialog-backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let response = ui.interact(screen, Id::new("snow-dialog-backdrop-hit"), Sense::click());
            ui.painter().rect_filled(screen, 0, palette.backdrop);
            let pointer_outside = ui.input(|input| {
                input
                    .pointer
                    .interact_pos()
                    .is_none_or(|pointer| !rect.contains(pointer))
            });
            if response.clicked() && pointer_outside {
                outside = true;
            }
        });
    let mut result: Option<R> = None;
    egui::Area::new(Id::new("snow-dialog"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            widgets::paint_shadow(ui, rect, 13, palette);
            widgets::paint_surface(ui, rect, 13, palette.overlay, palette.border_strong);
            result = Some(add(ui, rect));
        });
    (outside, result.expect("dialog content closure always runs"))
}
