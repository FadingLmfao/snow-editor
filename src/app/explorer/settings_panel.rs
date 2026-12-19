//! The sidebar's Settings segment: theme picker, editor preferences,
//! language-server controls and workspace shortcut.
//!
//! Applying a change is delegated to `SnowApp` setters so persistence and live
//! theme updates stay in the application core; this module only renders the
//! controls and collects the chosen action into one enum.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Rect, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::app::lsp::LspStatusTone;
use crate::app::palette::Dialog;
use crate::app::widgets::{self, ButtonKind};
use crate::app::{SnowApp, displayable_path};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{ThemeKind, medium, mono, sans, with_alpha};

impl SnowApp {
    // ---------------------------------------------------------------------
    // Settings
    // ---------------------------------------------------------------------

    pub(super) fn show_settings_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();

        enum SettingsAction {
            Theme(ThemeKind),
            FontDelta(f32),
            TabWidth(usize),
            Spaces(bool),
            AutoSave(bool),
            LspEnabled(bool),
            LspFormatOnSave(bool),
            LspRestart,
            Shortcuts,
            OpenFolder,
        }
        let mut action: Option<SettingsAction> = None;
        let content_rect = rect;
        let current_theme = self.settings.theme;
        let font_size = self.settings.font_size;
        let tab_width = self.settings.tab_width;
        let insert_spaces = self.settings.insert_spaces;
        let auto_save = self.settings.auto_save;
        let lsp_enabled = self.settings.lsp_enabled;
        let lsp_format_on_save = self.settings.lsp_format_on_save;
        let lsp_statuses = self.lsp_status_lines();
        let workspace_name = self
            .workspace
            .as_ref()
            .map(|state| displayable_path(&state.index.root).display().to_string());

        ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
            ScrollArea::vertical()
                .id_salt("snow-settings-scroll")
                .auto_shrink([false, false])
                .content_margin(egui::Margin::ZERO)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.set_width(content_rect.width());
                    let row_width = content_rect.width();
                    let pad = 12.0;

