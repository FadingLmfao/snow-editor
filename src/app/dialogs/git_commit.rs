//! Commit-message dialog for the staged changes in the repository.
//!
//! Validates that a message is present and something is staged before handing the
//! message to the git view commit flow. The staged count and branch are read only
//! for the summary line shown above the input.

use eframe::egui::{self, Align2, Id, Key, Rect, pos2, vec2};

use crate::app::SnowApp;
use crate::app::widgets::{self, ButtonKind};
use crate::ui::icons::Icon;
use crate::ui::theme::sans;

use super::{Dialog, dialog_frame};

impl SnowApp {
    pub(super) fn show_git_commit_dialog(
        &mut self,
        ctx: &egui::Context,
        mut message: String,
        needs_focus: bool,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 480.0;
        let height = 232.0;
        let staged = self
            .git
            .status()
            .map(|status| status.entries.iter().filter(|entry| entry.staged).count())
            .unwrap_or(0);
        let branch = self
            .git
            .status()
            .map(|status| status.branch.clone())
            .unwrap_or_default();
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Commit staged changes",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let summary = format!(
                "{} file{} staged on branch {}.",
                staged,
                if staged == 1 { "" } else { "s" },
                if branch.is_empty() { "?" } else { &branch }
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 52.0),
                Align2::LEFT_TOP,
                summary,
                sans(12.0),
                palette.text_muted,
            );
            let input_rect = Rect::from_min_max(
                pos2(rect.left() + 24.0, rect.top() + 76.0),
                pos2(rect.right() - 24.0, rect.top() + 110.0),
            );
            let response = widgets::singleline_input(
                ui,
                "git-commit-input",
                input_rect,
                &mut message,
                "Commit message",
                sans(12.5),
                14.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                self.suppress_editor_input = true;
            }
            let input_focused = ui.memory(|memory| memory.has_focus(Id::new("git-commit-input")));
            if input_focused && ui.input(|input| input.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            if let Some(error) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 120.0),
                    Align2::LEFT_TOP,
                    error.clone(),
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 120.0),
                    Align2::LEFT_TOP,
                    "This commits everything currently staged in the repository.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let commit_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 96.0, buttons_y),
                vec2(96.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(commit_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "git-commit-confirm",
                commit_rect,
                "Commit",
                Some(Icon::Check),
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "git-commit-cancel",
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
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            if message.trim().is_empty() {
                self.dialog = Some(Dialog::GitCommit {
                    message,
                    needs_focus: true,
                    error: Some("Enter a commit message.".to_owned()),
                });
            } else if self
                .git
                .status()
                .is_none_or(|status| !status.entries.iter().any(|entry| entry.staged))
            {
                self.dialog = Some(Dialog::GitCommit {
                    message,
                    needs_focus: true,
                    error: Some("Nothing is staged to commit.".to_owned()),
                });
            } else {
                self.start_git_commit(message);
                self.dialog = None;
                widgets::clear_text_focus(ctx);
            }
        } else {
            self.dialog = Some(Dialog::GitCommit {
                message,
                needs_focus: false,
                error,
            });
        }
    }
}
