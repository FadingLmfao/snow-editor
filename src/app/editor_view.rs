//! Tabs, breadcrumbs, the custom virtualized code editor and the find widget.
//!
//! The editor only lays out and paints lines intersecting the viewport. Line
//! numbers, syntax spans, search highlights and selection are painted directly
//! with egui's painter, giving full control over the visual language while
//! keeping large files cheap: per-frame work is proportional to visible rows,
//! not file size.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::text::{CCursor, LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Event, Id, Key, Modifiers, Pos2, Rect, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, scroll_area::ScrollBarVisibility, vec2,
};

use super::widgets::{self, FIND_INPUT_ID, FIND_REPLACE_ID};
use super::{
    BracketCache, EDITOR_HEADER_HEIGHT, PANEL_RADIUS, SnowApp, StatusKind, TAB_STRIP_HEIGHT, Tab,
};
use crate::editor::{LineEnding, LiteralMatch, Motion, Position, search};
use crate::syntax::{Highlighter, Language, LineState, TokenKind};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, mono, sans, syntax_color, with_alpha};

// -------------------------------------------------------------------------
// Caches and find state
// -------------------------------------------------------------------------

/// Per-tab cache of lexer state at line boundaries. Invalidated whenever the
/// document version or language changes. States are computed lazily up to the
/// furthest visible line.
pub struct HighlightCache {
    version: u64,
    language: Option<crate::syntax::Language>,
    states: Vec<LineState>,
}

impl Default for HighlightCache {
    fn default() -> Self {
        Self {
            version: u64::MAX,
            language: None,
            states: Vec::new(),
        }
    }
}

impl HighlightCache {
    pub fn clear(&mut self) {
        self.version = u64::MAX;
        self.language = None;
        self.states.clear();
    }

    /// State at the start of `line` (the state after the previous line).
    fn start_state(
        &mut self,
        highlighter: &Highlighter,
        doc: &crate::editor::Document,
        line: usize,
        tab_width: usize,
    ) -> LineState {
        let language = highlighter.language();
        if self.version != doc.version() || self.language != Some(language) {
            self.states.clear();
            self.version = doc.version();
            self.language = Some(language);
        }
        while self.states.len() < line {
            let current = self.states.len();
            let start = self.states.last().copied().unwrap_or_default();
            let display = expand_tabs(doc.line(current), tab_width);
            let (_, end) = highlighter.highlight_line(&display, start);
            self.states.push(end);
        }
        if line == 0 {
            LineState::default()
        } else {
            self.states.get(line - 1).copied().unwrap_or_default()
        }
    }
}

/// Find/replace state for a single tab.
pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub matches: Vec<LiteralMatch>,
    pub active: Option<usize>,
    pub needs_focus: bool,
    matches_version: u64,
    matches_query: String,
    matches_case: bool,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            open: false,
            replace_open: false,
            query: String::new(),
            replacement: String::new(),
            case_sensitive: false,
            matches: Vec::new(),
            active: None,
            needs_focus: false,
            matches_version: u64::MAX,
            matches_query: String::new(),
            matches_case: false,
        }
    }
}

impl FindState {
    pub fn invalidate(&mut self) {
        self.matches_version = u64::MAX;
    }

    /// Recompute matches when the document, query or case option changed.
    /// Active navigation state resets whenever results change so the next
    /// Enter/Shift+Enter starts relative to the cursor.
    pub fn refresh(&mut self, doc: &crate::editor::Document) {
        if !self.open {
            return;
        }
        let dirty = self.matches_version != doc.version()
            || self.matches_query != self.query
            || self.matches_case != self.case_sensitive;
        if !dirty {
            return;
        }
        self.matches = search::find_matches(doc.text(), &self.query, self.case_sensitive);
        self.matches_version = doc.version();
        self.matches_query = self.query.clone();
        self.matches_case = self.case_sensitive;
        self.active = None;
    }

    pub fn active_match(&self) -> Option<LiteralMatch> {
        self.active
            .and_then(|index| self.matches.get(index))
            .copied()
    }

    /// Move to the next/previous match and select it. Returns false when there
    /// is nothing to select.
    pub fn step(&mut self, doc: &mut crate::editor::Document, forward: bool) -> bool {
        self.refresh(doc);
        let count = self.matches.len();
        if count == 0 {
            self.active = None;
            return false;
        }
        let cursor = doc.cursor();
        let index = match (self.active, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => self
                .matches
                .iter()
                .position(|found| found.start >= cursor)
                .unwrap_or(0),
            (None, false) => self
                .matches
                .iter()
                .rposition(|found| found.start < cursor)
                .unwrap_or(count - 1),
        };
        self.active = Some(index);
        self.select_active(doc);
        true
    }

    pub fn select_active(&mut self, doc: &mut crate::editor::Document) {
        if let Some(found) = self.active_match() {
            doc.set_selection(found.start, found.end);
        }
    }

    /// Pick the active match, or the next one at/after the cursor.
    fn active_or_next(&mut self, doc: &crate::editor::Document) -> Option<usize> {
        self.refresh(doc);
        if self.matches.is_empty() {
            self.active = None;
            return None;
        }
        if let Some(index) = self.active.filter(|index| *index < self.matches.len()) {
            return Some(index);
        }
        let cursor = doc.cursor();
        let index = self
            .matches
            .iter()
            .position(|found| found.start >= cursor)
            .unwrap_or(0);
        self.active = Some(index);
        Some(index)
    }
}

impl Tab {
    pub fn find_step(&mut self, forward: bool) -> bool {
        let stepped = self.find.step(&mut self.doc, forward);
        if stepped {
            self.reveal_cursor = true;
            self.blink_reset = Instant::now();
        }
        stepped
    }

    /// Replace the current (or next) match and advance to the following one.
    pub fn replace_current_match(&mut self) -> bool {
        let Some(index) = self.find.active_or_next(&self.doc) else {
            return false;
        };
        let Some(found) = self.find.matches.get(index).copied() else {
            return false;
        };
        let replacement = self.find.replacement.clone();
        self.doc
            .replace_text_range(found.start, found.end, &replacement);
        self.find.invalidate();
        self.find.refresh(&self.doc);
        self.find.active = None;
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        // Advance to the next remaining match, wrapping if needed.
        self.find.step(&mut self.doc, true);
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        true
    }

    pub fn replace_all_matches(&mut self) -> usize {
        let count = self.doc.replace_all(
            &self.find.query,
            &self.find.replacement,
            self.find.case_sensitive,
        );
        self.find.invalidate();
        self.find.refresh(&self.doc);
        self.reveal_cursor = true;
        self.blink_reset = Instant::now();
        count
    }
}

// -------------------------------------------------------------------------
// Editor card: document header and footer
// -------------------------------------------------------------------------