                    let spacer = |ui: &mut Ui, height: f32| {
                        let _ = ui.allocate_exact_size(vec2(row_width, height), Sense::hover());
                    };
                    let section_label = |ui: &mut Ui, y_height: f32, text: &str| {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, y_height), Sense::hover());
                        let galley = widgets::tracked_galley(
                            ui.ctx(),
                            text,
                            medium(10.0),
                            palette.text_muted,
                            1.25,
                        );
                        ui.painter().galley(
                            pos2(
                                row_rect.left() + 16.0,
                                row_rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            Color32::PLACEHOLDER,
                        );
                    };
                    let toggle_row = |ui: &mut Ui,
                                      label: &str,
                                      id: &str,
                                      checked: bool,
                                      label_color: Color32,
                                      hover: &str|
                     -> bool {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            sans(12.0),
                            label_color,
                        );
                        let switch_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 18.0, row_rect.center().y),
                            vec2(36.0, 20.0),
                        );
                        let response = ui
                            .interact(switch_rect, Id::new(id), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(hover);
                        let track = if checked {
                            palette.accent
                        } else {
                            palette.active
                        };
                        painter.rect_filled(switch_rect, CornerRadius::same(10), track);
                        let knob_x = if checked {
                            switch_rect.right() - 10.0
                        } else {
                            switch_rect.left() + 10.0
                        };
                        painter.circle_filled(
                            pos2(knob_x, switch_rect.center().y),
                            7.0,
                            if checked {
                                palette.overlay
                            } else {
                                palette.text_muted
                            },
                        );
                        response.clicked()
                    };

                    spacer(ui, 8.0);
                    section_label(ui, 26.0, "APPEARANCE");
                    for theme in ThemeKind::ALL {
                        let (card_rect, response) =
                            ui.allocate_exact_size(vec2(row_width, 86.0), Sense::click());
                        let card = card_rect.shrink2(vec2(pad, 3.0));
                        let selected = theme == current_theme;
                        let hovered = response.hovered();
                        let painter = ui.painter();
                        widgets::paint_surface(
                            ui,
                            card,
                            9,
                            if selected {
                                palette.raised
                            } else {
                                palette.panel
                            },
                            if selected {
                                palette.accent
                            } else if hovered {
                                palette.border_strong
                            } else {
                                palette.border
                            },
                        );
                        let theme_palette = theme.palette();
                        painter.text(
                            pos2(card.left() + 14.0, card.top() + 12.0),
                            Align2::LEFT_TOP,
                            theme.label(),
                            medium(12.5),
                            palette.text,
                        );
                        painter.text(
                            pos2(card.left() + 14.0, card.top() + 31.0),
                            Align2::LEFT_TOP,
                            theme.subtitle(),
                            sans(11.5),
                            palette.text_muted,
                        );
                        for (swatch_index, swatch) in [
                            theme_palette.canvas,
                            theme_palette.panel,
                            theme_palette.accent,
                            theme_palette.amber,
                            theme_palette.text,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let swatch_rect = Rect::from_min_size(
                                pos2(
                                    card.left() + 14.0 + swatch_index as f32 * 20.0,
                                    card.top() + 53.0,
                                ),
                                vec2(15.0, 15.0),
                            );
                            painter.rect_filled(swatch_rect, CornerRadius::same(4), swatch);
                            painter.rect_stroke(
                                swatch_rect,
                                CornerRadius::same(4),
                                Stroke::new(1.0, with_alpha(palette.border_strong, 0.9)),
                                StrokeKind::Inside,
                            );
                        }
                        if selected {
                            paint_icon(
                                painter,
                                Rect::from_center_size(
                                    pos2(card.right() - 20.0, card.top() + 20.0),
                                    Vec2::splat(15.0),
                                ),
                                Icon::Check,
                                IconStyle::new(palette.accent).stroke(1.7),
                            );
                        }
                        if response.clicked() && !selected {
                            action = Some(SettingsAction::Theme(theme));
                        }
                    }
                    spacer(ui, 18.0);
                    section_label(ui, 26.0, "EDITOR");

                    // Font size row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let plus_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 14.0, row_rect.center().y),
                            vec2(26.0, 26.0),
                        );
                        let minus_rect = plus_rect.translate(vec2(-74.0, 0.0));
                        let plus = widgets::icon_button(
                            ui,
                            "settings-font-plus",
                            plus_rect,
                            Icon::Plus,
                            false,
                            Some("Increase font size"),
                            palette,
                        );
                        let minus = widgets::icon_button(
                            ui,
                            "settings-font-minus",
                            minus_rect,
                            Icon::Minus,
                            false,
                            Some("Decrease font size"),
                            palette,
                        );
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Font size",
                            sans(12.0),
                            palette.text,
                        );
                        let value = format!("{font_size:.0} px");
                        let value_galley =
                            painter.layout_no_wrap(value, mono(10.5), palette.text_muted);
                        painter.galley(
                            pos2(
                                minus_rect.right()
                                    + 8.0
                                    + (plus_rect.left()
                                        - minus_rect.right()
                                        - 16.0
                                        - value_galley.size().x)
                                        / 2.0,
                                row_rect.center().y - value_galley.size().y / 2.0,
                            ),
                            value_galley,
                            Color32::PLACEHOLDER,
                        );
                        if plus.clicked() {
                            action = Some(SettingsAction::FontDelta(1.0));
                        } else if minus.clicked() {
                            action = Some(SettingsAction::FontDelta(-1.0));
                        }
                    }
                    // Tab width row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Tab width",
                            sans(12.0),
                            palette.text,
                        );
                        let mut right = row_rect.right() - pad;
                        for width in [8usize, 4, 2] {
                            let chip_rect = Rect::from_min_size(
                                pos2(right - 30.0, row_rect.center().y - 12.0),
                                vec2(30.0, 24.0),
                            );
                            let response = widgets::chip(
                                ui,
                                ("settings-tab-width", width),
                                chip_rect,
                                &width.to_string(),
                                tab_width == width,
                                &format!("Tab width {width}"),
                                palette,
                            );
                            if response.clicked() && tab_width != width {
                                action = Some(SettingsAction::TabWidth(width));
                            }
                            right -= 34.0;
                        }
                    }
                    // Indent toggle row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Indent with spaces",
                            sans(12.0),
                            palette.text,
                        );
                        let switch_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 18.0, row_rect.center().y),
                            vec2(36.0, 20.0),
                        );
                        let response = ui.interact(
                            switch_rect,
                            Id::new("settings-indent-spaces"),
                            Sense::click(),
                        );
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        let track = if insert_spaces {
                            palette.accent
                        } else {
                            palette.active
                        };
                        painter.rect_filled(switch_rect, CornerRadius::same(10), track);
                        let knob_x = if insert_spaces {
                            switch_rect.right() - 10.0
                        } else {
                            switch_rect.left() + 10.0
                        };
                        painter.circle_filled(
                            pos2(knob_x, switch_rect.center().y),
                            7.0,
                            if insert_spaces {
                                palette.overlay
                            } else {
                                palette.text_muted
                            },
                        );
                        if response.clicked() {
                            action = Some(SettingsAction::Spaces(!insert_spaces));
                        }
                    }
                    // Auto-save toggle row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Auto-save",
                            sans(12.0),
                            palette.text,
                        );
                        let switch_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 18.0, row_rect.center().y),
                            vec2(36.0, 20.0),
                        );
                        let response = ui
                            .interact(
                                switch_rect,
                                Id::new("settings-auto-save"),
                                Sense::click(),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(
                                "Automatically save dirty files that already exist on disk after a short pause. Untitled drafts are recovered separately.",
                            );
                        let track = if auto_save {
                            palette.accent
                        } else {
                            palette.active
                        };
                        painter.rect_filled(switch_rect, CornerRadius::same(10), track);
                        let knob_x = if auto_save {
                            switch_rect.right() - 10.0
                        } else {
                            switch_rect.left() + 10.0
                        };
                        painter.circle_filled(
                            pos2(knob_x, switch_rect.center().y),
                            7.0,
                            if auto_save {
                                palette.overlay
                            } else {
                                palette.text_muted
                            },
                        );
                        if response.clicked() {
                            action = Some(SettingsAction::AutoSave(!auto_save));
                        }
                    }
                    spacer(ui, 12.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 38.0), Sense::hover());
                        let button_rect = row_rect.shrink2(vec2(pad, 2.0));
                        if widgets::button(
                            ui,
                            "settings-shortcuts",
                            button_rect,
                            "Keyboard shortcuts",
                            Some(Icon::Keyboard),
                            ButtonKind::Secondary,
                            palette,
                        )
                        .clicked()
                        {
                            action = Some(SettingsAction::Shortcuts);
                        }
                    }
                    spacer(ui, 18.0);
                    section_label(ui, 26.0, "LANGUAGE SERVERS");
                    if toggle_row(
                        ui,
                        "Language servers",
                        "settings-lsp-enabled",
                        lsp_enabled,
                        palette.text,
                        "Automatically start language servers detected on PATH for the files you edit. Add or override servers per language under `lsp_servers` in settings.json.",
                    ) {
                        action = Some(SettingsAction::LspEnabled(!lsp_enabled));
                    }
                    if toggle_row(
                        ui,
                        "Format on save",
                        "settings-lsp-format-on-save",
                        lsp_format_on_save,
                        if lsp_enabled {
                            palette.text
                        } else {
                            palette.text_muted
                        },
                        "Format the document with its language server before saving (when supported).",
                    ) {
                        action = Some(SettingsAction::LspFormatOnSave(!lsp_format_on_save));
                    }
                    spacer(ui, 4.0);
                    if lsp_statuses.is_empty() {
                        let message = if lsp_enabled {
                            "No language servers detected. Install one on PATH or configure `lsp_servers` in settings.json."
                        } else {
                            "Language servers are off."
                        };
                        let galley = ui.painter().layout(
                            message.to_owned(),
                            sans(11.5),
                            palette.text_faint,
                            row_width - 32.0,
                        );
                        let (row_rect, _) = ui.allocate_exact_size(
                            vec2(row_width, galley.size().y + 14.0),
                            Sense::hover(),
                        );
                        ui.painter().galley(
                            pos2(row_rect.left() + 16.0, row_rect.top() + 7.0),
                            galley,
                            Color32::PLACEHOLDER,
                        );
                    } else {
                        for status in &lsp_statuses {
                            let (row_rect, response) = ui.allocate_exact_size(
                                vec2(row_width, 26.0),
                                Sense::hover(),
                            );
                            let tone_color = match status.tone {
                                LspStatusTone::Ready => palette.green,
                                LspStatusTone::Busy => palette.amber,
                                LspStatusTone::Error => palette.rose,
                                LspStatusTone::Muted => palette.text_faint,
                            };
                            let painter = ui.painter();
                            painter.circle_filled(
                                pos2(row_rect.left() + 22.0, row_rect.center().y),
                                3.5,
                                tone_color,
                            );
                            let language = painter.layout_no_wrap(
                                status.language.clone(),
                                medium(11.0),
                                palette.text,
                            );
                            let language_x = row_rect.left() + 34.0;
                            let language_width = language.size().x;
                            painter.galley(
                                pos2(language_x, row_rect.center().y - language.size().y / 2.0),
                                language,
                                Color32::PLACEHOLDER,
                            );
                            let detail_x = language_x + language_width + 8.0;
                            let detail_width = (row_rect.right() - pad - detail_x).max(0.0);
                            if detail_width > 12.0 {
                                let detail = widgets::truncated_galley(
                                    ui.ctx(),
                                    &status.detail,
                                    sans(10.0),
                                    palette.text_faint,
                                    detail_width,
                                );
                                painter.galley(
                                    pos2(detail_x, row_rect.center().y - detail.size().y / 2.0),
                                    detail,
                                    Color32::PLACEHOLDER,
                                );
                            }
                            let full = if status.detail.is_empty() {
                                status.language.clone()
                            } else {
                                format!("{} — {}", status.language, status.detail)
                            };
                            let _ = response.on_hover_text(format!(
                                "{full}\nConfigure overrides under `lsp_servers` in settings.json."
                            ));
                        }
                    }
                    spacer(ui, 6.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 38.0), Sense::hover());
                        let button_rect = row_rect.shrink2(vec2(pad, 2.0));
                        if widgets::button(
                            ui,
                            "settings-lsp-restart",
                            button_rect,
                            "Restart language servers",
                            Some(Icon::Refresh),
                            ButtonKind::Secondary,
                            palette,
                        )
                        .clicked()
                        {
                            action = Some(SettingsAction::LspRestart);
                        }
                    }
                    spacer(ui, 18.0);
                    section_label(ui, 26.0, "WORKSPACE");
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 28.0), Sense::hover());
                        let painter = ui.painter();
                        paint_icon(
                            painter,
                            Rect::from_center_size(
                                pos2(row_rect.left() + 24.0, row_rect.center().y),
                                Vec2::splat(14.0),
                            ),
                            Icon::Folder,
                            IconStyle::new(palette.text_faint).stroke(1.4),
                        );
                        let text = workspace_name
                            .clone()
                            .unwrap_or_else(|| "No folder open".to_owned());
                        let galley = widgets::truncated_galley(
                            ui.ctx(),
                            &text,
                            sans(11.0),
                            palette.text_muted,
                            row_rect.width() - 58.0,
                        );
                        painter.galley(
                            pos2(
                                row_rect.left() + 38.0,
                                row_rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            Color32::PLACEHOLDER,
                        );
                    }
                    spacer(ui, 4.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 38.0), Sense::hover());
                        let button_rect = row_rect.shrink2(vec2(pad, 2.0));
                        if widgets::button(
                            ui,
                            "settings-open-folder",
                            button_rect,
                            "Open Folder…",
                            Some(Icon::Folder),
                            ButtonKind::Secondary,
                            palette,
                        )
                        .clicked()
                        {
                            action = Some(SettingsAction::OpenFolder);
                        }
                    }
                    spacer(ui, 20.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 40.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.top() + 4.0),
                            Align2::LEFT_TOP,
                            "SnowEditor 0.1.0",
                            sans(11.5),
                            palette.text_muted,
                        );
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.top() + 20.0),
                            Align2::LEFT_TOP,
                            "Preferences are saved automatically.",
                            sans(10.0),
                            palette.text_faint,
                        );
                    }
                    spacer(ui, 12.0);
                });
        });

        match action {
            Some(SettingsAction::Theme(theme)) => {
                let ctx = ui.ctx().clone();
                self.set_theme(theme, &ctx);
            }
            Some(SettingsAction::FontDelta(delta)) => self.adjust_font_size(delta),
            Some(SettingsAction::TabWidth(width)) => self.set_tab_width(width),
            Some(SettingsAction::Spaces(spaces)) => self.set_insert_spaces(spaces),
            Some(SettingsAction::AutoSave(enabled)) => self.set_auto_save(enabled),
            Some(SettingsAction::LspEnabled(enabled)) => self.set_lsp_enabled(enabled),
            Some(SettingsAction::LspFormatOnSave(enabled)) => self.set_lsp_format_on_save(enabled),
            Some(SettingsAction::LspRestart) => self.restart_language_servers(),
            Some(SettingsAction::Shortcuts) => {
                self.shortcut_editor = Default::default();
                self.dialog = Some(Dialog::Shortcuts);
                self.suppress_editor_input = true;
            }
            Some(SettingsAction::OpenFolder) => {
                let ctx = ui.ctx().clone();
                self.open_folder_dialog(&ctx);
            }
            None => {}
        }
    }
}
