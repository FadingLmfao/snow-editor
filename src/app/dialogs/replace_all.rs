//! Confirmation dialog for replacing matches across workspace files.
//!
//! Shows match/file counts, a query -> replacement preview and the active
//! literal/regex + case mode before delegating to the explorer project-replace
//! job. The actual rewrite and safety logic stays in the workspace layer.

use eframe::egui::{self, Align2, Color32, Key, Rect, pos2, vec2};

use crate::app::SnowApp;
use crate::app::widgets::{self, ButtonKind};
use crate::ui::icons::Icon;
use crate::ui::theme::{mono, sans};

use super::{Dialog, dialog_frame};

impl SnowApp {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_replace_all_dialog(
        &mut self,
        ctx: &egui::Context,
        query: String,
        replacement: String,
        case_sensitive: bool,
        use_regex: bool,
        hits: usize,
        files: usize,
    ) {
        let palette = self.palette();
        let width = 520.0;
        let height = 252.0;
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Replace across files?",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let heading = format!(
                "{} match{} in {} file{} will be replaced:",
                hits,
                if hits == 1 { "" } else { "es" },
                files,
                if files == 1 { "" } else { "s" }
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                Align2::LEFT_TOP,
                heading,
                sans(12.0),
                palette.text_muted,
            );
            let preview_box = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 82.0),
                vec2(width - 48.0, 52.0),
            );
            widgets::paint_surface(ui, preview_box, 7, palette.input, palette.border);
            let mode = match (use_regex, case_sensitive) {
                (true, true) => "regex · Aa",
                (true, false) => "regex",
                (false, true) => "literal · Aa",
                (false, false) => "literal",
            };
            let mode_galley =
                painter.layout_no_wrap(mode.to_owned(), sans(9.5), palette.text_faint);
            painter.galley(
                pos2(
                    preview_box.right() - 12.0 - mode_galley.size().x,
                    preview_box.top() + 8.0,
                ),
                mode_galley,
                Color32::PLACEHOLDER,
            );
            let query_galley = widgets::truncated_galley(
                ctx,
                if query.is_empty() { "(empty)" } else { &query },
                mono(11.5),
                palette.rose,
                width - 170.0,
            );
            painter.galley(
                pos2(preview_box.left() + 12.0, preview_box.top() + 8.0),
                query_galley,
                Color32::PLACEHOLDER,
            );
            let replacement_galley = widgets::truncated_galley(
                ctx,
                if replacement.is_empty() {
                    "(empty)"
                } else {
                    &replacement
                },
                mono(11.5),
                palette.green,
                width - 170.0,
            );
            painter.galley(
                pos2(preview_box.left() + 12.0, preview_box.top() + 28.0),
                replacement_galley,
                Color32::PLACEHOLDER,
            );
            let warning = painter.layout(
                "Files with unsaved changes are skipped. Files are rewritten on disk; this cannot be undone automatically."
                    .to_owned(),
                sans(11.0),
                palette.amber,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 146.0),
                warning,
                Color32::PLACEHOLDER,
            );
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let replace_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 112.0, buttons_y),
                vec2(112.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(replace_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "replace-all-confirm",
                replace_rect,
                "Replace all",
                Some(Icon::Replace),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "replace-all-cancel",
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
            self.start_project_replace(query, replacement, case_sensitive, use_regex);
            self.dialog = None;
            widgets::clear_text_focus(ctx);
        } else {
            self.dialog = Some(Dialog::ReplaceAll {
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            });
        }
    }
}