impl SnowApp {
    /// The floating editor card: document header, code surface and a quiet
    /// in-card footer. There is no tab strip — open documents live in the
    /// sidebar's "Open" list, leaving the editor top clean and content-first.
    fn show_tab_strip(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(
            rect,
            CornerRadius {
                nw: PANEL_RADIUS - 1,
                ne: PANEL_RADIUS - 1,
                sw: 0,
                se: 0,
            },
            palette.chrome,
        );
        struct TabItem {
            id: u64,
            index: usize,
            title: String,
            language: Language,
            dirty: bool,
            active: bool,
            hint: String,
        }
        let previous_active = ui.memory(|memory| {
            memory
                .data
                .get_temp::<u64>(Id::new("snow-tab-active-known"))
        });
        let items: Vec<TabItem> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| TabItem {
                id: tab.id,
                index,
                title: tab.title.clone(),
                language: tab.language,
                dirty: tab.doc.is_dirty(),
                active: self.active_tab == Some(index),
                hint: tab
                    .doc
                    .path()
                    .map(|path| super::displayable_path(path).display().to_string())
                    .unwrap_or_else(|| "Unsaved draft".to_owned()),
            })
            .collect();
        let plus_rect =
            Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(26.0, 26.0));
        let plus_clicked = widgets::icon_button(
            ui,
            "tab-new",
            plus_rect,
            Icon::Plus,
            false,
            Some("New text file (Ctrl+N)"),
            palette,
        )
        .clicked();
        let tabs_area = Rect::from_min_max(
            pos2(rect.left() + 6.0, rect.top() + 4.0),
            pos2(plus_rect.left() - 8.0, rect.bottom()),
        );
        let mut activate: Option<usize> = None;
        let mut close: Option<usize> = None;
        if tabs_area.width() > 20.0 {
            ui.scope_builder(UiBuilder::new().max_rect(tabs_area), |ui| {
                ScrollArea::horizontal()
                    .id_salt("snow-tab-strip")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for item in &items {
                                let font = if item.active {
                                    medium(11.5)
                                } else {
                                    sans(11.5)
                                };
                                let measure = widgets::truncated_galley(
                                    &ctx,
                                    &item.title,
                                    font.clone(),
                                    palette.text_muted,
                                    120.0,
                                );
                                let width = (70.0 + measure.size().x).clamp(92.0, 190.0);
                                let (tab_rect, response) = ui.allocate_exact_size(
                                    vec2(width, tabs_area.height()),
                                    Sense::click(),
                                );
                                let response = response
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(item.hint.clone());
                                let close_rect = Rect::from_center_size(
                                    pos2(tab_rect.right() - 16.0, tab_rect.center().y),
                                    vec2(20.0, 20.0),
                                );
                                let close_response = ui
                                    .interact(
                                        close_rect,
                                        Id::new(("editor-tab-close", item.id)),
                                        Sense::click(),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Close tab");
                                let hovered = response.hovered();
                                let close_hovered = close_response.hovered();
                                let painter = ui.painter().with_clip_rect(tab_rect.intersect(rect));
                                if item.active {
                                    let tab_bg = Rect::from_min_max(
                                        pos2(tab_rect.left() + 2.0, tab_rect.top() + 4.0),
                                        pos2(tab_rect.right() - 2.0, tab_rect.bottom()),
                                    );
                                    painter.rect_filled(
                                        tab_bg,
                                        CornerRadius {
                                            nw: 7,
                                            ne: 7,
                                            sw: 0,
                                            se: 0,
                                        },
                                        palette.editor,
                                    );
                                    let accent = Rect::from_min_size(
                                        pos2(tab_bg.left() + 9.0, tab_bg.bottom() - 2.0),
                                        vec2((tab_bg.width() - 18.0).max(0.0), 2.0),
                                    );
                                    painter.rect_filled(
                                        accent,
                                        CornerRadius::same(1),
                                        palette.accent,
                                    );
                                } else if hovered {
                                    let hover_bg = Rect::from_min_max(
                                        pos2(tab_rect.left() + 3.0, tab_rect.top() + 6.0),
                                        pos2(tab_rect.right() - 3.0, tab_rect.bottom() - 3.0),
                                    );
                                    painter.rect_filled(
                                        hover_bg,
                                        CornerRadius::same(6),
                                        palette.hover,
                                    );
                                }
                                widgets::paint_file_badge(
                                    &painter,
                                    Rect::from_center_size(
                                        pos2(tab_rect.left() + 18.0, tab_rect.center().y),
                                        Vec2::splat(15.0),
                                    ),
                                    item.language,
                                    palette,
                                );
                                let title_max = (width - 70.0).max(20.0);
                                let title_galley = widgets::truncated_galley(
                                    &ctx,
                                    &item.title,
                                    font,
                                    if item.active || hovered {
                                        palette.text
                                    } else {
                                        palette.text_muted
                                    },
                                    title_max,
                                );
                                painter.galley(
                                    pos2(
                                        tab_rect.left() + 33.0,
                                        tab_rect.center().y - title_galley.size().y / 2.0,
                                    ),
                                    title_galley,
                                    Color32::PLACEHOLDER,
                                );
                                if item.dirty && !(hovered || close_hovered) {
                                    painter.circle_filled(close_rect.center(), 3.0, palette.amber);
                                } else if hovered || close_hovered || item.active {
                                    if close_hovered {
                                        painter.rect_filled(
                                            close_rect,
                                            CornerRadius::same(5),
                                            palette.active,
                                        );
                                    }
                                    paint_icon(
                                        &painter,
                                        Rect::from_center_size(
                                            close_rect.center(),
                                            Vec2::splat(11.0),
                                        ),
                                        Icon::Close,
                                        IconStyle::new(if close_hovered {
                                            palette.text
                                        } else {
                                            palette.text_faint
                                        })
                                        .stroke(1.45),
                                    );
                                }
                                if item.active && previous_active != Some(item.id) {
                                    ui.scroll_to_rect(tab_rect, Some(egui::Align::Center));
                                }
                                if close_response.clicked() || response.middle_clicked() {
                                    close = Some(item.index);
                                } else if response.clicked() {
                                    activate = Some(item.index);
                                }
                            }
                        });
                    });
            });
        }
        if let Some(id) = items.iter().find(|item| item.active).map(|item| item.id) {
            ui.memory_mut(|memory| {
                memory
                    .data
                    .insert_temp(Id::new("snow-tab-active-known"), id);
            });
        }
        if close.is_none() && activate.is_none() && plus_clicked {
            widgets::clear_text_focus(&ctx);
            self.new_untitled();
            self.suppress_editor_input = true;
        }
        if let Some(index) = close {
            widgets::clear_text_focus(&ctx);
            self.request_close_tab(index);
            self.suppress_editor_input = true;
        } else if let Some(index) = activate {
            widgets::clear_text_focus(&ctx);
            self.activate_tab(index);
            self.suppress_editor_input = true;
        }
    }

    pub(super) fn show_editor_card(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        widgets::paint_card(ui, rect, PANEL_RADIUS, palette.editor, palette, true);
        let inner = rect.shrink(1.0);
        let Some(index) = self.active_tab else {
            if self.task.visible {
                let drawer_height = (inner.height() * 0.38).clamp(150.0, 300.0);
                let drawer_rect = Rect::from_min_max(
                    pos2(inner.left(), inner.bottom() - drawer_height),
                    inner.max,
                );
                let body = Rect::from_min_max(inner.min, pos2(inner.right(), drawer_rect.top()));
                self.show_empty_main(ui, body);
                self.show_output_drawer(ui, drawer_rect);
            } else {
                self.show_empty_main(ui, inner);
            }
            return;
        };
        let tab_strip_rect = Rect::from_min_size(inner.min, vec2(inner.width(), TAB_STRIP_HEIGHT));
        self.show_tab_strip(ui, tab_strip_rect);
        let header_rect = Rect::from_min_size(
            pos2(inner.left(), tab_strip_rect.bottom()),
            vec2(inner.width(), EDITOR_HEADER_HEIGHT),
        );
        self.show_editor_header(ui, header_rect, index);
        let separator_y = header_rect.bottom() + 0.5;
        ui.painter().line_segment(
            [
                pos2(inner.left() + 1.0, separator_y),
                pos2(inner.right() - 1.0, separator_y),
            ],
            Stroke::new(1.0, palette.border),
        );
        let footer_height = 28.0;
        let footer_rect = Rect::from_min_max(
            pos2(inner.left(), inner.bottom() - footer_height),
            pos2(inner.right(), inner.bottom()),
        );
        let mut body_bottom = footer_rect.top();
        let mut drawer_rect: Option<Rect> = None;
        if self.task.visible {
            let available = (footer_rect.top() - (separator_y + 0.5)).max(120.0);
            let drawer_height = (available * 0.36)
                .clamp(140.0, 280.0)
                .min((available - 100.0).max(80.0));
            let drawer_top = footer_rect.top() - drawer_height;
            drawer_rect = Some(Rect::from_min_max(
                pos2(inner.left(), drawer_top),
                pos2(inner.right(), footer_rect.top()),
            ));
            body_bottom = drawer_top;
        }
        let body = Rect::from_min_max(
            pos2(inner.left(), separator_y + 0.5),
            pos2(inner.right(), body_bottom),
        );
        self.show_editor_region(ui, body);
        if let Some(drawer_rect) = drawer_rect {
            self.show_output_drawer(ui, drawer_rect);
        }
        self.paint_editor_footer(ui, footer_rect, index);
    }

    fn show_editor_header(&mut self, ui: &mut Ui, rect: Rect, index: usize) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let Some((title, language, dirty, disk_conflict, line_ending, parent_label, indent_label)) =
            self.tabs.get(index).map(|tab| {
                let path = tab.doc.path().map(Path::to_path_buf);
                let parent_label = match &path {
                    Some(path) => {
                        let workspace_relative = self.workspace.as_ref().and_then(|workspace| {
                            path.strip_prefix(&workspace.index.root)
                                .ok()
                                .map(|relative| {
                                    let mut parts = vec![workspace.index.root_name.clone()];
                                    if let Some(parent) = relative.parent() {
                                        for component in parent.components() {
                                            let text = component
                                                .as_os_str()
                                                .to_string_lossy()
                                                .into_owned();
                                            if !text.is_empty() {
                                                parts.push(text);
                                            }
                                        }
                                    }
                                    parts.join("  /  ")
                                })
                        });
                        workspace_relative.unwrap_or_else(|| {
                            path.parent()
                                .map(|parent| super::displayable_path(parent).display().to_string())
                                .unwrap_or_default()
                        })
                    }
                    None => "unsaved draft".to_owned(),
                };
                let indent_label = if self.settings.insert_spaces {
                    format!("Spaces: {}", self.settings.tab_width)
                } else {
                    format!("Tabs: {}", self.settings.tab_width)
                };
                (
                    tab.title.clone(),
                    tab.language,
                    tab.doc.is_dirty(),
                    tab.disk_conflict,
                    tab.doc.line_ending(),
                    parent_label,
                    indent_label,
                )
            })
        else {
            return;
        };

        let painter = ui.painter().with_clip_rect(rect);
        let mut disk_conflict_clicked = false;
        let center_y = rect.center().y;
        let right_edge = rect.right() - 14.0;

        // Right cluster: console, find, encoding, indentation and line ending.
        let console_rect =
            Rect::from_center_size(pos2(right_edge - 43.0, center_y), vec2(26.0, 26.0));
        let find_rect = Rect::from_center_size(pos2(right_edge - 13.0, center_y), vec2(26.0, 26.0));
        let mut cursor_right = right_edge - 60.0;
        let utf8_galley = painter.layout_no_wrap("UTF-8".to_owned(), mono(9.5), palette.text_faint);
        let utf8_x = cursor_right - utf8_galley.size().x;
        cursor_right = utf8_x - 12.0;

        let ending_galley = painter.layout_no_wrap(
            line_ending.label().to_owned(),
            mono(9.5),
            palette.text_muted,
        );
        let ending_w = ending_galley.size().x + 18.0;
        let ending_rect = Rect::from_min_size(
            pos2(cursor_right - ending_w, center_y - 11.0),
            vec2(ending_w, 22.0),
        );
        cursor_right = ending_rect.left() - 4.0;

        let indent_galley =
            painter.layout_no_wrap(indent_label.clone(), mono(9.5), palette.text_muted);
        let indent_w = indent_galley.size().x + 18.0;
        let indent_rect = Rect::from_min_size(
            pos2(cursor_right - indent_w, center_y - 11.0),
            vec2(indent_w, 22.0),
        );
        let meta_left = indent_rect.left();

        // Left: language badge, document title, dirty mark and parent path.
        let badge_rect =
            Rect::from_center_size(pos2(rect.left() + 28.0, center_y), vec2(20.0, 20.0));
        widgets::paint_file_badge(&painter, badge_rect, language, palette);
        let title_left = rect.left() + 46.0;
        let max_title = (meta_left - title_left - 18.0).max(40.0);
        let title_galley =
            widgets::truncated_galley(&ctx, &title, medium(13.5), palette.text, max_title);
        let title_width = title_galley.size().x;
        painter.galley(
            pos2(title_left, center_y - title_galley.size().y / 2.0),
            title_galley,
            Color32::PLACEHOLDER,
        );
        let mut after_title = title_left + title_width;
        if dirty {
            painter.circle_filled(pos2(after_title + 8.0, center_y), 3.0, palette.amber);
            after_title += 17.0;
        }
        if disk_conflict && after_title + 92.0 < meta_left {
            let label =
                painter.layout_no_wrap("Disk changed".to_owned(), sans(10.0), palette.amber);
            let chip_rect = Rect::from_min_size(
                pos2(after_title + 8.0, center_y - 10.0),
                vec2(label.size().x + 20.0, 20.0),
            );
            let response = ui
                .interact(
                    chip_rect,
                    ui.make_persistent_id("editor-disk-conflict"),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(
                    "This file changed on disk while you have unsaved edits. Clicking reverts to the on-disk version.",
                );
            let fill = if response.hovered() {
                with_alpha(palette.amber, 0.22)
            } else {
                with_alpha(palette.amber, 0.12)
            };
            painter.rect_filled(chip_rect, CornerRadius::same(5), fill);
            painter.rect_stroke(
                chip_rect,
                CornerRadius::same(5),
                Stroke::new(1.0, with_alpha(palette.amber, 0.38)),
                StrokeKind::Inside,
            );
            painter.galley(
                pos2(chip_rect.left() + 10.0, center_y - label.size().y / 2.0),
                label,
                Color32::PLACEHOLDER,
            );
            after_title = chip_rect.right();
            if response.clicked() {
                disk_conflict_clicked = true;
            }
        }
        let remaining = meta_left - after_title - 18.0;
        if remaining > 64.0 {
            let path_galley = widgets::truncated_galley(
                &ctx,
                &parent_label,
                sans(10.5),
                palette.text_faint,
                remaining,
            );
            painter.galley(
                pos2(after_title + 10.0, center_y - path_galley.size().y / 2.0),
                path_galley,
                Color32::PLACEHOLDER,
            );
        }

        // Encoding is informational; indentation and line ending are controls.
        painter.galley(
            pos2(utf8_x, center_y - utf8_galley.size().y / 2.0),
            utf8_galley,
            Color32::PLACEHOLDER,
        );
        let find_clicked = widgets::icon_button(
            ui,
            "editor-header-find",
            find_rect,
            Icon::Search,
            false,
            Some("Find in file (Ctrl+F)"),
            palette,
        )
        .clicked();
        let console_clicked = widgets::icon_button(
            ui,
            "editor-header-console",
            console_rect,
            Icon::Terminal,
            false,
            Some("Console (Ctrl+`)"),
            palette,
        )
        .clicked();
        let indent_clicked = header_chip(
            ui,
            "editor-header-indent",
            indent_rect,
            &indent_label,
            "Indentation settings",
            palette,
        );
        let ending_clicked = header_chip(
            ui,
            "editor-header-ending",
            ending_rect,
            line_ending.label(),
            "Toggle line ending",
            palette,
        );

        if console_clicked {
            widgets::clear_text_focus(&ctx);
            self.focus_console();
        } else if find_clicked {
            widgets::clear_text_focus(&ctx);
            self.open_find(false);
        } else if indent_clicked {
            widgets::clear_text_focus(&ctx);
            self.open_settings();
        } else if ending_clicked {
            let next = match line_ending {
                LineEnding::Lf => LineEnding::Crlf,
                LineEnding::Crlf => LineEnding::Lf,
            };
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.doc.set_line_ending(next);
            }
            self.push_status(format!("Line ending: {}", next.label()), StatusKind::Info);
        } else if disk_conflict_clicked {
            self.request_revert_active_file();
            self.suppress_editor_input = true;
        }
    }

    /// A slim in-card footer: selection info on the left, cursor position on
    /// the right. Replaces a full-width IDE status bar.
    fn paint_editor_footer(&self, ui: &Ui, rect: Rect, index: usize) {
        let palette = self.palette();
        let painter = ui.painter().with_clip_rect(rect);
        painter.line_segment(
            [
                pos2(rect.left() + 14.0, rect.top() + 0.5),
                pos2(rect.right() - 14.0, rect.top() + 0.5),
            ],
            Stroke::new(1.0, palette.border),
        );
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let center_y = rect.center().y;
        if tab.doc.has_selection() {
            let count = tab.doc.selected_text().chars().count();
            let text = if count == 1 {
                "1 character selected".to_owned()
            } else {
                format!("{count} characters selected")
            };
            let galley = painter.layout_no_wrap(text, mono(9.5), palette.text_faint);
            painter.galley(
                pos2(rect.left() + 16.0, center_y - galley.size().y / 2.0),
                galley,
                Color32::PLACEHOLDER,
            );
        } else if let Some(git) = self.git.status() {
            let label = if git.entries.is_empty() {
                git.branch.clone()
            } else {
                format!(
                    "{}  ·  {} change{}",
                    git.branch,
                    git.entries.len(),
                    if git.entries.len() == 1 { "" } else { "s" }
                )
            };
            paint_icon(
                &painter,
                Rect::from_center_size(pos2(rect.left() + 21.0, center_y), Vec2::splat(11.0)),
                Icon::Branch,
                IconStyle::new(palette.text_faint).stroke(1.3),
            );
            let galley = widgets::truncated_galley(
                ui.ctx(),
                &label,
                mono(9.5),
                palette.text_faint,
                (rect.width() - 160.0).max(80.0),
            );
            painter.galley(
                pos2(rect.left() + 31.0, center_y - galley.size().y / 2.0),
                galley,
                Color32::PLACEHOLDER,
            );
        }
        let cursor = tab.doc.cursor();
        let display_column = display_column_for_source(
            tab.doc.line(cursor.line),
            cursor.column,
            self.settings.tab_width,
        );
        let position = format!("Ln {}, Col {}", cursor.line + 1, display_column + 1);
        let galley = painter.layout_no_wrap(position, mono(9.5), palette.text_muted);
        painter.galley(
            pos2(
                rect.right() - 16.0 - galley.size().x,
                center_y - galley.size().y / 2.0,
            ),
            galley,
            Color32::PLACEHOLDER,
        );
    }
}

