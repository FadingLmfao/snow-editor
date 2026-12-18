//! Single-field prompt dialogs: go-to-line and path entry.
//!
//! Both dialogs reuse the shared `DIALOG_INPUT_ID` text field (only one modal can
//! be open), submit on Enter while focused, and keep the entered text plus an error
//! on screen when validation fails. Path prompts are the fallback when a native
//! file picker is unavailable and route through the same open/save handlers as the
//! native picker.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Id, Key, Rect, pos2, vec2};

use crate::app::SaveOutcome;
use crate::app::SnowApp;
use crate::app::widgets::{self, ButtonKind, DIALOG_INPUT_ID};
use crate::ui::theme::sans;

use super::{Dialog, PathPurpose, dialog_frame};

impl SnowApp {
    pub(super) fn show_goto_line_dialog(
        &mut self,
        ctx: &egui::Context,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
        line_count: usize,
    ) {
        let palette = self.palette();
        let width = 390.0;
        let height = 206.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Go to Line",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                Align2::LEFT_TOP,
                format!("Line number between 1 and {line_count}"),
                sans(11.0),
                palette.text_muted,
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
                "Line number",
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
                    "Type a line number and press Enter.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let go_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 78.0, buttons_y),
                vec2(78.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(go_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "goto-line-go",
                go_rect,
                "Go",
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
                "goto-line-cancel",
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
            let trimmed = input.trim();
            let parsed = if trimmed.is_empty() {
                Err("Enter a line number.".to_owned())
            } else {
                trimmed
                    .parse::<usize>()
                    .map_err(|_| "Enter a whole number for the line.".to_owned())
            };
            let result = match parsed {
                Ok(line) => self.jump_to_line(line),
                Err(message) => Err(message),
            };
            match result {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                    self.suppress_editor_input = true;
                }
                Err(message) => {
                    self.dialog = Some(Dialog::GoToLine {
                        input,
                        error: Some(message),
                        needs_focus: true,
                        line_count,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::GoToLine {
                input,
                error,
                needs_focus: false,
                line_count,
            });
        }
    }

    pub(super) fn show_path_prompt_dialog(
        &mut self,
        ctx: &egui::Context,
        purpose: PathPurpose,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 540.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let (title, verb) = match &purpose {
            PathPurpose::OpenFolder => ("Open Folder", "Open"),
            PathPurpose::OpenFile => ("Open File", "Open"),
            PathPurpose::SaveAsTab(_) => ("Save As", "Save"),
        };
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                title,
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                Align2::LEFT_TOP,
                "Enter an absolute path.",
                sans(11.0),
                palette.text_muted,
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
                "Path",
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
                    "The native file picker is not available on this platform.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let confirm_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(confirm_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "path-confirm",
                confirm_rect,
                verb,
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
                "path-cancel",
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
            let trimmed = input.trim();
            if trimmed.is_empty() {
                self.dialog = Some(Dialog::PathPrompt {
                    purpose,
                    input,
                    error: Some("Enter a path.".to_owned()),
                    needs_focus: true,
                });
                return;
            }
            let path = PathBuf::from(trimmed);
            match purpose {
                PathPurpose::OpenFolder => {
                    if path.is_dir() {
                        self.dialog = None;
                        widgets::clear_text_focus(ctx);
                        self.start_open_folder(path);
                    } else {
                        self.dialog = Some(Dialog::PathPrompt {
                            purpose: PathPurpose::OpenFolder,
                            input,
                            error: Some("That folder does not exist.".to_owned()),
                            needs_focus: true,
                        });
                    }
                }
                PathPurpose::OpenFile => {
                    if path.is_file() {
                        self.dialog = None;
                        widgets::clear_text_focus(ctx);
                        self.open_file(&path);
                    } else {
                        self.dialog = Some(Dialog::PathPrompt {
                            purpose: PathPurpose::OpenFile,
                            input,
                            error: Some("That file does not exist.".to_owned()),
                            needs_focus: true,
                        });
                    }
                }
                PathPurpose::SaveAsTab(index) => {
                    if index >= self.tabs.len() {
                        self.dismiss_dialog(ctx);
                        return;
                    }
                    let outcome = self.save_tab_as_path(index, &path);
                    match outcome {
                        SaveOutcome::Saved => {
                            self.dialog = None;
                            widgets::clear_text_focus(ctx);
                            if let Some(pending) = self.pending_close
                                && let Some(tab_id) = self.tabs.get(index).map(|tab| tab.id)
                            {
                                self.finish_saved_close(tab_id, pending, ctx);
                            }
                        }
                        _ => {
                            self.dialog = Some(Dialog::PathPrompt {
                                purpose: PathPurpose::SaveAsTab(index),
                                input,
                                error: Some("Could not save to that path.".to_owned()),
                                needs_focus: true,
                            });
                        }
                    }
                }
            }
        } else {
            self.dialog = Some(Dialog::PathPrompt {
                purpose,
                input,
                error,
                needs_focus: false,
            });
        }
    }
}
