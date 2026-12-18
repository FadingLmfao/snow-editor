//! Window chrome: floating title bar, welcome and empty states, status pill,
//! toasts and frameless-window resize handles.

use std::path::PathBuf;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Painter, Pos2, Rect, ResizeDirection,
    Sense, Stroke, StrokeKind, Ui, Vec2, ViewportCommand, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::widgets::{self, ButtonKind};
use super::{
    CONTENT_MARGIN, PANEL_GAP, SIDEBAR_WIDTH, SnowApp, StatusKind, TITLEBAR_HEIGHT, ToastKind,
    displayable_path, encode_shortcut,
};
use crate::syntax::{Highlighter, Language, LineState, TokenKind};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, ThemeKind, display, medium, mono, sans, syntax_color, with_alpha};

impl SnowApp {
    // ---------------------------------------------------------------------
    // Root layout: floating cards on a deep canvas
    // ---------------------------------------------------------------------

    pub(super) fn show_root(&mut self, ui: &mut Ui) {
        let screen = ui.max_rect();
        let palette = self.palette();
        ui.painter().rect_filled(screen, 0, palette.canvas);
        paint_ambient_backdrop(ui, screen, palette);

        let title_rect = Rect::from_min_size(screen.min, vec2(screen.width(), TITLEBAR_HEIGHT));
        self.show_titlebar(ui, title_rect);

        let show_welcome = self.tabs.is_empty() && self.workspace.is_none();
        if show_welcome {
            let body = Rect::from_min_max(pos2(screen.left(), title_rect.bottom()), screen.max);
            self.show_welcome(ui, body);
            self.show_status_pill(ui, screen);
            return;
        }

        let content = Rect::from_min_max(
            pos2(screen.left() + CONTENT_MARGIN, title_rect.bottom()),
            pos2(
                screen.right() - CONTENT_MARGIN,
                screen.bottom() - CONTENT_MARGIN,
            ),
        );
        let mut main_left = content.left();
        if self.sidebar_visible {
            let sidebar_width = SIDEBAR_WIDTH.min(content.width() - 340.0).max(236.0);
            let sidebar_rect =
                Rect::from_min_size(content.min, vec2(sidebar_width, content.height()));
            self.show_sidebar(ui, sidebar_rect);
            main_left = sidebar_rect.right() + PANEL_GAP;
        }
        let main_rect = Rect::from_min_max(pos2(main_left, content.top()), content.max);
        self.show_editor_card(ui, main_rect);
        self.show_status_pill(ui, screen);
    }

    // ---------------------------------------------------------------------
    // Title bar
    // ---------------------------------------------------------------------