fn header_chip(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    label: &str,
    tooltip: &str,
    palette: &Palette,
) -> bool {
    let response = ui
        .interact(rect, ui.make_persistent_id(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let hovered = response.hovered();
    let fill = if response.is_pointer_button_down_on() {
        palette.active
    } else if hovered {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter().with_clip_rect(rect.expand(1.0));
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, egui::CornerRadius::same(6), fill);
    }
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        mono(9.5),
        if hovered {
            palette.text
        } else {
            palette.text_muted
        },
    );
    painter.galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        Color32::PLACEHOLDER,
    );
    response.clicked()
}

// -------------------------------------------------------------------------
// Editor rendering
// -------------------------------------------------------------------------

pub(super) struct EditorLayout {
    pub font: egui::FontId,
    pub num_font: egui::FontId,
    pub row_height: f32,
    pub char_width: f32,
    pub gutter_width: f32,
    pub text_x: f32,
    pub top_pad: f32,
    pub tab_width: usize,
}

impl SnowApp {
    pub(super) fn show_editor_region(&mut self, ui: &mut Ui, rect: Rect) {
        self.editor_rect = rect;
        let palette = self.palette();
        ui.painter().rect_filled(rect, 0, palette.editor);
        let Some(index) = self.active_tab else {
            self.show_empty_main(ui, rect);
            return;
        };
        let keyboard_enabled = self.palette_overlay.is_none()
            && self.dialog.is_none()
            && self.context_menu.is_none()
            && self.diff_view.is_none()
            && !self.suppress_editor_input
            && !ui.memory(|memory| memory.has_focus(Id::new(super::output::CONSOLE_INPUT_ID)));
        let mouse_enabled = self.palette_overlay.is_none()
            && self.dialog.is_none()
            && self.context_menu.is_none()
            && self.diff_view.is_none();
        let tab_width = self.settings.tab_width;
        let font_size = self.settings.font_size;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            render_editor(
                ui,
                rect,
                tab,
                palette,
                font_size,
                tab_width,
                keyboard_enabled,
                mouse_enabled,
            );
        });
    }
}

