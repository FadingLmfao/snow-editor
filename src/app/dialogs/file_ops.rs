//! Workspace file-management dialogs: new file/folder, rename, delete and revert.
//!
//! Each dialog validates through the matching `SnowApp::handle_*` / `revert_tab`
//! operation and keeps its input (and error) on screen when the operation fails.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, Id, Key, Rect, pos2, vec2};

use crate::app::SnowApp;
use crate::app::widgets::{self, ButtonKind, DIALOG_INPUT_ID};
use crate::ui::icons::Icon;
use crate::ui::theme::sans;

use super::{Dialog, dialog_frame};

impl SnowApp {
    pub(super) fn show_new_entry_dialog(
        &mut self,
        ctx: &egui::Context,
        parent: PathBuf,
        is_dir: bool,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 430.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let parent_display = self
            .workspace
            .as_ref()
            .map(|workspace| {
                let relative = parent
                    .strip_prefix(&workspace.index.root)
                    .ok()
                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                if relative.is_empty() {
                    format!("In {}", workspace.index.root_name)
                } else {
                    format!("In {}/{}", workspace.index.root_name, relative)
                }
            })
            .unwrap_or_default();
        let location = if parent_display.is_empty() {
            "In the open folder".to_owned()
        } else {
            parent_display
        };
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                if is_dir { "New Folder" } else { "New File" },
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let location_galley = widgets::truncated_galley(
                ui.ctx(),
                &location,
                sans(11.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                location_galley,
                Color32::PLACEHOLDER,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                if is_dir { "Folder name" } else { "File name" },
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            match &error {
                Some(message) => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        message,
                        sans(11.0),
                        palette.rose,
                    );
                }
                None => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        "Names cannot contain / or \\.",
                        sans(11.0),
                        palette.text_faint,
                    );
                }
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let create_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(create_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "new-entry-create",
                create_rect,
                "Create",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "new-entry-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_new_entry(&parent, is_dir, &input) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::NewEntry {
                        parent,
                        is_dir,
                        input,
                        error: Some(message),
                        needs_focus: true,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::NewEntry {
                parent,
                is_dir,
                input,
                error,
                needs_focus: false,
            });
        }
    }

    pub(super) fn show_rename_dialog(
        &mut self,
        ctx: &egui::Context,
        target: PathBuf,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 430.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let old_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Rename",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let subtitle = widgets::truncated_galley(
                ui.ctx(),
                &format!("Renaming “{old_name}”"),
                sans(11.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                subtitle,
                Color32::PLACEHOLDER,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                "New name",
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            match &error {
                Some(message) => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        message,
                        sans(11.0),
                        palette.rose,
                    );
                }
                None => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        "Open editors keep their contents and follow the new path.",
                        sans(11.0),
                        palette.text_faint,
                    );
                }
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let rename_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(rename_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "rename-confirm",
                rename_rect,
                "Rename",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "rename-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_rename(&target, &input) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Rename {
                        target,
                        input,
                        error: Some(message),
                        needs_focus: true,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Rename {
                target,
                input,
                error,
                needs_focus: false,
            });
        }
    }

    pub(super) fn show_delete_dialog(
        &mut self,
        ctx: &egui::Context,
        target: PathBuf,
        is_dir: bool,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 450.0;
        let height = 204.0;
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_owned());
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                format!("Delete “{name}”?"),
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message = if is_dir {
                "This folder and everything inside it will be permanently deleted. Open editors inside it will be closed."
            } else {
                "This file will be permanently deleted, and its open document will be closed."
            };
            let message_galley = painter.layout(
                message.to_owned(),
                sans(12.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            let hint_y = rect.top() + 110.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "This cannot be undone.",
                    sans(11.0),
                    palette.amber,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let delete_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(delete_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "delete-confirm",
                delete_rect,
                "Delete",
                Some(Icon::Trash),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "delete-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_delete(&target) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Delete {
                        target,
                        is_dir,
                        error: Some(message),
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Delete {
                target,
                is_dir,
                error,
            });
        }
    }

    pub(super) fn show_revert_dialog(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        name: String,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 460.0;
        let height = 196.0;
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                format!("Revert “{name}” from disk?"),
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message_galley = painter.layout(
                "In-memory edits will be discarded and the file reloaded from disk. The undo history for this document will be reset."
                    .to_owned(),
                sans(12.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            let hint_y = rect.top() + 112.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "This cannot be undone.",
                    sans(11.0),
                    palette.amber,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let revert_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 102.0, buttons_y),
                vec2(102.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(revert_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "revert-confirm",
                revert_rect,
                "Revert",
                Some(Icon::Refresh),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "revert-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.revert_tab(tab_id) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Revert {
                        tab_id,
                        name,
                        error: Some(message),
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Revert {
                tab_id,
                name,
                error,
            });
        }
    }
}