    fn show_titlebar(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(rect);

        // Drag-to-move and double-click-to-maximize. Controls added below sit on
        // top and take pointer priority.
        let drag = ui.interact(rect, Id::new("snow-titlebar-drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            self.toggle_maximize(&ctx);
        }

        // Brand mark + wordmark.
        let mark_rect =
            Rect::from_center_size(pos2(rect.left() + 26.0, rect.center().y), Vec2::splat(19.0));
        paint_icon(
            &painter,
            mark_rect,
            Icon::Snowflake,
            IconStyle::new(palette.accent).stroke(1.5),
        );
        let wordmark = widgets::tracked_galley(&ctx, "Snow", medium(14.0), palette.text, 0.15);
        painter.galley(
            pos2(
                rect.left() + 42.0,
                rect.center().y - wordmark.size().y / 2.0,
            ),
            wordmark.clone(),
            Color32::PLACEHOLDER,
        );
        let tag = widgets::tracked_galley(&ctx, "EDITOR", medium(8.5), palette.text_faint, 1.35);
        painter.galley(
            pos2(
                rect.left() + 42.0 + wordmark.size().x + 9.0,
                rect.center().y - tag.size().y / 2.0,
            ),
            tag,
            Color32::PLACEHOLDER,
        );

        // Right cluster: theme toggle + compact window controls.
        let control = 32.0;
        let close_rect = Rect::from_min_size(
            pos2(
                rect.right() - 14.0 - control,
                rect.center().y - control / 2.0,
            ),
            Vec2::splat(control),
        );
        let max_rect = close_rect.translate(vec2(-control - 4.0, 0.0));
        let min_rect = max_rect.translate(vec2(-control - 4.0, 0.0));
        let theme_rect = Rect::from_center_size(
            pos2(min_rect.left() - 22.0, rect.center().y),
            Vec2::splat(30.0),
        );

        // Theme toggle.
        let dark_theme = self.settings.theme == ThemeKind::GlacierNight;
        let theme_icon = if dark_theme { Icon::Sun } else { Icon::Moon };
        let theme_button = ui.interact(theme_rect, Id::new("snow-titlebar-theme"), Sense::click());
        let theme_button = theme_button
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("Switch theme ({})", encode_shortcut("Ctrl+Alt+T")));
        if theme_button.hovered() {
            painter.rect_filled(theme_rect, CornerRadius::same(8), palette.hover);
        }
        let theme_color = if theme_button.hovered() {
            palette.text
        } else {
            palette.text_muted
        };
        let theme_style = IconStyle::new(theme_color).stroke(1.5);
        paint_icon(
            &painter,
            Rect::from_center_size(theme_rect.center(), Vec2::splat(16.0)),
            theme_icon,
            theme_style,
        );
        if theme_button.clicked() {
            self.toggle_theme(&ctx);
        }

        // Window controls.
        let min_button =
            self.window_control(ui, "snow-win-min", min_rect, Icon::Minimize, false, palette);
        if min_button.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let max_icon = if self.window_maximized {
            Icon::Restore
        } else {
            Icon::Maximize
        };
        let max_button =
            self.window_control(ui, "snow-win-max", max_rect, max_icon, false, palette);
        if max_button.clicked() {
            self.toggle_maximize(&ctx);
        }
        let close_button =
            self.window_control(ui, "snow-win-close", close_rect, Icon::Close, true, palette);
        if close_button.clicked() {
            self.request_close_app(&ctx);
        }
    }

    fn toggle_maximize(&mut self, ctx: &egui::Context) {
        let next = !ctx
            .input(|input| input.viewport().maximized)
            .unwrap_or(self.window_maximized);
        self.window_maximized = next;
        ctx.send_viewport_cmd(ViewportCommand::Maximized(next));
    }

    fn window_control(
        &self,
        ui: &mut Ui,
        id: &str,
        rect: Rect,
        icon: Icon,
        is_close: bool,
        palette: &Palette,
    ) -> egui::Response {
        let response = ui.interact(rect, Id::new(id), Sense::click());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let painter = ui.painter().with_clip_rect(rect.expand(1.0));
        if response.hovered() {
            let fill = if is_close {
                with_alpha(palette.rose, 0.92)
            } else {
                palette.hover
            };
            painter.rect_filled(rect, CornerRadius::same(8), fill);
        }
        let color = if is_close && response.hovered() {
            palette.overlay
        } else if response.hovered() {
            palette.text
        } else {
            palette.text_muted
        };
        paint_icon(
            &painter,
            Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
            icon,
            IconStyle::new(color).stroke(1.15),
        );
        response
    }

    // ---------------------------------------------------------------------
    // Floating status pill (replaces the full-width status bar)
    // ---------------------------------------------------------------------