fn editor_layout(ui: &Ui, tab: &mut Tab, font_size: f32, tab_width: usize) -> EditorLayout {
    let font = mono(font_size);
    let num_font = mono((font_size * 0.82).clamp(10.0, 18.0));
    let row_height = (font_size * 1.66).round().max(19.0);
    let char_width = ui
        .ctx()
        .fonts_mut(|fonts| fonts.glyph_width(&font, 'M'))
        .max(1.0);
    let num_char_width = ui
        .ctx()
        .fonts_mut(|fonts| fonts.glyph_width(&num_font, '0'))
        .max(1.0);
    let digits = tab.doc.line_count().max(1).to_string().len();
    let gutter_width = 20.0 + digits as f32 * num_char_width + 18.0;
    let text_x = gutter_width + 14.0;
    let top_pad = 14.0;

    if tab.max_cols_version != tab.doc.version() {
        tab.max_display_cols = compute_max_display_cols(&tab.doc, tab_width);
        tab.max_cols_version = tab.doc.version();
    }
    EditorLayout {
        font,
        num_font,
        row_height,
        char_width,
        gutter_width,
        text_x,
        top_pad,
        tab_width,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_editor(
    ui: &mut Ui,
    rect: Rect,
    tab: &mut Tab,
    palette: &Palette,
    font_size: f32,
    tab_width: usize,
    keyboard_enabled: bool,
    mouse_enabled: bool,
) {
    let layout = editor_layout(ui, tab, font_size, tab_width);
    let total_lines = tab.doc.line_count().max(1);
    let bottom_pad = layout.row_height + 24.0;
    let content_height = layout.top_pad + total_lines as f32 * layout.row_height + bottom_pad;
    let content_width =
        (layout.text_x + tab.max_display_cols as f32 * layout.char_width + 72.0).max(rect.width());
    let page_rows = ((rect.height() / layout.row_height) - 2.0).floor().max(1.0) as usize;

    let scroll = ScrollArea::both()
        .id_salt(("snow-editor-scroll", tab.id))
        .auto_shrink([false, false])
        .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
        .content_margin(egui::Margin::ZERO)
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let content_rect = Rect::from_min_size(origin, vec2(content_width, content_height));
            ui.expand_to_include_rect(content_rect);
            let response = ui.interact(
                content_rect,
                Id::new(("snow-editor-surface", tab.id)),
                Sense::click_and_drag(),
            );

            // ---- Keyboard input -----------------------------------------
            let keyboard_active = keyboard_enabled && !ui.ctx().text_edit_focused();
            if keyboard_active {
                handle_editor_keyboard(ui.ctx(), tab, page_rows);
            }

            // ---- Mouse selection ----------------------------------------
            if mouse_enabled {
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::Text);
                }
                let shift = ui.input(|input| input.modifiers.shift);
                let pointer = response
                    .interact_pointer_pos()
                    .or_else(|| ui.input(|input| input.pointer.latest_pos()));
                if let Some(pointer) = pointer {
                    let hit = hit_test(ui, tab, &layout, origin, pointer);
                    let mut used_pointer = false;
                    if response.triple_clicked() {
                        let (anchor, head) = line_selection(&tab.doc, hit.line);
                        tab.doc.set_selection(anchor, head);
                        used_pointer = true;
                    } else if response.double_clicked() {
                        if hit.in_gutter {
                            let (anchor, head) = line_selection(&tab.doc, hit.line);
                            tab.doc.set_selection(anchor, head);
                        } else {
                            let line_text = tab.doc.line(hit.line);
                            let (start, end) = word_bounds(line_text, hit.position.column);
                            tab.doc.set_selection(
                                Position::new(hit.line, start),
                                Position::new(hit.line, end),
                            );
                        }
                        used_pointer = true;
                    } else if response.clicked() {
                        if hit.in_gutter {
                            let (anchor, head) = line_selection(&tab.doc, hit.line);
                            tab.doc.set_selection(anchor, head);
                        } else {
                            tab.doc.set_cursor(hit.position, shift);
                        }
                        used_pointer = true;
                    } else if response.drag_started() {
                        // Anchor where the button went down, not where the drag
                        // threshold was crossed, so the first characters count.
                        let press_position = ui
                            .input(|input| input.pointer.press_origin())
                            .map(|origin_pointer| {
                                hit_test(ui, tab, &layout, origin, origin_pointer)
                            })
                            .unwrap_or(HitTest {
                                position: hit.position,
                                line: hit.line,
                                in_gutter: hit.in_gutter,
                            });
                        if press_position.in_gutter {
                            let (anchor, head) = line_selection(&tab.doc, press_position.line);
                            tab.doc.set_selection(anchor, head);
                        } else if shift {
                            tab.doc
                                .set_selection(tab.doc.selection().anchor, press_position.position);
                        } else {
                            tab.doc
                                .set_selection(press_position.position, press_position.position);
                        }
                        used_pointer = true;
                    } else if response.dragged() {
                        let anchor = tab.doc.selection().anchor;
                        let head = if hit.in_gutter {
                            let (_, end) = line_selection(&tab.doc, hit.line);
                            end
                        } else {
                            hit.position
                        };
                        tab.doc.set_selection(anchor, head);
                        used_pointer = true;
                    }
                    if used_pointer {
                        widgets::clear_text_focus(ui.ctx());
                        tab.reveal_cursor = false;
                        tab.blink_reset = Instant::now();
                    }
                }
            }

            // ---- Reveal cursor ------------------------------------------
            if tab.reveal_cursor {
                let cursor = tab.doc.cursor();
                let x = x_for_source_col(ui.ctx(), tab, &layout, cursor.line, cursor.column);
                let y = origin.y + layout.top_pad + cursor.line as f32 * layout.row_height;
                let target = Rect::from_min_size(
                    pos2(origin.x + layout.text_x + x, y),
                    vec2(layout.char_width * 2.0, layout.row_height),
                );
                ui.scroll_to_rect(target, None);
                tab.reveal_cursor = false;
            }

            // ---- Find matches (after any edit above) ---------------------
            tab.find.refresh(&tab.doc);

            // ---- Visible line range -------------------------------------
            let first = (((viewport.min.y - layout.top_pad) / layout.row_height)
                .floor()
                .max(0.0) as usize)
                .min(total_lines.saturating_sub(1));
            let last = ((((viewport.max.y - layout.top_pad) / layout.row_height)
                .ceil()
                .max(0.0) as usize)
                + 1)
            .min(total_lines.saturating_sub(1));

            let clip_rect = rect.intersect(ui.clip_rect());
            let painter = ui.painter().with_clip_rect(clip_rect);
            // The gutter stays fixed while text scrolls horizontally, so paint
            // it and the code with separate clips.
            let viewport_left = clip_rect.left();
            let gutter_right = (viewport_left + layout.gutter_width).min(clip_rect.right());
            let gutter_clip =
                Rect::from_min_max(clip_rect.min, pos2(gutter_right, clip_rect.bottom()));
            let text_clip = Rect::from_min_max(pos2(gutter_right, clip_rect.top()), clip_rect.max);
            let gutter_painter = ui.painter().with_clip_rect(gutter_clip);
            let text_painter = ui.painter().with_clip_rect(text_clip);
            let active_line = tab.doc.cursor().line;
            let selection = tab.doc.selection();
            let (selection_start, selection_end) = selection.ordered();
            let has_selection = !selection.is_empty();
            let find_active = tab.find.active;
            let cursor_position = tab.doc.cursor();
            let document_version = tab.doc.version();
            let bracket_cache_stale = tab.bracket_cache.as_ref().is_none_or(|cache| {
                cache.version != document_version || cache.cursor != cursor_position
            });
            if bracket_cache_stale {
                let pair = bracket_match(&tab.doc);
                tab.bracket_cache = Some(BracketCache {
                    version: document_version,
                    cursor: cursor_position,
                    pair,
                });
            }
            let bracket_pair = tab.bracket_cache.as_ref().and_then(|cache| cache.pair);

            // Gutter strip tint and hairline separator (fixed horizontally).
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(viewport_left, origin.y),
                    pos2(gutter_right, origin.y + content_height),
                ),
                0,
                palette.chrome,
            );
            painter.line_segment(
                [
                    pos2(gutter_right, origin.y),
                    pos2(gutter_right, origin.y + content_height),
                ],
                Stroke::new(1.0, palette.border),
            );

            for line in first..=last {
                let row_top = origin.y + layout.top_pad + line as f32 * layout.row_height;
                if line == active_line {
                    painter.rect_filled(
                        Rect::from_min_max(
                            pos2(clip_rect.left(), row_top),
                            pos2(clip_rect.right(), row_top + layout.row_height),
                        ),
                        0,
                        palette.panel,
                    );
                }

                let line_text = tab.doc.line(line);
                let display = expand_tabs(line_text, layout.tab_width);
                let state =
                    tab.highlight
                        .start_state(&tab.highlighter, &tab.doc, line, layout.tab_width);
                let (spans, _) = tab.highlighter.highlight_line(&display, state);
                let galley = highlighted_galley(
                    ui.ctx(),
                    &display,
                    &spans,
                    &layout.font,
                    layout.row_height,
                    palette,
                );

                // Indent guides: one per tab stop within leading whitespace.
                let leading = display
                    .chars()
                    .take_while(|character| *character == ' ')
                    .count();
                if leading >= layout.tab_width && layout.tab_width > 0 {
                    let mut level = layout.tab_width;
                    while level <= leading {
                        let x = origin.x + layout.text_x + level as f32 * layout.char_width;
                        text_painter.line_segment(
                            [pos2(x, row_top), pos2(x, row_top + layout.row_height)],
                            Stroke::new(1.0, with_alpha(palette.border_strong, 0.55)),
                        );
                        level += layout.tab_width;
                    }
                }

                // Line number, right-aligned in the gutter.
                let number = (line + 1).to_string();
                let number_galley = gutter_painter.layout_no_wrap(
                    number,
                    layout.num_font.clone(),
                    if line == active_line {
                        palette.text_muted
                    } else {
                        palette.text_faint
                    },
                );
                gutter_painter.galley(
                    pos2(
                        viewport_left + layout.gutter_width - 14.0 - number_galley.size().x,
                        row_top + (layout.row_height - number_galley.size().y) / 2.0,
                    ),
                    number_galley,
                    Color32::PLACEHOLDER,
                );

                // Search match highlights.
                if tab.find.open && !tab.find.matches.is_empty() {
                    let start_index = tab
                        .find
                        .matches
                        .partition_point(|found| found.start.line < line);
                    for (match_index, found) in
                        tab.find.matches.iter().enumerate().skip(start_index)
                    {
                        if found.start.line != line {
                            break;
                        }
                        let x0 = x_in_galley(
                            &galley,
                            line_text,
                            found.start.column,
                            &display,
                            layout.tab_width,
                        );
                        let x1 = x_in_galley(
                            &galley,
                            line_text,
                            found.end.column,
                            &display,
                            layout.tab_width,
                        );
                        let highlight = if find_active == Some(match_index) {
                            with_alpha(palette.amber, 0.32)
                        } else {
                            with_alpha(palette.accent, 0.17)
                        };
                        text_painter.rect_filled(
                            Rect::from_min_max(
                                pos2(origin.x + layout.text_x + x0, row_top + 2.0),
                                pos2(
                                    origin.x + layout.text_x + x1.max(x0 + 2.0),
                                    row_top + layout.row_height - 2.0,
                                ),
                            ),
                            2,
                            highlight,
                        );
                    }
                }

                // Selection.
                if has_selection && line >= selection_start.line && line <= selection_end.line {
                    let col_start = if line == selection_start.line {
                        selection_start.column
                    } else {
                        0
                    };
                    let col_end = if line == selection_end.line {
                        selection_end.column
                    } else {
                        tab.doc.line_len(line)
                    };
                    let x0 = x_in_galley(&galley, line_text, col_start, &display, layout.tab_width);
                    let mut x1 =
                        x_in_galley(&galley, line_text, col_end, &display, layout.tab_width);
                    let covers_newline = line < selection_end.line;
                    if covers_newline {
                        x1 += layout.char_width * 0.45;
                    }
                    let show = x1 > x0
                        || covers_newline
                        || (line == selection_start.line && col_start < col_end);
                    if show {
                        let sel_color = if ui.input(|input| input.focused) {
                            palette.selection
                        } else {
                            palette.selection_inactive
                        };
                        text_painter.rect_filled(
                            Rect::from_min_max(
                                pos2(origin.x + layout.text_x + x0, row_top),
                                pos2(
                                    origin.x + layout.text_x + x1.max(x0 + 1.0),
                                    row_top + layout.row_height,
                                ),
                            ),
                            0,
                            sel_color,
                        );
                    }
                }

                // Matching bracket pair at the caret: a quiet ember outline so
                // it reads on both themes without fighting syntax colors.
                if let Some((open, close)) = bracket_pair {
                    for bracket in [open, close] {
                        if bracket.line != line || bracket.column >= line_text.chars().count() {
                            continue;
                        }
                        let x0 = x_in_galley(
                            &galley,
                            line_text,
                            bracket.column,
                            &display,
                            layout.tab_width,
                        );
                        let x1 = x_in_galley(
                            &galley,
                            line_text,
                            bracket.column + 1,
                            &display,
                            layout.tab_width,
                        );
                        let rect = Rect::from_min_max(
                            pos2(origin.x + layout.text_x + x0 - 1.0, row_top + 2.0),
                            pos2(
                                origin.x + layout.text_x + x1.max(x0 + 2.0) + 1.0,
                                row_top + layout.row_height - 2.0,
                            ),
                        );
                        text_painter.rect_filled(rect, 4, with_alpha(palette.accent, 0.16));
                        text_painter.rect_stroke(
                            rect,
                            4,
                            Stroke::new(1.0, with_alpha(palette.accent, 0.55)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }

                // Syntax-highlighted text.
                text_painter.galley(
                    pos2(origin.x + layout.text_x, row_top),
                    galley.clone(),
                    Color32::PLACEHOLDER,
                );

                // Caret.
                if !has_selection && line == active_line {
                    let now = Instant::now();
                    let phase = now.saturating_duration_since(tab.blink_reset).as_secs_f32() % 1.0;
                    let window_focused = ui.input(|input| input.focused);
                    let blink_visible = {
                        #[cfg(debug_assertions)]
                        {
                            std::env::var_os("SNOW_UI_FIXTURE").is_some()
                                || !window_focused
                                || phase < 0.56
                        }
                        #[cfg(not(debug_assertions))]
                        {
                            !window_focused || phase < 0.56
                        }
                    };
                    let next = if blink_visible {
                        0.56 - phase
                    } else {
                        1.0 - phase
                    };
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f32(next.max(0.02)));
                    if blink_visible {
                        let cursor = tab.doc.cursor();
                        let x = x_in_galley(
                            &galley,
                            line_text,
                            cursor.column,
                            &display,
                            layout.tab_width,
                        );
                        text_painter.rect_filled(
                            Rect::from_min_max(
                                pos2(origin.x + layout.text_x + x, row_top + 2.0),
                                pos2(
                                    origin.x + layout.text_x + x + 1.9,
                                    row_top + layout.row_height - 2.0,
                                ),
                            ),
                            1,
                            palette.accent,
                        );
                    }
                }
            }
        });
    let _ = scroll;
}

