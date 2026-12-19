//! Sidebar shell shared by the Files, Search, Git and Settings segments: the
//! project row, quick-jump field and segmented navigation. Only the panel body
//! differs per activity, so the surrounding card is rendered once here.

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    pos2, vec2,
};

use crate::app::palette::PaletteMode;
use crate::app::widgets;
use crate::app::{Activity, PANEL_RADIUS, SnowApp, encode_shortcut};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{medium, mono, sans};

impl SnowApp {
    // ---------------------------------------------------------------------
    // Sidebar shell: one quiet card with project row, jump field and
    // Files / Search / Settings segments. Replaces the activity rail.
    // ---------------------------------------------------------------------

    pub(in crate::app) fn show_sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        widgets::paint_card(ui, rect, PANEL_RADIUS, palette.panel, palette, true);
        let inner = rect.shrink(1.0);
        let header_height = 132.0;
        let header_rect = Rect::from_min_size(inner.min, vec2(inner.width(), header_height));
        self.show_sidebar_header(ui, header_rect);
        let content_rect = Rect::from_min_max(
            pos2(inner.left(), header_rect.bottom()),
            pos2(inner.right(), inner.bottom() - (PANEL_RADIUS as f32 - 1.0)),
        );
        let activity = self.active_activity;
        ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
            ui.set_clip_rect(content_rect);
            match activity {
                Activity::Explorer => self.show_explorer_panel(ui, content_rect),
                Activity::Search => self.show_search_panel(ui, content_rect),
                Activity::Git => self.show_git_panel(ui, content_rect),
                Activity::Settings => self.show_settings_panel(ui, content_rect),
            }
        });
    }

    fn show_sidebar_header(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let left = rect.left() + 14.0;
        let right = rect.right() - 14.0;

        // Project row.
        let project_row_y = rect.top() + 20.0;
        let project_name = self
            .workspace
            .as_ref()
            .map(|state| state.index.root_name.clone());
        let has_workspace = project_name.is_some();
        {
            let painter = ui.painter().with_clip_rect(rect);
            paint_icon(
                &painter,
                Rect::from_center_size(pos2(left + 7.0, project_row_y), Vec2::splat(14.0)),
                Icon::Folder,
                IconStyle::new(if has_workspace {
                    palette.accent
                } else {
                    palette.text_faint
                })
                .stroke(1.4),
            );
            let label = project_name.unwrap_or_else(|| "No folder open".to_owned());
            let galley = widgets::truncated_galley(
                &ctx,
                &label,
                medium(13.5),
                if has_workspace {
                    palette.text
                } else {
                    palette.text_muted
                },
                right - left - 76.0,
            );
            painter.galley(
                pos2(left + 20.0, project_row_y - galley.size().y / 2.0),
                galley,
                Color32::PLACEHOLDER,
            );
        }
        let mut open_folder = false;
        let mut refresh = false;
        let mut icon_right = right;
        if has_workspace {
            let refresh_rect =
                Rect::from_center_size(pos2(icon_right - 12.0, project_row_y), vec2(26.0, 26.0));
            if widgets::icon_button(
                ui,
                "sidebar-refresh",
                refresh_rect,
                Icon::Refresh,
                false,
                Some("Refresh folder"),
                palette,
            )
            .clicked()
            {
                refresh = true;
            }
            icon_right -= 30.0;
        }
        let open_rect =
            Rect::from_center_size(pos2(icon_right - 12.0, project_row_y), vec2(26.0, 26.0));
        if widgets::icon_button(
            ui,
            "sidebar-open-folder",
            open_rect,
            Icon::Folder,
            false,
            Some("Open folder…"),
            palette,
        )
        .clicked()
        {
            open_folder = true;
        }

        // Jump field (opens quick open / command palette).
        let jump_rect =
            Rect::from_min_size(pos2(left, rect.top() + 44.0), vec2(right - left, 34.0));
        let jump_response = ui
            .interact(jump_rect, Id::new("snow-sidebar-jump"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let jump_hover = jump_response.hovered();
        {
            let painter = ui.painter();
            painter.rect_filled(
                jump_rect,
                CornerRadius::same(9),
                if jump_hover {
                    palette.hover
                } else {
                    palette.input
                },
            );
            painter.rect_stroke(
                jump_rect,
                CornerRadius::same(9),
                Stroke::new(
                    1.0,
                    if jump_hover {
                        palette.border_strong
                    } else {
                        palette.border
                    },
                ),
                StrokeKind::Inside,
            );
            paint_icon(
                painter,
                Rect::from_center_size(
                    pos2(jump_rect.left() + 18.0, jump_rect.center().y),
                    Vec2::splat(14.0),
                ),
                Icon::Search,
                IconStyle::new(if jump_hover {
                    palette.text
                } else {
                    palette.text_faint
                })
                .stroke(1.4),
            );
            let hint = if has_workspace {
                "Jump to file or command…"
            } else {
                "Search commands…"
            };
            let key_label = if has_workspace {
                encode_shortcut("Ctrl+P")
            } else {
                encode_shortcut("Ctrl+Shift+P")
            };
            let key_galley = painter.layout_no_wrap(key_label, mono(9.0), palette.text_faint);
            let hint_color = if jump_hover {
                palette.text_muted
            } else {
                palette.text_faint
            };
            let hint_galley = widgets::truncated_galley(
                ui.ctx(),
                hint,
                sans(12.0),
                hint_color,
                (jump_rect.width() - 56.0 - key_galley.size().x).max(0.0),
            );
            painter.galley(
                pos2(
                    jump_rect.left() + 32.0,
                    jump_rect.center().y - hint_galley.size().y / 2.0,
                ),
                hint_galley,
                Color32::PLACEHOLDER,
            );
            let key_w = key_galley.size().x + 12.0;
            let key_rect = Rect::from_center_size(
                pos2(jump_rect.right() - 8.0 - key_w / 2.0, jump_rect.center().y),
                vec2(key_w, 20.0),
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
        }
        if jump_response.clicked() {
            widgets::clear_text_focus(&ctx);
            if has_workspace {
                self.open_palette(PaletteMode::Files);
            } else {
                self.open_palette(PaletteMode::Commands);
            }
        }

        // Segmented navigation.
        let seg_rect = Rect::from_min_size(pos2(left, rect.top() + 90.0), vec2(right - left, 30.0));
        let segments = [
            (Activity::Explorer, "Files"),
            (Activity::Search, "Search"),
            (Activity::Git, "Git"),
            (Activity::Settings, "Settings"),
        ];
        let seg_w = seg_rect.width() / segments.len() as f32;
        let mut requested = None;
        {
            let painter = ui.painter();
            painter.rect_filled(seg_rect, CornerRadius::same(9), palette.input);
            painter.rect_stroke(
                seg_rect,
                CornerRadius::same(9),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
        }
        for (index, (activity, label)) in segments.iter().enumerate() {
            let seg = Rect::from_min_size(
                pos2(
                    seg_rect.left() + 3.0 + index as f32 * seg_w,
                    seg_rect.top() + 3.0,
                ),
                vec2(seg_w - 6.0, 24.0),
            );
            let response = ui
                .interact(seg, Id::new(("snow-sidebar-tab", index)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let selected = self.active_activity == *activity;
            let hovered = response.hovered();
            let painter = ui.painter();
            if selected {
                painter.rect_filled(seg, CornerRadius::same(7), palette.raised);
                let underline = Rect::from_min_size(
                    pos2(seg.center().x - 8.0, seg.bottom() - 3.0),
                    vec2(16.0, 2.0),
                );
                painter.rect_filled(underline, CornerRadius::same(1), palette.accent);
            } else if hovered {
                painter.rect_filled(seg, CornerRadius::same(7), palette.hover);
            }
            let galley = painter.layout_no_wrap(
                (*label).to_owned(),
                if selected { medium(12.0) } else { sans(12.0) },
                if selected || hovered {
                    palette.text
                } else {
                    palette.text_muted
                },
            );
            painter.galley(
                pos2(
                    seg.center().x - galley.size().x / 2.0,
                    seg.center().y - galley.size().y / 2.0,
                ),
                galley,
                Color32::PLACEHOLDER,
            );
            if response.clicked() {
                requested = Some(*activity);
            }
        }
        if let Some(activity) = requested {
            widgets::clear_text_focus(&ctx);
            self.active_activity = activity;
            self.sidebar_visible = true;
            self.context_menu = None;
            if activity == Activity::Search {
                self.search.needs_focus = true;
                self.suppress_editor_input = true;
            }
            if activity == Activity::Git {
                self.request_git_refresh();
            }
        }
        if open_folder {
            widgets::clear_text_focus(&ctx);
            self.open_folder_dialog(&ctx);
        }
        if refresh {
            self.start_refresh();
        }
    }
}