    fn show_status_pill(&self, ui: &Ui, screen: Rect) {
        let Some(status) = &self.status else {
            return;
        };
        let palette = self.palette();
        let ctx = ui.ctx();
        let color = match status.kind {
            StatusKind::Info => palette.accent,
            StatusKind::Success => palette.green,
            StatusKind::Error => palette.rose,
        };
        let text_width = (screen.width() - 96.0).clamp(80.0, 520.0);
        let galley = ctx.fonts_mut(|fonts| {
            let mut job = LayoutJob::default();
            job.wrap = TextWrapping {
                max_width: text_width,
                ..Default::default()
            };
            job.append(
                &status.text,
                0.0,
                TextFormat::simple(sans(11.5), palette.text),
            );
            fonts.layout_job(job)
        });
        let width = (galley.size().x + 42.0).min(screen.width() - 24.0);
        let height = 30.0_f32.max(galley.size().y + 14.0);
        let rect = Rect::from_center_size(
            pos2(screen.center().x, screen.bottom() - CONTENT_MARGIN - 16.0),
            vec2(width, height),
        );
        let painter = ui.painter().with_clip_rect(screen);
        painter.rect_filled(
            rect.translate(vec2(0.0, 6.0)).expand(4.0),
            CornerRadius::same(12),
            with_alpha(palette.shadow, 0.22),
        );
        painter.rect_filled(rect, CornerRadius::same(10), palette.overlay);
        painter.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, palette.border_strong),
            StrokeKind::Inside,
        );
        painter.circle_filled(pos2(rect.left() + 16.0, rect.center().y), 3.0, color);
        painter.galley(
            pos2(rect.left() + 27.0, rect.center().y - galley.size().y / 2.0),
            galley,
            Color32::PLACEHOLDER,
        );
    }
    // ---------------------------------------------------------------------
    // Welcome screen
    // ---------------------------------------------------------------------

    pub(super) fn show_welcome(&mut self, ui: &mut Ui, rect: Rect) {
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

    // ---------------------------------------------------------------------
    // Empty editor card (workspace open, no tabs)
    // ---------------------------------------------------------------------

    pub(super) fn show_empty_main(&mut self, ui: &mut Ui, rect: Rect) {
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
            self.open_palette(super::palette::PaletteMode::Files);
        } else if let Some(path) = open_clicked {
            widgets::clear_text_focus(&ctx);
            self.open_file(&path);
        }
    }

    // ---------------------------------------------------------------------
    // Toasts
    // ---------------------------------------------------------------------

    pub(super) fn show_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.palette();
        let screen = ctx.content_rect();
        let width = 350.0_f32.min(screen.width() - 24.0);
        let mut y = TITLEBAR_HEIGHT + 12.0;
        let mut dismiss: Option<usize> = None;
        for (index, toast) in self.toasts.iter().enumerate() {
            let (color, icon) = match toast.kind {
                ToastKind::Info => (palette.accent, Icon::Info),
                ToastKind::Success => (palette.green, Icon::Check),
                ToastKind::Warning => (palette.amber, Icon::Alert),
                ToastKind::Error => (palette.rose, Icon::Alert),
            };
            let text_width = width - 62.0;
            let galley = ctx.fonts_mut(|fonts| {
                let mut job = LayoutJob::default();
                job.wrap = TextWrapping {
                    max_width: text_width,
                    ..Default::default()
                };
                job.append(
                    &toast.message,
                    0.0,
                    TextFormat::simple(sans(12.0), palette.text),
                );
                fonts.layout_job(job)
            });
            let height = (galley.size().y + 26.0).max(46.0);
            let pos = pos2(screen.right() - width - 14.0, y);
            let toast_rect = Rect::from_min_size(pos, vec2(width, height));
            egui::Area::new(Id::new(("snow-toast", index)))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    widgets::paint_shadow(ui, toast_rect, 10, palette);
                    widgets::paint_surface(
                        ui,
                        toast_rect,
                        10,
                        palette.overlay,
                        with_alpha(color, 0.5),
                    );
                    let painter = ui.painter().with_clip_rect(toast_rect);
                    painter.rect_filled(
                        Rect::from_min_max(
                            toast_rect.min,
                            pos2(toast_rect.left() + 3.0, toast_rect.bottom()),
                        ),
                        CornerRadius::same(2),
                        color,
                    );
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(toast_rect.left() + 24.0, toast_rect.top() + 23.0),
                            Vec2::splat(16.0),
                        ),
                        icon,
                        IconStyle::new(color).stroke(1.5),
                    );
                    painter.galley(
                        pos2(toast_rect.left() + 42.0, toast_rect.top() + 13.0),
                        galley.clone(),
                        Color32::PLACEHOLDER,
                    );
                    let response = ui.interact(
                        toast_rect,
                        Id::new(("snow-toast-hit", index)),
                        Sense::click(),
                    );
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        dismiss = Some(index);
                    }
                    let _ = response.on_hover_text("Dismiss");
                });
            y += height + 8.0;
        }
        if let Some(index) = dismiss
            && index < self.toasts.len()
        {
            self.toasts.remove(index);
        }
    }

    // ---------------------------------------------------------------------
    // Frameless resize handles
    // ---------------------------------------------------------------------

    pub(super) fn handle_resize_edges(&mut self, ctx: &egui::Context) {
        if self.palette_overlay.is_some() || self.dialog.is_some() || self.closing_now {
            return;
        }
        if ctx.input(|input| input.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let screen = ctx.content_rect();
        let edge = 5.0;
        let corner = 11.0;
        let handles: [(ResizeDirection, Rect, CursorIcon, &str); 8] = [
            (
                ResizeDirection::NorthWest,
                Rect::from_min_size(screen.min, Vec2::splat(corner)),
                CursorIcon::ResizeNwSe,
                "nw",
            ),
            (
                ResizeDirection::NorthEast,
                Rect::from_min_size(
                    pos2(screen.right() - corner, screen.top()),
                    Vec2::splat(corner),
                ),
                CursorIcon::ResizeNeSw,
                "ne",
            ),
            (
                ResizeDirection::SouthWest,
                Rect::from_min_size(
                    pos2(screen.left(), screen.bottom() - corner),
                    Vec2::splat(corner),
                ),
                CursorIcon::ResizeNeSw,
                "sw",
            ),
            (
                ResizeDirection::SouthEast,
                Rect::from_min_size(
                    pos2(screen.right() - corner, screen.bottom() - corner),
                    Vec2::splat(corner),
                ),
                CursorIcon::ResizeNwSe,
                "se",
            ),
            (
                ResizeDirection::North,
                Rect::from_min_max(
                    pos2(screen.left() + corner, screen.top()),
                    pos2(screen.right() - corner, screen.top() + edge),
                ),
                CursorIcon::ResizeVertical,
                "n",
            ),
            (
                ResizeDirection::South,
                Rect::from_min_max(
                    pos2(screen.left() + corner, screen.bottom() - edge),
                    pos2(screen.right() - corner, screen.bottom()),
                ),
                CursorIcon::ResizeVertical,
                "s",
            ),
            (
                ResizeDirection::West,
                Rect::from_min_max(
                    pos2(screen.left(), screen.top() + corner),
                    pos2(screen.left() + edge, screen.bottom() - corner),
                ),
                CursorIcon::ResizeHorizontal,
                "w",
            ),
            (
                ResizeDirection::East,
                Rect::from_min_max(
                    pos2(screen.right() - edge, screen.top() + corner),
                    pos2(screen.right(), screen.bottom() - corner),
                ),
                CursorIcon::ResizeHorizontal,
                "e",
            ),
        ];
        egui::Area::new(Id::new("snow-resize-edges"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                for (direction, rect, cursor, name) in handles {
                    let response = ui.interact(
                        rect,
                        Id::new(("snow-resize-handle", name)),
                        Sense::click_and_drag(),
                    );
                    if response.hovered() {
                        ctx.set_cursor_icon(cursor);
                    }
                    if response.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                    }
                }
            });
    }
}