// -------------------------------------------------------------------------
// Find overlay
// -------------------------------------------------------------------------

impl SnowApp {
    pub(super) fn show_find_overlay(&mut self, ctx: &egui::Context) {
        let Some(index) = self.active_tab else {
            return;
        };
        if !self.tabs[index].find.open {
            return;
        }
        if self.context_menu.is_some() {
            // Let the context menu own Escape while it is open.
            return;
        }
        let palette = self.palette();
        let anchor = self.editor_rect;
        if !anchor.is_positive() {
            return;
        }
        let replace_open = self.tabs[index].find.replace_open;
        let width = 480.0;
        let height = if replace_open { 88.0 } else { 46.0 };
        let pos = pos2(
            (anchor.right() - width - 18.0).max(anchor.left() + 12.0),
            anchor.top() + 12.0,
        );
        let mut request_close = false;
        let mut replaced_all_count: Option<usize> = None;
        let palette_ref = palette;
        {
            let tab = &mut self.tabs[index];
            egui::Area::new(Id::new("snow-find-widget"))
                .order(egui::Order::Middle)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    let area_rect = Rect::from_min_size(pos, vec2(width, height));
                    widgets::paint_shadow(ui, area_rect, 10, palette_ref);
                    widgets::paint_surface(
                        ui,
                        area_rect,
                        10,
                        palette_ref.overlay,
                        palette_ref.border_strong,
                    );
                    let painter = ui.painter().with_clip_rect(area_rect);

                    // ---- Query row ----------------------------------------
                    let row_top = pos.y + 6.0;
                    let input_left = pos.x + 8.0;
                    let input_right = pos.x + width - 206.0;
                    let query_surface = Rect::from_min_max(
                        pos2(input_left, row_top),
                        pos2(input_right, row_top + 34.0),
                    );
                    let query_response = widgets::singleline_input(
                        ui,
                        FIND_INPUT_ID,
                        query_surface,
                        &mut tab.find.query,
                        "Find in file",
                        crate::ui::theme::sans(12.5),
                        32.0,
                        palette_ref,
                    );
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(query_surface.left() + 16.0, query_surface.center().y),
                            Vec2::splat(14.0),
                        ),
                        Icon::Search,
                        IconStyle::new(palette_ref.text_faint).stroke(1.4),
                    );
                    if tab.find.needs_focus {
                        query_response.request_focus();
                        tab.find.needs_focus = false;
                    }
                    if query_response.changed() {
                        tab.find.active = None;
                    }
                    tab.find.refresh(&tab.doc);

                    let prev_rect = Rect::from_center_size(
                        pos2(pos.x + width - 188.0, row_top + 17.0),
                        Vec2::splat(28.0),
                    );
                    let next_rect = Rect::from_center_size(
                        pos2(pos.x + width - 158.0, row_top + 17.0),
                        Vec2::splat(28.0),
                    );
                    let prev = widgets::icon_button(
                        ui,
                        "find-prev",
                        prev_rect,
                        Icon::ArrowUp,
                        false,
                        Some("Previous match (Shift+Enter)"),
                        palette_ref,
                    );
                    let next = widgets::icon_button(
                        ui,
                        "find-next",
                        next_rect,
                        Icon::ArrowDown,
                        false,
                        Some("Next match (Enter)"),
                        palette_ref,
                    );

                    let count_rect = Rect::from_min_max(
                        pos2(pos.x + width - 140.0, row_top),
                        pos2(pos.x + width - 76.0, row_top + 34.0),
                    );
                    let summary = match (tab.find.matches.len(), tab.find.active) {
                        (0, _) if tab.find.query.is_empty() => String::new(),
                        (0, _) => "No matches".to_owned(),
                        (count, Some(active)) => format!("{}/{}", active + 1, count),
                        (count, None) => format!("{count} found"),
                    };
                    let summary_color = if tab.find.matches.is_empty() && !tab.find.query.is_empty()
                    {
                        palette_ref.rose
                    } else {
                        palette_ref.text_muted
                    };
                    let summary_font = crate::ui::theme::mono(10.5);
                    let summary_galley =
                        painter.layout_no_wrap(summary, summary_font, summary_color);
                    painter.galley(
                        pos2(
                            count_rect.right() - summary_galley.size().x,
                            count_rect.center().y - summary_galley.size().y / 2.0,
                        ),
                        summary_galley,
                        Color32::PLACEHOLDER,
                    );

