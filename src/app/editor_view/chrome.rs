//! Editor card chrome: the document tab strip, file header, in-card footer and
//! the card layout that composes header, code surface and footer.

use std::path::Path;

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, pos2, scroll_area::ScrollBarVisibility, vec2,
};

use crate::app::widgets;
use crate::app::{
    EDITOR_HEADER_HEIGHT, PANEL_RADIUS, SnowApp, StatusKind, TAB_STRIP_HEIGHT, displayable_path,
};
use crate::editor::LineEnding;
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, mono, sans, with_alpha};

use super::diagnostics::{choose_diagnostic_chip, diagnostic_chip_labels};
use super::display_column_for_source;

/// Gap between the header diagnostics chip and the metadata cluster to its
/// right.
const DIAGNOSTIC_CHIP_GAP: f32 = 10.0;
/// Horizontal padding around the diagnostics chip label (10px each side).
const DIAGNOSTIC_CHIP_PADDING: f32 = 20.0;
/// Alert icon glyph plus the gap before the label.
const DIAGNOSTIC_CHIP_ICON_EXTENT: f32 = 17.0;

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
                    .map(|path| displayable_path(path).display().to_string())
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
                                    medium(12.5)
                                } else {
                                    sans(12.5)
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

    pub(in crate::app) fn show_editor_card(&mut self, ui: &mut Ui, rect: Rect) {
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
                                .map(|parent| displayable_path(parent).display().to_string())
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
        // `(errors, warnings)` for the header problem chip. Read before the
        // header geometry so the chip can reserve space beside the metadata.
        let (errors, warnings) = self
            .tabs
            .get(index)
            .map(|tab| self.lsp.diagnostic_counts_for(tab))
            .unwrap_or((0, 0));

        let painter = ui.painter().with_clip_rect(rect);
        let mut disk_conflict_clicked = false;
        let mut diagnostics_clicked = false;
        let center_y = rect.center().y;
        let right_edge = rect.right() - 14.0;

        // Right cluster: console, find, encoding, indentation and line ending.
        let console_rect =
            Rect::from_center_size(pos2(right_edge - 43.0, center_y), vec2(26.0, 26.0));
        let find_rect = Rect::from_center_size(pos2(right_edge - 13.0, center_y), vec2(26.0, 26.0));
        let mut cursor_right = right_edge - 60.0;
        let utf8_galley =
            painter.layout_no_wrap("UTF-8".to_owned(), mono(10.0), palette.text_faint);
        let utf8_x = cursor_right - utf8_galley.size().x;
        cursor_right = utf8_x - 12.0;

        let ending_galley = painter.layout_no_wrap(
            line_ending.label().to_owned(),
            mono(10.0),
            palette.text_muted,
        );
        let ending_w = ending_galley.size().x + 18.0;
        let ending_rect = Rect::from_min_size(
            pos2(cursor_right - ending_w, center_y - 11.0),
            vec2(ending_w, 22.0),
        );
        cursor_right = ending_rect.left() - 4.0;

        let indent_galley =
            painter.layout_no_wrap(indent_label.clone(), mono(10.0), palette.text_muted);
        let indent_w = indent_galley.size().x + 18.0;
        let indent_rect = Rect::from_min_size(
            pos2(cursor_right - indent_w, center_y - 11.0),
            vec2(indent_w, 22.0),
        );
        let mut meta_left = indent_rect.left();

        // Diagnostics chip: a compact, clickable problem summary placed left of
        // the metadata cluster. It is tried full-size with the alert icon, then
        // without the icon, then shortened; when even the shortest form does not
        // fit, it is hidden and the header keeps its normal title/path layout.
        if let Some(labels) = diagnostic_chip_labels(errors, warnings) {
            let color = if errors > 0 {
                palette.rose
            } else {
                palette.amber
            };
            let full_galley = painter.layout_no_wrap(labels.full.clone(), sans(10.0), color);
            let short_galley = painter.layout_no_wrap(labels.short.clone(), sans(10.0), color);
            // Keep room for the language badge, a readable title and the gap
            // before the path.
            let left_reserve = rect.left() + 46.0 + 96.0;
            let available = (meta_left - DIAGNOSTIC_CHIP_GAP - left_reserve).max(0.0);
            if let Some(fit) = choose_diagnostic_chip(
                full_galley.size().x,
                short_galley.size().x,
                DIAGNOSTIC_CHIP_ICON_EXTENT,
                DIAGNOSTIC_CHIP_PADDING,
                available,
            ) {
                let label_galley = if fit.short { short_galley } else { full_galley };
                let width = label_galley.size().x
                    + DIAGNOSTIC_CHIP_PADDING
                    + if fit.icon {
                        DIAGNOSTIC_CHIP_ICON_EXTENT
                    } else {
                        0.0
                    };
                let chip_rect = Rect::from_min_size(
                    pos2(meta_left - DIAGNOSTIC_CHIP_GAP - width, center_y - 10.0),
                    vec2(width, 20.0),
                );
                meta_left = chip_rect.left();
                let response = ui
                    .interact(
                        chip_rect,
                        ui.make_persistent_id("editor-header-diagnostics"),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Go to next problem (F8) · click");
                let hovered = response.hovered();
                let fill = if response.is_pointer_button_down_on() {
                    with_alpha(color, 0.26)
                } else if hovered {
                    with_alpha(color, 0.20)
                } else {
                    with_alpha(color, 0.11)
                };
                painter.rect_filled(chip_rect, CornerRadius::same(5), fill);
                painter.rect_stroke(
                    chip_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, with_alpha(color, 0.38)),
                    StrokeKind::Inside,
                );
                let mut text_x = chip_rect.left() + 10.0;
                if fit.icon {
                    paint_icon(
                        &painter,
                        Rect::from_center_size(pos2(text_x + 6.0, center_y), Vec2::splat(12.0)),
                        Icon::Alert,
                        IconStyle::new(color).stroke(1.4),
                    );
                    text_x += DIAGNOSTIC_CHIP_ICON_EXTENT;
                }
                painter.galley(
                    pos2(text_x, center_y - label_galley.size().y / 2.0),
                    label_galley,
                    Color32::PLACEHOLDER,
                );
                if response.clicked() {
                    diagnostics_clicked = true;
                }
            }
        }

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
        } else if diagnostics_clicked {
            widgets::clear_text_focus(&ctx);
            self.lsp_step_diagnostic(true);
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
        let cursor_count = tab.doc.selections().count();
        if cursor_count > 1 || tab.doc.has_selection() {
            let count = tab.doc.selected_text().chars().count();
            let text = if cursor_count > 1 {
                format!("{cursor_count} cursors")
            } else if count == 1 {
                "1 character selected".to_owned()
            } else {
                format!("{count} characters selected")
            };
            let galley = painter.layout_no_wrap(text, mono(10.0), palette.text_faint);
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
                mono(10.0),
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
        let galley = painter.layout_no_wrap(position, mono(10.0), palette.text_muted);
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
        mono(10.0),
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