/// Soft radial ambient light behind the floating cards: one ember bloom from
/// the top-right and a fainter warm lift from the bottom-left. Built as a
/// triangle fan so it stays smooth and costs almost nothing.
fn paint_ambient_backdrop(ui: &Ui, screen: Rect, palette: &Palette) {
    let painter = ui.painter().with_clip_rect(screen);
    let radius = (screen.width().max(screen.height()) * 0.72).max(420.0);
    paint_radial_glow(
        &painter,
        pos2(
            screen.right() - screen.width() * 0.12,
            screen.top() - screen.height() * 0.04,
        ),
        radius,
        with_alpha(palette.accent, if palette.is_dark { 0.095 } else { 0.07 }),
    );
    paint_radial_glow(
        &painter,
        pos2(
            screen.left() + screen.width() * 0.06,
            screen.bottom() + screen.height() * 0.08,
        ),
        radius * 0.85,
        with_alpha(palette.amber, if palette.is_dark { 0.03 } else { 0.035 }),
    );
}

fn paint_radial_glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(center, color);
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    let segments = 48;
    for index in 0..=segments {
        let angle = index as f32 / segments as f32 * std::f32::consts::TAU;
        let point = center + vec2(angle.cos(), angle.sin()) * radius;
        mesh.colored_vertex(point, edge);
    }
    for index in 0..segments {
        mesh.add_triangle(0, index + 1, index + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
}

// -------------------------------------------------------------------------
// Product specimen card
// -------------------------------------------------------------------------

fn paint_specimen_card(ui: &mut Ui, ctx: &egui::Context, card: Rect, palette: &Palette) {
    // A second sheet peeking out behind the preview gives the card physical
    // depth without decoration or glow.
    let back = card.translate(vec2(14.0, 14.0));
    widgets::paint_surface(
        ui,
        back,
        14,
        with_alpha(palette.panel, if palette.is_dark { 0.6 } else { 0.75 }),
        with_alpha(palette.border, 0.9),
    );
    widgets::paint_shadow(ui, card, 14, palette);
    widgets::paint_surface(ui, card, 14, palette.editor, palette.border_strong);
    let painter = ui.painter().with_clip_rect(card);
    let header_height = 42.0;

    // Header mirrors the real editor header, so the preview feels like a
    // smaller sibling of the app rather than a generic code screenshot.
    let header_rect = Rect::from_min_size(card.min, vec2(card.width(), header_height));
    painter.rect_filled(header_rect, CornerRadius::same(14), palette.editor);
    painter.line_segment(
        [
            pos2(card.left() + 1.0, header_rect.bottom()),
            pos2(card.right() - 1.0, header_rect.bottom()),
        ],
        Stroke::new(1.0, palette.border),
    );
    widgets::paint_file_badge(
        &painter,
        Rect::from_center_size(
            pos2(card.left() + 28.0, header_rect.center().y),
            Vec2::splat(18.0),
        ),
        Language::Rust,
        palette,
    );
    let title_galley = painter.layout_no_wrap("main.rs".to_owned(), medium(11.5), palette.text);
    let title_x = card.left() + 44.0;
    painter.galley(
        pos2(
            title_x,
            header_rect.center().y - title_galley.size().y / 2.0,
        ),
        title_galley.clone(),
        Color32::PLACEHOLDER,
    );
    let path_galley =
        painter.layout_no_wrap("atlas  /  src".to_owned(), sans(10.0), palette.text_faint);
    painter.galley(
        pos2(
            title_x + title_galley.size().x + 10.0,
            header_rect.center().y - path_galley.size().y / 2.0,
        ),
        path_galley,
        Color32::PLACEHOLDER,
    );
    let theme_tag = palette.name.to_uppercase();
    let tag = widgets::tracked_galley(ctx, &theme_tag, medium(8.5), palette.text_faint, 1.2);
    painter.galley(
        pos2(
            card.right() - 18.0 - tag.size().x,
            header_rect.center().y - tag.size().y / 2.0,
        ),
        tag,
        Color32::PLACEHOLDER,
    );

    // A genuine snippet highlighted by the same engine as the editor.
    let snippet = [
        "use std::time::Instant;",
        "",
        "fn main() -> Result<(), Box<dyn Error>> {",
        "    let editor = Snow::open(\"~/atlas\")?;",
        "    let started = Instant::now();",
        "    editor.run()?;",
        "    println!(\"ready in {:?}\", started.elapsed());",
        "    Ok(())",
        "}",
    ];
    let highlighter = Highlighter::new(Language::Rust);
    let mut state = LineState::default();
    let font = mono(11.0);
    let num_font = mono(9.5);
    let line_height = 20.0;
    let text_x = card.left() + 48.0;
    let mut y = header_rect.bottom() + 13.0;
    let active_preview_line = 4usize;
    let code_width = card.right() - text_x - 20.0;
    let mut active_caret_x: Option<f32> = None;

    for (index, line) in snippet.iter().enumerate() {
        let (spans, next_state) = highlighter.highlight_line(line, state);
        state = next_state;
        let row_rect = Rect::from_min_size(
            pos2(card.left() + 6.0, y - 2.0),
            vec2(card.width() - 12.0, line_height),
        );
        if index == active_preview_line {
            painter.rect_filled(row_rect, CornerRadius::same(5), palette.panel);
            let bar = Rect::from_min_size(
                pos2(row_rect.left(), row_rect.top() + 3.0),
                vec2(2.0, line_height - 6.0),
            );
            painter.rect_filled(bar, CornerRadius::same(1), palette.accent);
        }
        let number = format!("{:>2}", index + 1);
        let number_color = if index == active_preview_line {
            palette.text_muted
        } else {
            palette.text_faint
        };
        let number_galley = painter.layout_no_wrap(number, num_font.clone(), number_color);
        painter.galley(
            pos2(card.left() + 30.0 - number_galley.size().x, y + 2.0),
            number_galley,
            Color32::PLACEHOLDER,
        );

        let mut job = LayoutJob::default();
        job.wrap = TextWrapping {
            max_width: code_width,
            ..Default::default()
        };
        job.break_on_newline = false;
        for span in &spans {
            let start = span.start.min(line.len());
            let end = span.end.min(line.len());
            if start >= end || !line.is_char_boundary(start) || !line.is_char_boundary(end) {
                continue;
            }
            let color = syntax_color(palette, span.kind);
            let mut format = TextFormat::simple(font.clone(), color);
            format.line_height = Some(line_height);
            if span.kind == TokenKind::Comment {
                format.italics = true;
            }
            job.append(&line[start..end], 0.0, format);
        }
        if !line.is_empty() {
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            if index == active_preview_line {
                active_caret_x = Some(text_x + galley.size().x + 3.0);
            }
            painter.galley(pos2(text_x, y), galley, Color32::PLACEHOLDER);
        }
        y += line_height;
    }

    // Blinking caret on the preview's active line.
    let phase = (ctx.input(|input| input.time) as f32) % 1.2;
    if phase < 0.72 {
        let caret_x = active_caret_x.unwrap_or(text_x + 240.0);
        let row_y = header_rect.bottom() + 13.0 + active_preview_line as f32 * line_height;
        painter.rect_filled(
            Rect::from_min_size(pos2(caret_x, row_y + 3.0), vec2(1.6, line_height - 6.0)),
            CornerRadius::same(1),
            palette.accent,
        );
    }

    // Floating command pill, slightly overlapping the card's lower-left edge.
    let pill = Rect::from_min_size(
        pos2(card.left() - 26.0, card.bottom() - 30.0),
        vec2(198.0, 34.0),
    );
    widgets::paint_shadow(ui, pill, 10, palette);
    widgets::paint_surface(ui, pill, 10, palette.overlay, palette.border_strong);
    let painter = ui.painter().with_clip_rect(pill.expand(2.0));
    paint_icon(
        &painter,
        Rect::from_center_size(pos2(pill.left() + 17.0, pill.center().y), Vec2::splat(14.0)),
        Icon::Search,
        IconStyle::new(palette.accent).stroke(1.4),
    );
    let key_text = if cfg!(target_os = "macos") {
        "⌘P"
    } else {
        "Ctrl P"
    };
    let key_galley = painter.layout_no_wrap(key_text.to_owned(), mono(9.5), palette.text_muted);
    let key_rect = Rect::from_center_size(
        pos2(pill.left() + 54.0, pill.center().y),
        vec2(key_galley.size().x + 12.0, 18.0),
    );
    painter.rect_filled(key_rect, CornerRadius::same(5), palette.raised);
    painter.rect_stroke(
        key_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, palette.border),
        StrokeKind::Inside,
    );
    painter.galley(
        pos2(
            key_rect.center().x - key_galley.size().x / 2.0,
            key_rect.center().y - key_galley.size().y / 2.0,
        ),
        key_galley,
        Color32::PLACEHOLDER,
    );
    painter.text(
        pos2(key_rect.right() + 9.0, pill.center().y),
        Align2::LEFT_CENTER,
        "Jump to any file",
        sans(11.0),
        palette.text_muted,
    );
}