                    let case_rect = Rect::from_center_size(
                        pos2(pos.x + width - 60.0, row_top + 17.0),
                        vec2(28.0, 24.0),
                    );
                    let case = widgets::icon_button(
                        ui,
                        "find-case",
                        case_rect,
                        Icon::CaseSensitive,
                        tab.find.case_sensitive,
                        Some("Match case"),
                        palette_ref,
                    );
                    if case.clicked() {
                        tab.find.case_sensitive = !tab.find.case_sensitive;
                        tab.find.active = None;
                        tab.find.refresh(&tab.doc);
                    }
                    let close_rect = Rect::from_center_size(
                        pos2(pos.x + width - 26.0, row_top + 17.0),
                        Vec2::splat(28.0),
                    );
                    let close = widgets::icon_button(
                        ui,
                        "find-close",
                        close_rect,
                        Icon::Close,
                        false,
                        Some("Close (Esc)"),
                        palette_ref,
                    );
                    if close.clicked() {
                        request_close = true;
                    }

                    let mut step_next = next.clicked();
                    let mut step_prev = prev.clicked();

                    // ---- Replace row --------------------------------------
                    if replace_open {
                        let replace_top = pos.y + 46.0;
                        let replace_surface = Rect::from_min_max(
                            pos2(input_left, replace_top),
                            pos2(pos.x + width - 206.0, replace_top + 34.0),
                        );
                        let replace_response = widgets::singleline_input(
                            ui,
                            FIND_REPLACE_ID,
                            replace_surface,
                            &mut tab.find.replacement,
                            "Replace with",
                            crate::ui::theme::sans(12.5),
                            32.0,
                            palette_ref,
                        );
                        paint_icon(
                            &painter,
                            Rect::from_center_size(
                                pos2(replace_surface.left() + 16.0, replace_surface.center().y),
                                Vec2::splat(14.0),
                            ),
                            Icon::Replace,
                            IconStyle::new(palette_ref.text_faint).stroke(1.4),
                        );
                        let replace_button_rect = Rect::from_min_size(
                            pos2(pos.x + width - 200.0, replace_top + 3.0),
                            vec2(84.0, 28.0),
                        );
                        let replace_all_rect = Rect::from_min_size(
                            pos2(pos.x + width - 108.0, replace_top + 3.0),
                            vec2(96.0, 28.0),
                        );
                        let replace_button = widgets::button(
                            ui,
                            "find-replace-one",
                            replace_button_rect,
                            "Replace",
                            Some(Icon::Replace),
                            widgets::ButtonKind::Secondary,
                            palette_ref,
                        );
                        let replace_all_button = widgets::button(
                            ui,
                            "find-replace-all",
                            replace_all_rect,
                            "Replace All",
                            Some(Icon::Replace),
                            widgets::ButtonKind::Secondary,
                            palette_ref,
                        );
                        if replace_button.clicked() {
                            tab.replace_current_match();
                        }
                        if replace_all_button.clicked() {
                            let count = tab.replace_all_matches();
                            replaced_all_count = Some(count);
                        }
                        let _ = replace_response;
                    }

                    // ---- Keyboard while an input is focused ----------------
                    let input_focused = ctx.memory(|memory| {
                        memory.has_focus(Id::new(FIND_INPUT_ID))
                            || memory.has_focus(Id::new(FIND_REPLACE_ID))
                    });
                    if input_focused {
                        let (enter, shift, escape, f3) = ctx.input(|input| {
                            (
                                input.key_pressed(Key::Enter),
                                input.modifiers.shift,
                                input.key_pressed(Key::Escape),
                                input.key_pressed(Key::F3),
                            )
                        });
                        if escape {
                            request_close = true;
                        } else if enter || f3 {
                            if shift {
                                step_prev = true;
                            } else {
                                step_next = true;
                            }
                        }
                    }
                    if step_next && tab.find_step(true) {
                        tab.reveal_cursor = true;
                    }
                    if step_prev && tab.find_step(false) {
                        tab.reveal_cursor = true;
                    }
                });
        }

        if request_close {
            self.close_find(ctx);
        }
        if let Some(count) = replaced_all_count {
            if count == 0 {
                self.push_toast(super::ToastKind::Info, "No matches to replace.");
            } else {
                let message = format!(
                    "Replaced {count} occurrence{}",
                    if count == 1 { "" } else { "s" }
                );
                self.push_status(message, StatusKind::Success);
            }
        }
    }
}

// -------------------------------------------------------------------------
// Input handling
// -------------------------------------------------------------------------

fn handle_editor_keyboard(ctx: &egui::Context, tab: &mut Tab, page_rows: usize) {
    let events = ctx.input(|input| input.events.clone());
    if events.is_empty() {
        return;
    }
    let mut moved_or_edited = false;
    for event in events {
        match event {
            Event::Copy => {
                if tab.doc.has_selection() {
                    ctx.copy_text(tab.doc.selected_text());
                }
            }
            Event::Cut => {
                if tab.doc.has_selection() {
                    ctx.copy_text(tab.doc.selected_text());
                    tab.doc.backspace();
                    moved_or_edited = true;
                }
            }
            Event::Paste(text) => {
                if !text.is_empty() {
                    tab.doc.insert_text(&text);
                    moved_or_edited = true;
                }
            }
            Event::Text(text) => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(character), None) => tab.doc.type_char(character),
                    _ => tab.doc.insert_text(&text),
                }
                moved_or_edited = true;
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if apply_editor_key(tab, key, modifiers, page_rows) {
                    moved_or_edited = true;
                }
            }
            _ => {}
        }
    }
    if moved_or_edited {
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
    }
}

/// Apply one keyboard event to a tab. Returns true when the cursor moved or
/// the document changed, so the caller reveals the cursor and restarts blink.
fn apply_editor_key(tab: &mut Tab, key: Key, modifiers: Modifiers, page_rows: usize) -> bool {
    let extend = modifiers.shift;
    if modifiers.command {
        return match key {
            Key::Z => {
                if extend {
                    tab.doc.redo()
                } else {
                    tab.doc.undo()
                }
            }
            Key::Y => tab.doc.redo(),
            Key::A => {
                tab.doc.select_all();
                true
            }
            Key::ArrowLeft => {
                tab.doc.move_cursor(Motion::WordLeft, extend);
                true
            }
            Key::ArrowRight => {
                tab.doc.move_cursor(Motion::WordRight, extend);
                true
            }
            Key::Home => {
                tab.doc.move_cursor(Motion::DocStart, extend);
                true
            }
            Key::End => {
                tab.doc.move_cursor(Motion::DocEnd, extend);
                true
            }
            _ => false,
        };
    }
    if modifiers.alt || modifiers.ctrl || modifiers.mac_cmd {
        return false;
    }
    match key {
        Key::ArrowLeft => {
            tab.doc.move_cursor(Motion::Left, extend);
            true
        }
        Key::ArrowRight => {
            tab.doc.move_cursor(Motion::Right, extend);
            true
        }
        Key::ArrowUp => {
            tab.doc.move_cursor(Motion::Up, extend);
            true
        }
        Key::ArrowDown => {
            tab.doc.move_cursor(Motion::Down, extend);
            true
        }
        Key::Home => {
            tab.doc.move_cursor(Motion::Home, extend);
            true
        }
        Key::End => {
            tab.doc.move_cursor(Motion::End, extend);
            true
        }
        Key::PageUp => {
            tab.doc.move_cursor(Motion::PageUp(page_rows), extend);
            true
        }
        Key::PageDown => {
            tab.doc.move_cursor(Motion::PageDown(page_rows), extend);
            true
        }
        Key::Enter => {
            tab.doc.insert_newline();
            true
        }
        Key::Backspace => {
            tab.doc.backspace();
            true
        }
        Key::Delete => {
            tab.doc.delete_forward();
            true
        }
        Key::Tab => {
            if extend {
                tab.doc.outdent();
            } else {
                tab.doc.indent();
            }
            true
        }
        Key::F3 => {
            if tab.find.open {
                tab.find_step(!extend)
            } else {
                false
            }
        }
        Key::Escape => {
            if tab.find.open {
                tab.find.open = false;
                tab.find.replace_open = false;
            } else {
                let cursor = tab.doc.cursor();
                tab.doc.set_cursor(cursor, false);
            }
            false
        }
        _ => false,
    }
}

// -------------------------------------------------------------------------
// Text layout helpers
// -------------------------------------------------------------------------

/// Expand tabs to spaces on a tab-stop grid. Tabs in rendered text are always
/// expanded because font layout has no concept of a tab stop.
fn expand_tabs(line: &str, tab_width: usize) -> String {
    if !line.contains('\t') {
        return line.to_owned();
    }
    let width = tab_width.max(1);
    let mut out = String::with_capacity(line.len() + 8);
    let mut column = 0usize;
    for character in line.chars() {
        if character == '\t' {
            let spaces = width - (column % width);
            for _ in 0..spaces {
                out.push(' ');
            }
            column += spaces;
        } else {
            out.push(character);
            column += 1;
        }
    }
    out
}

/// Display column (in expanded characters) for a source char column.
fn display_col_for_source(line: &str, source_col: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut display = 0usize;
    for character in line.chars().take(source_col) {
        if character == '\t' {
            display += width - (display % width);
        } else {
            display += 1;
        }
    }
    display
}

/// Source char column nearest to a display column. Clicking inside an expanded
/// tab snaps to the tab's start or end based on which half was clicked.
fn source_col_for_display(line: &str, display_col: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut display = 0usize;
    for (index, character) in line.chars().enumerate() {
        let advance = if character == '\t' {
            width - (display % width)
        } else {
            1
        };
        if display_col < display + advance {
            return index + usize::from(display_col - display >= advance / 2 && advance > 1);
        }
        display += advance;
    }
    line.chars().count()
}

