//! Welcome screen and the empty-editor card shown when a workspace is open but
//! no document is. Purely presentational: actions delegate to `SnowApp` dialog
//! and tab methods.

use std::path::PathBuf;

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::super::widgets::{self, ButtonKind};
use super::super::{SnowApp, ToastKind, displayable_path, encode_shortcut};
use super::backdrop::paint_specimen_card;
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{display, medium, sans, with_alpha};

impl SnowApp {
    pub(in crate::app) fn show_welcome(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(rect);

        let show_card = rect.width() >= 1040.0;
        let margin_left = (rect.width() * 0.085).clamp(48.0, 112.0);
        let left_x = rect.left() + margin_left;
        let card_width = 440.0;
        let card_height = 292.0;
        let card_rect = Rect::from_min_size(
            pos2(
                rect.right() - (rect.width() * 0.075).clamp(56.0, 108.0) - card_width,
                rect.top() + ((rect.height() - card_height) * 0.5 - 8.0).max(24.0),
            ),
            vec2(card_width, card_height),
        );
        let left_limit = if show_card {
            (card_rect.left() - left_x - 44.0).max(360.0)
        } else {
            (rect.width() - margin_left * 2.0).min(600.0)
        };
        if !show_card && rect.width() >= 760.0 {
            let center = pos2(rect.right() - 150.0, rect.top() + rect.height() * 0.5);
            paint_icon(
                &painter,
                Rect::from_center_size(center, Vec2::splat(300.0)),
                Icon::Snowflake,
                IconStyle::new(with_alpha(palette.accent, 0.08)).stroke(0.08),
            );
        }

        let mut y = rect.top() + (rect.height() * 0.135).clamp(44.0, 120.0);

        let eyebrow = widgets::tracked_galley(
            &ctx,
            "SNOWEDITOR   ·   NATIVE CODE EDITOR",
            medium(9.5),
            palette.accent,
            1.65,
        );
        painter.galley(pos2(left_x, y), eyebrow, Color32::PLACEHOLDER);
        y += 32.0;

        // "Write in quiet." with the final period in the ember accent.
        let heading_size = (rect.height() * 0.085).clamp(46.0, 68.0);
        let mut heading_job = LayoutJob::default();
        heading_job.wrap = TextWrapping {
            max_width: left_limit + 48.0,
            ..Default::default()
        };
        let mut heading_format = TextFormat::simple(display(heading_size), palette.text);
        heading_format.extra_letter_spacing = -heading_size * 0.02;
        heading_job.append("Write in quiet", 0.0, heading_format);
        let mut period_format = TextFormat::simple(display(heading_size), palette.accent);
        period_format.extra_letter_spacing = -heading_size * 0.02;
        heading_job.append(".", 0.0, period_format);
        let heading = ctx.fonts_mut(|fonts| fonts.layout_job(heading_job));
        let heading_height = heading.size().y;
        painter.galley(pos2(left_x, y), heading, Color32::PLACEHOLDER);
        y += heading_height + 6.0;

        let subcopy = "A fast, local-first code editor for focused work.\nNo account, no telemetry — just you and the code.";
        let sub_galley = painter.layout(
            subcopy.to_owned(),
            sans(13.0),
            palette.text_muted,
            left_limit.min(440.0),
        );
        painter.galley(pos2(left_x, y), sub_galley.clone(), Color32::PLACEHOLDER);
        y += sub_galley.size().y + 28.0;

        // Primary actions.
        let actions: [(&str, Icon, ButtonKind, f32); 3] = [
            ("Open folder", Icon::Folder, ButtonKind::Primary, 150.0),
            ("Open file", Icon::File, ButtonKind::Secondary, 136.0),
            ("New file", Icon::Plus, ButtonKind::Ghost, 108.0),
        ];
        let mut x = left_x;
        let button_height = 40.0;
        let mut open_folder = false;
        let mut open_file = false;
        let mut new_file = false;
        for (label, icon, kind, width) in actions {
            let button_rect = Rect::from_min_size(pos2(x, y), vec2(width, button_height));
            let response = widgets::button(
                ui,
                ("welcome-action", label),
                button_rect,
                label,
                Some(icon),
                kind,
                palette,
            );
            if response.clicked() {
                match label {
                    "Open folder" => open_folder = true,
                    "Open file" => open_file = true,
                    _ => new_file = true,
                }
            }
            x += width + 10.0;
        }
        y += button_height + 38.0;

        // Recent workspaces.
        let recent_entries: Vec<PathBuf> = self
            .settings
            .recent_folders
            .iter()
            .filter(|path| path.exists())
            .take(4)
            .cloned()
            .collect();
        let recents_label = widgets::tracked_galley(
            &ctx,
            "CONTINUE WHERE YOU LEFT OFF",
            medium(9.0),
            palette.text_faint,
            1.4,
        );
        painter.galley(pos2(left_x, y), recents_label, Color32::PLACEHOLDER);
        y += 22.0;

        let max_rows = (((rect.bottom() - y - 46.0) / 46.0).floor() as usize).clamp(0, 4);
        let mut open_recent: Option<PathBuf> = None;
        if recent_entries.is_empty() {
            painter.text(
                pos2(left_x, y + 4.0),
                Align2::LEFT_TOP,
                "No recent folders yet — open a workspace to begin.",
                sans(12.0),
                palette.text_faint,
            );
        } else {
            let row_width = left_limit.min(430.0);
            for (index, path) in recent_entries.iter().take(max_rows).enumerate() {
                let row_rect =
                    Rect::from_min_size(pos2(left_x - 10.0, y), vec2(row_width + 10.0, 44.0));
                let response = ui
                    .interact(row_rect, Id::new(("snow-recent", index)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                let hovered = response.hovered();
                if hovered {
                    painter.rect_filled(row_rect, CornerRadius::same(9), palette.hover);
                }
                let tile = Rect::from_center_size(
                    pos2(left_x + 13.0, row_rect.center().y),
                    vec2(28.0, 28.0),
                );
                painter.rect_filled(
                    tile,
                    CornerRadius::same(8),
                    if hovered {
                        palette.raised
                    } else {
                        palette.panel
                    },
                );
                painter.rect_stroke(
                    tile,
                    CornerRadius::same(8),
                    Stroke::new(1.0, palette.border),
                    StrokeKind::Inside,
                );
                paint_icon(
                    &painter,
                    Rect::from_center_size(tile.center(), Vec2::splat(14.0)),
                    Icon::Folder,
                    IconStyle::new(if hovered {
                        palette.accent
                    } else {
                        palette.text_muted
                    })
                    .stroke(1.4),
                );
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let name_galley = widgets::truncated_galley(
                    &ctx,
                    &name,
                    medium(12.5),
                    palette.text,
                    row_width - 90.0,
                );
                painter.galley(
                    pos2(left_x + 38.0, y + 6.0),
                    name_galley,
                    Color32::PLACEHOLDER,
                );
                let path_galley = widgets::truncated_galley(
                    &ctx,
                    &displayable_path(path).display().to_string(),
                    sans(10.5),
                    palette.text_faint,
                    row_width - 90.0,
                );
                painter.galley(
                    pos2(left_x + 38.0, y + 24.0),
                    path_galley,
                    Color32::PLACEHOLDER,
                );
                if hovered {
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(row_rect.right() - 22.0, row_rect.center().y),
                            Vec2::splat(15.0),
                        ),
                        Icon::ArrowRight,
                        IconStyle::new(palette.accent).stroke(1.4),
                    );
                }
                if response.clicked() {
                    open_recent = Some(path.clone());
                }
                y += 46.0;
            }
        }

        // Footer: product provenance without invented metrics.
        let footer_y = rect.bottom() - 24.0;
        painter.text(
            pos2(left_x, footer_y),
            Align2::LEFT_CENTER,
            "v0.1.0   ·   Built in Rust   ·   Local-first",
            sans(10.0),
            palette.text_faint,
        );
        if show_card {
            let palette_hint = format!(
                "{}   COMMAND PALETTE",
                encode_shortcut("Ctrl+Shift+P").to_uppercase()
            );
            let hint =
                widgets::tracked_galley(&ctx, &palette_hint, medium(8.5), palette.text_faint, 1.15);
            let hint_x = rect.right() - (rect.width() * 0.075).clamp(56.0, 108.0) - hint.size().x;
            painter.galley(
                pos2(hint_x, footer_y - hint.size().y / 2.0),
                hint,
                Color32::PLACEHOLDER,
            );
        }

        // Product specimen card: a real mini editor rendered with the active
        // theme and syntax engine, not a screenshot or mockup image.
        if show_card {
            paint_specimen_card(ui, &ctx, card_rect, palette);
        }

        if open_folder {
            self.open_folder_dialog(&ctx);
        } else if open_file {
            self.open_file_dialog(&ctx);
        } else if new_file {
            self.new_untitled();
        } else if let Some(path) = open_recent {
            if path.is_dir() {
                self.start_open_folder(path);
            } else {
                self.push_toast(
                    ToastKind::Error,
                    format!("`{}` is no longer a folder.", path.display()),
                );
            }
        }
    }

