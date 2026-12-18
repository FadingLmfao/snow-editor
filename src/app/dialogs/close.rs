//! Unsaved-changes prompt shown when closing a tab or the whole app.
//!
//! Save runs the regular save path (falling back to Save As for untitled tabs)
//! and then resumes the pending close; Don't Save discards the close target;
//! Cancel aborts the close flow. Errors are shown in place so the flow can be
//! retried without losing the pending close state.

use eframe::egui::{self, Align2, Color32, Key, Rect, pos2, vec2};

use crate::app::widgets::{self, ButtonKind};
use crate::app::{PendingClose, SaveOutcome, SnowApp};
use crate::ui::theme::sans;

use super::{Dialog, dialog_frame};

impl SnowApp {
    pub(super) fn show_unsaved_dialog(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        pending: PendingClose,
        name: String,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 480.0;
        let height = 206.0;
        let mut action: Option<u8> = None; // 0 cancel, 1 save, 2 discard
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 22.0),
                Align2::LEFT_TOP,
                "Save changes?",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message = format!("“{name}” has unsaved changes. Save them before closing?");
            let message_galley =
                painter.layout(message, sans(12.0), palette.text_muted, width - 48.0);
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            if let Some(error) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 108.0),
                    Align2::LEFT_TOP,
                    error,
                    sans(11.0),
                    palette.rose,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let save_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 86.0, buttons_y),
                vec2(86.0, 34.0),
            );
            let discard_rect = Rect::from_min_size(
                pos2(save_rect.left() - 10.0 - 104.0, buttons_y),
                vec2(104.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(discard_rect.left() - 10.0 - 82.0, buttons_y),
                vec2(82.0, 34.0),
            );
            if widgets::button(
                ui,
                "unsaved-save",
                save_rect,
                "Save",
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
                "unsaved-discard",
                discard_rect,
                "Don't Save",
                None,
                ButtonKind::Secondary,
                palette,
            )
            .clicked()
            {
                action = Some(2);
            }
            if widgets::button(
                ui,
                "unsaved-cancel",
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
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.cancel_close_flow(ctx);
            return;
        }
        match action {
            Some(1) => {
                let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
                    self.cancel_close_flow(ctx);
                    return;
                };
                if self.tabs[index].doc.path().is_some() {
                    match self.save_tab(index) {
                        Ok(()) => self.finish_saved_close(tab_id, pending, ctx),
                        Err(message) => {
                            self.dialog = Some(Dialog::Unsaved {
                                tab_id,
                                pending,
                                name,
                                error: Some(message),
                            });
                        }
                    }
                } else {
                    let outcome = self.save_as_dialog(index);
                    match outcome {
                        SaveOutcome::Saved => self.finish_saved_close(tab_id, pending, ctx),
                        SaveOutcome::Failed => {
                            if self.dialog.is_none() {
                                self.dialog = Some(Dialog::Unsaved {
                                    tab_id,
                                    pending,
                                    name,
                                    error: Some("Could not save the file.".to_owned()),
                                });
                            }
                        }
                        SaveOutcome::Cancelled => {
                            if self.dialog.is_none() {
                                self.dialog = Some(Dialog::Unsaved {
                                    tab_id,
                                    pending,
                                    name,
                                    error: None,
                                });
                            }
                        }
                    }
                }
            }
            Some(2) => self.finish_discarded_close(tab_id, pending, ctx),
            _ => {
                self.dialog = Some(Dialog::Unsaved {
                    tab_id,
                    pending,
                    name,
                    error,
                });
            }
        }
    }
}
