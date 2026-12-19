//! Application settings: persistence to `settings.json`, theme switching,
//! editor font/tab/indent options, auto-save and language-server toggles,
//! sidebar visibility and opening the settings panel.

use std::time::Instant;

use eframe::egui::Context;

use crate::config::{MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::ui::theme::{ThemeKind, apply_theme};

use super::state::{Activity, SnowApp, StatusKind, ToastKind, apply_editor_settings};

impl SnowApp {
    /// Persist preferences to disk, surfacing failures as a toast. Shared by
    /// settings changes and session/folder updates.
    pub(super) fn persist_settings(&mut self) {
        if let Err(error) = self.settings.save() {
            self.push_toast(
                ToastKind::Error,
                format!("Could not save preferences: {error}"),
            );
        }
    }

    pub(super) fn toggle_theme(&mut self, ctx: &Context) {
        let next = match self.settings.theme {
            ThemeKind::GlacierNight => ThemeKind::PaperSnow,
            ThemeKind::PaperSnow => ThemeKind::GlacierNight,
        };
        self.set_theme(next, ctx);
    }

    pub(super) fn set_theme(&mut self, theme: ThemeKind, ctx: &Context) {
        if self.settings.theme != theme {
            self.settings.theme = theme;
            apply_theme(ctx, theme.palette());
            self.applied_theme = theme;
            self.persist_settings();
        }
    }

    pub(super) fn adjust_font_size(&mut self, delta: f32) {
        let next = (self.settings.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (next - self.settings.font_size).abs() > f32::EPSILON {
            self.settings.font_size = next;
            self.persist_settings();
        }
    }

    pub(super) fn reset_font_size(&mut self) {
        if (self.settings.font_size - crate::config::DEFAULT_FONT_SIZE).abs() > f32::EPSILON {
            self.settings.font_size = crate::config::DEFAULT_FONT_SIZE;
            self.persist_settings();
        }
    }

    pub(super) fn set_tab_width(&mut self, width: usize) {
        let width = width.clamp(1, 8);
        if self.settings.tab_width != width {
            self.settings.tab_width = width;
            self.apply_indent_settings_to_tabs();
            self.persist_settings();
        }
    }

    pub(super) fn set_insert_spaces(&mut self, insert_spaces: bool) {
        if self.settings.insert_spaces != insert_spaces {
            self.settings.insert_spaces = insert_spaces;
            self.apply_indent_settings_to_tabs();
            self.persist_settings();
        }
    }

    pub(super) fn set_auto_save(&mut self, enabled: bool) {
        if self.settings.auto_save != enabled {
            self.settings.auto_save = enabled;
            self.auto_save_last = Instant::now();
            self.persist_settings();
            self.push_status(
                if enabled {
                    "Auto-save enabled"
                } else {
                    "Auto-save disabled"
                },
                StatusKind::Info,
            );
        }
    }

    /// Toggle language-server features. Enabling starts servers for the open
    /// workspace; disabling stops them (the sync is owned by `app::lsp`).
    pub(super) fn set_lsp_enabled(&mut self, enabled: bool) {
        if self.settings.lsp_enabled != enabled {
            self.settings.lsp_enabled = enabled;
            self.persist_settings();
            self.lsp_settings_changed();
            self.push_status(
                if enabled {
                    "Language servers enabled"
                } else {
                    "Language servers disabled"
                },
                StatusKind::Info,
            );
        }
    }

    /// Toggle format-on-save. The flag is read when a save runs, so no server
    /// restart is required; only the persisted preference changes.
    pub(super) fn set_lsp_format_on_save(&mut self, enabled: bool) {
        if self.settings.lsp_format_on_save != enabled {
            self.settings.lsp_format_on_save = enabled;
            self.persist_settings();
            self.push_status(
                if enabled {
                    "Format on save enabled"
                } else {
                    "Format on save disabled"
                },
                StatusKind::Info,
            );
        }
    }

    fn apply_indent_settings_to_tabs(&mut self) {
        for tab in &mut self.tabs {
            apply_editor_settings(&mut tab.doc, tab.language, &self.settings);
            tab.max_cols_version = u64::MAX;
        }
    }

    pub(super) fn toggle_sidebar(&mut self) {
        self.sidebar_visible = !self.sidebar_visible;
        if !self.sidebar_visible {
            self.context_menu = None;
        }
    }

    pub(super) fn open_settings(&mut self) {
        self.active_activity = Activity::Settings;
        self.sidebar_visible = true;
        self.context_menu = None;
    }
}
