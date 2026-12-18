//! Window chrome: floating title bar, status pill and frameless-window resize
//! handles.
//!
//! Module layout:
//! - this file: root layout orchestration, title bar, status pill and resize
//!   handles (the always-present shell);
//! - `welcome`: welcome screen and the empty-editor card shown before a file is
//!   opened;
//! - `overlays`: toast notifications;
//! - `backdrop`: ambient background painting and the welcome specimen card.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, ResizeDirection, Sense, Stroke, StrokeKind,
    Ui, Vec2, ViewportCommand, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::widgets;
use super::{
    CONTENT_MARGIN, PANEL_GAP, SIDEBAR_WIDTH, SnowApp, StatusKind, TITLEBAR_HEIGHT, encode_shortcut,
};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, ThemeKind, medium, sans, with_alpha};

use backdrop::paint_ambient_backdrop;

mod backdrop;
mod overlays;
mod welcome;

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