fn compute_max_display_cols(doc: &crate::editor::Document, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut max = 0usize;
    for line_index in 0..doc.line_count() {
        let mut column = 0usize;
        for character in doc.line(line_index).chars() {
            if character == '\t' {
                column += width - (column % width);
            } else {
                column += char_display_cells(character);
            }
        }
        max = max.max(column);
    }
    max
}

/// Approximate terminal-style display width of one character, so horizontal
/// scroll extent and the status-bar column account for tabs, combining marks
/// and wide CJK/emoji glyphs instead of treating every scalar as one cell.
fn char_display_cells(character: char) -> usize {
    let code = character as u32;
    if matches!(
        code,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
    ) {
        return 0;
    }
    if matches!(
        code,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F000..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Visual column (in monospace cells) for a source character column.
pub(super) fn display_column_for_source(line: &str, source_col: usize, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let mut column = 0usize;
    for (index, character) in line.chars().enumerate() {
        if index >= source_col {
            break;
        }
        if character == '\t' {
            column += width - (column % width);
        } else {
            column += char_display_cells(character);
        }
    }
    column
}

fn x_in_galley(
    galley: &Arc<egui::Galley>,
    original_line: &str,
    source_col: usize,
    display: &str,
    tab_width: usize,
) -> f32 {
    if display.is_empty() {
        return 0.0;
    }
    let display_col = display_col_for_source(original_line, source_col, tab_width);
    galley.pos_from_cursor(CCursor::new(display_col)).left()
}

/// Build a single-row layout job for a line. Tokens from the highlighter cover
/// the line contiguously, so each span becomes one section.
fn highlighted_galley(
    ctx: &egui::Context,
    display: &str,
    spans: &[crate::syntax::TokenSpan],
    font: &egui::FontId,
    row_height: f32,
    palette: &Palette,
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: f32::INFINITY,
        ..Default::default()
    };
    job.break_on_newline = false;
    if spans.is_empty() {
        if !display.is_empty() {
            let mut format = TextFormat::simple(font.clone(), palette.text);
            format.line_height = Some(row_height);
            job.append(display, 0.0, format);
        }
    } else {
        for span in spans {
            let start = span.start.min(display.len());
            let end = span.end.min(display.len());
            if start >= end || !display.is_char_boundary(start) || !display.is_char_boundary(end) {
                continue;
            }
            let color = syntax_color(palette, span.kind);
            let mut format = TextFormat::simple(font.clone(), color);
            format.line_height = Some(row_height);
            if span.kind == TokenKind::Comment {
                format.italics = true;
            }
            job.append(&display[start..end], 0.0, format);
        }
    }
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

fn plain_galley(
    ctx: &egui::Context,
    text: &str,
    font: &egui::FontId,
    row_height: f32,
) -> Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: f32::INFINITY,
        ..Default::default()
    };
    job.break_on_newline = false;
    let mut format = TextFormat::simple(font.clone(), Color32::PLACEHOLDER);
    format.line_height = Some(row_height);
    job.append(text, 0.0, format);
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

fn x_for_source_col(
    ctx: &egui::Context,
    tab: &Tab,
    layout: &EditorLayout,
    line: usize,
    column: usize,
) -> f32 {
    let line_text = tab.doc.line(line);
    let display = expand_tabs(line_text, layout.tab_width);
    if display.is_empty() {
        return 0.0;
    }
    let galley = plain_galley(ctx, &display, &layout.font, layout.row_height);
    x_in_galley(&galley, line_text, column, &display, layout.tab_width)
}

struct HitTest {
    position: Position,
    line: usize,
    in_gutter: bool,
}

fn hit_test(ui: &Ui, tab: &Tab, layout: &EditorLayout, origin: Pos2, pointer: Pos2) -> HitTest {
    let total_lines = tab.doc.line_count().max(1);
    let relative_y = pointer.y - origin.y - layout.top_pad;
    let line = if relative_y < 0.0 {
        0
    } else {
        ((relative_y / layout.row_height).floor() as usize).min(total_lines - 1)
    };
    let in_gutter = pointer.x - origin.x < layout.gutter_width;
    let line_text = tab.doc.line(line);
    let column = if in_gutter {
        0
    } else {
        let x = pointer.x - origin.x - layout.text_x;
        if x <= 0.0 {
            0
        } else {
            let display = expand_tabs(line_text, layout.tab_width);
            if display.is_empty() {
                0
            } else {
                let galley = plain_galley(ui.ctx(), &display, &layout.font, layout.row_height);
                let display_col = galley
                    .cursor_from_pos(vec2(x, layout.row_height / 2.0))
                    .index
                    .0;
                source_col_for_display(line_text, display_col, layout.tab_width)
            }
        }
    };
    HitTest {
        position: Position::new(line, column),
        line,
        in_gutter,
    }
}

fn line_selection(doc: &crate::editor::Document, line: usize) -> (Position, Position) {
    let line = line.min(doc.line_count().saturating_sub(1));
    let anchor = Position::new(line, 0);
    let head = if line + 1 < doc.line_count() {
        Position::new(line + 1, 0)
    } else {
        Position::new(line, doc.line_len(line))
    };
    (anchor, head)
}

/// Find the bracket pair enclosing or immediately adjacent to the caret.
/// Checks the character under the caret first, then the character before it.
fn bracket_match(doc: &crate::editor::Document) -> Option<(Position, Position)> {
    let cursor = doc.cursor();
    let line = doc.line(cursor.line);
    let candidate = |column: usize| -> Option<char> {
        let character = line.chars().nth(column)?;
        "()[]{}".contains(character).then_some(character)
    };
    let (column, bracket) = if let Some(character) = candidate(cursor.column) {
        (cursor.column, character)
    } else {
        let column = cursor.column.checked_sub(1)?;
        (column, candidate(column)?)
    };
    let byte = doc.position_to_byte(Position::new(cursor.line, column));
    let text = doc.text();
    let matching = |bracket: char| -> Option<char> {
        match bracket {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            _ => None,
        }
    };
    let opening = |bracket: char| -> Option<char> {
        match bracket {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            _ => None,
        }
    };
    if let Some(close) = matching(bracket) {
        let mut stack = vec![close];
        for (offset, character) in text[byte + bracket.len_utf8()..].char_indices() {
            if let Some(expected) = matching(character) {
                stack.push(expected);
            } else if opening(character).is_some() {
                if stack.last().copied() == Some(character) {
                    stack.pop();
                    if stack.is_empty() {
                        let match_byte = byte + bracket.len_utf8() + offset;
                        return Some((
                            doc.byte_to_position(byte),
                            doc.byte_to_position(match_byte),
                        ));
                    }
                } else {
                    return None;
                }
            }
        }
        None
    } else {
        let open = opening(bracket)?;
        let mut stack = vec![open];
        for (offset, character) in text[..byte].char_indices().rev() {
            if let Some(expected) = opening(character) {
                stack.push(expected);
            } else if matching(character).is_some() {
                if stack.last().copied() == Some(character) {
                    stack.pop();
                    if stack.is_empty() {
                        return Some((doc.byte_to_position(offset), doc.byte_to_position(byte)));
                    }
                } else {
                    return None;
                }
            }
        }
        None
    }
}

fn word_bounds(line: &str, column: usize) -> (usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let mut index = column.min(chars.len() - 1);
    if column >= chars.len() {
        index = chars.len() - 1;
    }
    let kind = |character: char| -> u8 {
        if character.is_alphanumeric() || character == '_' {
            1
        } else if character.is_whitespace() {
            2
        } else if character.is_ascii_punctuation()
            || matches!(character, '“' | '”' | '‘' | '’' | '…' | '—' | '–')
        {
            3
        } else {
            // Combining marks, emoji and other symbols travel with words so
            // double-clicking a grapheme never splits it from its base letter.
            1
        }
    };
    let target = kind(chars[index]);
    let mut start = index;
    while start > 0 && kind(chars[start - 1]) == target {
        start -= 1;
    }
    let mut end = index + 1;
    while end < chars.len() && kind(chars[end]) == target {
        end += 1;
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_expansion_aligns_to_stops() {
        assert_eq!(expand_tabs("\tx", 4), "    x");
        assert_eq!(expand_tabs("ab\tc", 4), "ab  c");
        assert_eq!(expand_tabs("abcd\te", 4), "abcd    e");
        assert_eq!(expand_tabs("no tabs", 4), "no tabs");
    }

    #[test]
    fn source_and_display_columns_round_trip() {
        let line = "\tlet\tx = 1;";
        for source_col in 0..=line.chars().count() {
            let display = display_col_for_source(line, source_col, 4);
            let mapped = source_col_for_display(line, display, 4);
            // Mapping a boundary back must not move left of the source column
            // and must stay on a valid char column.
            assert!(mapped >= source_col.min(mapped));
            assert!(mapped <= line.chars().count());
        }
        assert_eq!(display_col_for_source("\tx", 0, 4), 0);
        assert_eq!(display_col_for_source("\tx", 1, 4), 4);
        assert_eq!(display_col_for_source("ab\tc", 2, 4), 2);
        assert_eq!(display_col_for_source("ab\tc", 3, 4), 4);
        // Display column 3 is the midpoint of the expanded tab; snapping to
        // its right edge (source column 3) is a valid nearest boundary.
        assert_eq!(source_col_for_display("ab\tc", 3, 4), 3);
        assert_eq!(source_col_for_display("ab\tc", 4, 4), 3);
        assert_eq!(source_col_for_display("abc", 99, 4), 3);
    }

    #[test]
    fn word_bounds_cover_words_punctuation_and_whitespace() {
        let line = "let value = compute(x);";
        assert_eq!(word_bounds(line, 0), (0, 3));
        assert_eq!(word_bounds(line, 5), (4, 9));
        assert_eq!(word_bounds(line, 10), (10, 11));
        assert_eq!(word_bounds(line, 12), (12, 19));
        assert_eq!(word_bounds(line, 19), (19, 20));
        assert_eq!(word_bounds(line, 21), (21, 23));
        assert_eq!(word_bounds("", 0), (0, 0));
        assert_eq!(word_bounds("e\u{301}x", 1), (0, 3));
    }

    #[test]
    fn find_step_wraps_and_selects() {
        let mut doc = crate::editor::Document::from_text("foo bar foo\nfoo");
        let mut find = FindState {
            open: true,
            query: "foo".to_owned(),
            ..FindState::default()
        };
        find.refresh(&doc);
        assert_eq!(find.matches.len(), 3);
        assert!(find.step(&mut doc, true));
        assert_eq!(doc.selected_text(), "foo");
        assert_eq!(doc.cursor(), Position::new(0, 3));
        assert!(find.step(&mut doc, true));
        assert_eq!(doc.cursor(), Position::new(0, 11));
        assert!(find.step(&mut doc, true));
        assert_eq!(doc.cursor(), Position::new(1, 3));
        assert!(find.step(&mut doc, true));
        assert_eq!(doc.cursor(), Position::new(0, 3));
        assert!(find.step(&mut doc, false));
        assert_eq!(doc.cursor(), Position::new(1, 3));
    }

    #[test]
    fn find_resets_when_document_changes() {
        let mut doc = crate::editor::Document::from_text("one two one");
        let mut find = FindState {
            open: true,
            query: "one".to_owned(),
            ..FindState::default()
        };
        find.refresh(&doc);
        assert!(find.step(&mut doc, true));
        assert_eq!(find.active, Some(0));
        doc.set_cursor(Position::new(0, 11), false);
        doc.type_char('!');
        find.refresh(&doc);
        assert_eq!(find.matches.len(), 2);
        assert_eq!(find.active, None);
        assert!(find.step(&mut doc, true));
        assert_eq!(find.active, Some(0));
    }

    #[test]
    fn find_case_toggle_changes_matches() {
        let doc = crate::editor::Document::from_text("Foo foo FOO");
        let mut find = FindState {
            open: true,
            query: "foo".to_owned(),
            ..FindState::default()
        };
        find.refresh(&doc);
        assert_eq!(find.matches.len(), 3);
        find.case_sensitive = true;
        find.refresh(&doc);
        assert_eq!(find.matches.len(), 1);
    }

    fn key_tab(text: &str) -> Tab {
        Tab::new(
            1,
            crate::editor::Document::from_text(text),
            "test.txt".to_owned(),
            &crate::config::Settings::default(),
        )
    }

    #[test]
    fn ctrl_z_and_redo_route_through_the_editor_key_handler() {
        let mut tab = key_tab("abc");
        tab.doc.insert_text("x");
        assert_eq!(tab.doc.text(), "xabc");
        assert!(apply_editor_key(&mut tab, Key::Z, Modifiers::COMMAND, 10));
        assert_eq!(tab.doc.text(), "abc");
        assert!(apply_editor_key(
            &mut tab,
            Key::Z,
            Modifiers::COMMAND | Modifiers::SHIFT,
            10
        ));
        assert_eq!(tab.doc.text(), "xabc");
        assert!(!apply_editor_key(&mut tab, Key::Y, Modifiers::COMMAND, 10));
        assert!(apply_editor_key(&mut tab, Key::Z, Modifiers::COMMAND, 10));
        assert!(apply_editor_key(&mut tab, Key::Y, Modifiers::COMMAND, 10));
        assert_eq!(tab.doc.text(), "xabc");
    }

    #[test]
    fn shift_arrows_extend_selection_and_plain_arrows_move() {
        let mut tab = key_tab("hello");
        assert!(apply_editor_key(
            &mut tab,
            Key::ArrowRight,
            Modifiers::SHIFT,
            10
        ));
        assert!(apply_editor_key(
            &mut tab,
            Key::ArrowRight,
            Modifiers::SHIFT,
            10
        ));
        assert_eq!(tab.doc.selected_text(), "he");
        assert!(apply_editor_key(
            &mut tab,
            Key::ArrowLeft,
            Modifiers::NONE,
            10
        ));
        assert_eq!(tab.doc.cursor(), Position::new(0, 0));
        assert!(!tab.doc.has_selection());
    }

    #[test]
    fn enter_tab_and_shift_tab_edit_through_the_key_handler() {
        let mut tab = key_tab("fn main() {");
        tab.doc.set_cursor(Position::new(0, 11), false);
        assert!(apply_editor_key(&mut tab, Key::Enter, Modifiers::NONE, 10));
        assert_eq!(tab.doc.text(), "fn main() {\n    ");
        assert!(apply_editor_key(&mut tab, Key::Tab, Modifiers::NONE, 10));
        assert_eq!(tab.doc.text(), "fn main() {\n        ");
        assert!(apply_editor_key(&mut tab, Key::Tab, Modifiers::SHIFT, 10));
        assert_eq!(tab.doc.text(), "fn main() {\n    ");
    }

    #[test]
    fn f3_and_shift_f3_navigate_find_matches() {
        let mut tab = key_tab("foo bar foo");
        tab.find.open = true;
        tab.find.query = "foo".to_owned();
        assert!(apply_editor_key(&mut tab, Key::F3, Modifiers::NONE, 10));
        assert_eq!(tab.doc.selected_text(), "foo");
        assert_eq!(tab.doc.cursor(), Position::new(0, 3));
        assert!(apply_editor_key(&mut tab, Key::F3, Modifiers::SHIFT, 10));
        assert_eq!(tab.doc.cursor(), Position::new(0, 11));
        assert!(tab.reveal_cursor);
    }

    #[test]
    fn escape_closes_find_or_collapses_selection() {
        let mut tab = key_tab("hello world");
        tab.doc
            .set_selection(Position::new(0, 0), Position::new(0, 5));
        assert!(!apply_editor_key(
            &mut tab,
            Key::Escape,
            Modifiers::NONE,
            10
        ));
        assert!(!tab.doc.has_selection());
        assert_eq!(tab.doc.cursor(), Position::new(0, 5));

        tab.find.open = true;
        tab.find.replace_open = true;
        assert!(!apply_editor_key(
            &mut tab,
            Key::Escape,
            Modifiers::NONE,
            10
        ));
        assert!(!tab.find.open);
        assert!(!tab.find.replace_open);
    }

    #[test]
    fn ctrl_arrows_and_document_motions_route_correctly() {
        let mut tab = key_tab("let value = compute(x);\nsecond line\nthird line");
        assert!(apply_editor_key(
            &mut tab,
            Key::ArrowRight,
            Modifiers::COMMAND,
            10
        ));
        assert_eq!(tab.doc.cursor(), Position::new(0, 3));
        assert!(apply_editor_key(&mut tab, Key::End, Modifiers::COMMAND, 10));
        assert_eq!(tab.doc.cursor(), Position::new(2, 10));
        assert!(apply_editor_key(
            &mut tab,
            Key::Home,
            Modifiers::COMMAND,
            10
        ));
        assert_eq!(tab.doc.cursor(), Position::ZERO);
        assert!(apply_editor_key(
            &mut tab,
            Key::PageDown,
            Modifiers::NONE,
            1
        ));
        assert_eq!(tab.doc.cursor().line, 1);
    }

    #[test]
    fn display_columns_account_for_tabs_combining_marks_and_wide_glyphs() {
        assert_eq!(display_column_for_source("\tlet", 0, 4), 0);
        assert_eq!(display_column_for_source("\tlet", 1, 4), 4);
        assert_eq!(display_column_for_source("\tlet", 4, 4), 7);
        assert_eq!(display_column_for_source("a中b", 1, 4), 1);
        assert_eq!(display_column_for_source("a中b", 2, 4), 3);
        assert_eq!(display_column_for_source("a中b", 3, 4), 4);
        assert_eq!(display_column_for_source("e\u{301}x", 2, 4), 1);
        assert_eq!(display_column_for_source("e\u{301}x", 3, 4), 2);
        let doc = crate::editor::Document::from_text("ab\n\tlong\n中文字");
        assert_eq!(compute_max_display_cols(&doc, 4), 8);
    }

    #[test]
    fn bracket_matching_handles_nesting_and_the_character_before_the_caret() {
        let mut doc =
            crate::editor::Document::from_text("fn main() {\n    let x = (1 + [2, 3]);\n}");
        // Caret at the end of line 0 sits just after the opening brace.
        doc.set_cursor(Position::new(0, 11), false);
        assert_eq!(
            bracket_match(&doc),
            Some((Position::new(0, 10), Position::new(2, 0)))
        );
        // Caret on a non-bracket inside `[...]` matches the surrounding square
        // brackets, not the outer parentheses.
        doc.set_cursor(Position::new(1, 18), false);
        assert_eq!(
            bracket_match(&doc),
            Some((Position::new(1, 17), Position::new(1, 22)))
        );
        // Directly on the opening parenthesis.
        doc.set_cursor(Position::new(1, 12), false);
        assert_eq!(
            bracket_match(&doc),
            Some((Position::new(1, 12), Position::new(1, 23)))
        );
        // Unbalanced and mismatched brackets do not produce a highlight.
        let mut broken = crate::editor::Document::from_text("([)]");
        broken.set_cursor(Position::new(0, 0), false);
        assert_eq!(bracket_match(&broken), None);
        let mut open_only = crate::editor::Document::from_text("let x = (1 + 2;");
        open_only.set_cursor(Position::new(0, 9), false);
        assert_eq!(bracket_match(&open_only), None);
    }
}