    pub(in crate::app) fn show_empty_main(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(rect);

        // Quiet brand watermark on wide cards.
        if rect.width() > 700.0 {
            let center = pos2(rect.right() - 150.0, rect.top() + 140.0);
            paint_icon(
                &painter,
                Rect::from_center_size(center, Vec2::splat(260.0)),
                Icon::Snowflake,
                IconStyle::new(with_alpha(palette.accent, 0.07)).stroke(0.09),
            );
        }

        let x = rect.left() + 48.0;
        let mut y = rect.top() + 56.0;
        let eyebrow = widgets::tracked_galley(&ctx, "WORKSPACE", medium(9.0), palette.accent, 1.45);
        painter.galley(pos2(x, y), eyebrow, Color32::PLACEHOLDER);
        y += 24.0;
        painter.text(
            pos2(x, y),
            Align2::LEFT_TOP,
            "Nothing open yet.",
            display(34.0),
            palette.text,
        );
        y += 50.0;
        painter.text(
            pos2(x, y),
            Align2::LEFT_TOP,
            "Pick a file from the sidebar, or start something new.",
            sans(12.5),
            palette.text_muted,
        );
        y += 32.0;

        let new_rect = Rect::from_min_size(pos2(x, y), vec2(126.0, 36.0));
        let open_rect = Rect::from_min_size(pos2(x + 136.0, y), vec2(152.0, 36.0));
        let mut new_file = false;
        let mut quick_open = false;
        if widgets::button(
            ui,
            "empty-new-file",
            new_rect,
            "New File",
            Some(Icon::Plus),
            ButtonKind::Primary,
            palette,
        )
        .clicked()
        {
            new_file = true;
        }
        if widgets::button(
            ui,
            "empty-quick-open",
            open_rect,
            "Go to File…",
            Some(Icon::Search),
            ButtonKind::Secondary,
            palette,
        )
        .clicked()
        {
            quick_open = true;
        }
        y += 36.0 + 36.0;

        let files: Vec<PathBuf> = self
            .workspace
            .as_ref()
            .map(|state| {
                state
                    .index
                    .files
                    .iter()
                    .filter(|path| {
                        !path
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .is_some_and(|extension| {
                                matches!(
                                    extension.to_ascii_lowercase().as_str(),
                                    "png"
                                        | "jpg"
                                        | "jpeg"
                                        | "gif"
                                        | "webp"
                                        | "ico"
                                        | "pdf"
                                        | "zip"
                                        | "exe"
                                        | "dll"
                                        | "lock"
                                )
                            })
                    })
                    .take(7)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let mut open_clicked: Option<PathBuf> = None;
        if !files.is_empty() {
            let label = widgets::tracked_galley(
                &ctx,
                "START WITH A FILE",
                medium(9.0),
                palette.text_faint,
                1.35,
            );
            painter.galley(pos2(x, y), label, Color32::PLACEHOLDER);
            y += 22.0;
            let row_width = (rect.right() - x - 42.0).clamp(280.0, 500.0);
            for (index, path) in files.iter().enumerate() {
                if y + 34.0 > rect.bottom() - 24.0 {
                    break;
                }
                let row = Rect::from_min_size(pos2(x - 10.0, y), vec2(row_width, 34.0));
                let response =
                    ui.interact(row, Id::new(("snow-empty-file", index)), Sense::click());
                let response = response.on_hover_cursor(CursorIcon::PointingHand);
                if response.hovered() {
                    painter.rect_filled(row, CornerRadius::same(8), palette.hover);
                }
                widgets::paint_file_badge(
                    &painter,
                    Rect::from_center_size(pos2(x + 9.0, row.center().y), Vec2::splat(18.0)),
                    Language::from_path(path),
                    palette,
                );
                let relative = self
                    .workspace
                    .as_ref()
                    .map(|state| state.index.relative(path))
                    .unwrap_or_else(|| path.display().to_string());
                let galley = widgets::truncated_galley(
                    &ctx,
                    &relative,
                    sans(12.0),
                    if response.hovered() {
                        palette.text
                    } else {
                        palette.text_muted
                    },
                    row_width - 64.0,
                );
                painter.galley(
                    pos2(x + 28.0, row.center().y - galley.size().y / 2.0),
                    galley,
                    Color32::PLACEHOLDER,
                );
                if response.hovered() {
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(row.right() - 18.0, row.center().y),
                            Vec2::splat(14.0),
                        ),
                        Icon::ArrowRight,
                        IconStyle::new(palette.accent).stroke(1.4),
                    );
                }
                if response.clicked() {
                    open_clicked = Some(path.clone());
                }
                y += 36.0;
            }
        } else {
            painter.text(
                pos2(x, y),
                Align2::LEFT_TOP,
                "This folder has no text files to show yet.",
                sans(12.0),
                palette.text_faint,
            );
        }

        if new_file {
            widgets::clear_text_focus(&ctx);
            self.new_untitled();
        } else if quick_open {
            self.open_palette(crate::app::palette::PaletteMode::Files);
        } else if let Some(path) = open_clicked {
            widgets::clear_text_focus(&ctx);
            self.open_file(&path);
        }
    }
}
