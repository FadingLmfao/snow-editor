//! Command palette overlay: layout, row rendering and keyboard navigation.
//!
//! `show_palette_overlay` temporarily takes `PaletteState` out of `SnowApp`,
//! refreshes its entries, paints the list and then either restores the state or
//! executes the chosen command/file/symbol/task. Keys are read directly from
//! `ctx.input` because the single-line `TextEdit` does not consume arrow keys
//! while the palette owns input; nothing else should handle keys while it is open.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Key, Margin, Rect, Sense,
    Stroke, StrokeKind, TextEdit, Vec2, pos2, vec2,
};

use crate::app::commands::{self, CommandId};
use crate::app::widgets::{self, PALETTE_INPUT_ID};
use crate::app::{SnowApp, TITLEBAR_HEIGHT};
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{mono, sans};

use super::entries::{PaletteEntry, command_icon, highlighted_label_job};
use super::state::PaletteMode;

impl SnowApp {
    pub(in crate::app) fn show_palette_overlay(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.palette_overlay.take() else {
            return;
        };
        let palette = self.palette();
        let keybindings = self.settings.keybindings.clone();
        state.refresh(
            self.workspace.as_ref(),
            &self.tabs,
            self.active_tab,
            self.workspace_generation,
            &self.task_config,
        );
        let screen = ctx.content_rect();
        let width = 660.0_f32.min(screen.width() - 32.0);
        let visible_capacity = ((screen.height() - (TITLEBAR_HEIGHT + 48.0) - 88.0 - 28.0) / 36.0)
            .floor()
            .clamp(4.0, 10.0) as usize;
        let rows_shown = if state.entries.is_empty() {
            1
        } else {
            state.entries.len().min(visible_capacity)
        };
        let height = 54.0 + rows_shown as f32 * 36.0 + 34.0;
        let top = (TITLEBAR_HEIGHT + 48.0)
            .min(screen.bottom() - height - 14.0)
            .max(screen.top() + 10.0);
        let pos = pos2(screen.center().x - width / 2.0, top);
        let rect = Rect::from_min_size(pos, vec2(width, height));
        let effective_mode = state.effective_mode();

        let mut close = false;
        let mut chosen: Option<usize> = None;
        // Dimmed, click-catching backdrop.
        egui::Area::new(Id::new("snow-palette-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let response =
                    ui.interact(screen, Id::new("snow-palette-backdrop-hit"), Sense::click());
                ui.painter().rect_filled(screen, 0, palette.backdrop);
                let pointer_outside = ui.input(|input| {
                    input
                        .pointer
                        .interact_pos()
                        .is_none_or(|pointer| !rect.contains(pointer))
                });
                if response.clicked() && pointer_outside {
                    close = true;
                }
            });

        egui::Area::new(Id::new("snow-palette"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                widgets::paint_shadow(ui, rect, 12, palette);
                widgets::paint_surface(ui, rect, 12, palette.overlay, palette.border_strong);
                let painter = ui.painter().with_clip_rect(rect);

                // Input row.
                let header_rect = Rect::from_min_size(pos, vec2(width, 54.0));
                paint_icon(
                    &painter,
                    Rect::from_center_size(
                        pos2(header_rect.left() + 24.0, header_rect.center().y),
                        Vec2::splat(17.0),
                    ),
                    match effective_mode {
                        PaletteMode::Commands => Icon::Snowflake,
                        PaletteMode::Files => Icon::Search,
                        PaletteMode::Symbols => Icon::Symbol,
                        PaletteMode::Tasks => Icon::Play,
                    },
                    IconStyle::new(palette.accent).stroke(1.5),
                );
                painter.line_segment(
                    [
                        pos2(rect.left() + 1.0, header_rect.bottom()),
                        pos2(rect.right() - 1.0, header_rect.bottom()),
                    ],
                    Stroke::new(1.0, palette.border),
                );
                let input_rect = Rect::from_min_max(
                    pos2(header_rect.left() + 46.0, header_rect.top() + 2.0),
                    pos2(header_rect.right() - 14.0, header_rect.bottom() - 2.0),
                );
                let hint = match effective_mode {
                    PaletteMode::Commands => "Type a command…",
                    PaletteMode::Files => "Search files by name…",
                    PaletteMode::Symbols => "Jump to a symbol in this file…",
                    PaletteMode::Tasks => "Run a workspace task…",
                };
                let hint_text = egui::RichText::new(hint)
                    .font(sans(15.0))
                    .color(palette.text_faint);
                let input_id = Id::new(PALETTE_INPUT_ID);
                let response = ui.put(
                    input_rect,
                    TextEdit::singleline(&mut state.query)
                        .id(input_id)
                        .frame(Frame::NONE)
                        .margin(Margin::ZERO)
                        .font(sans(15.0))
                        .text_color(palette.text)
                        .hint_text(hint_text)
                        .desired_width(input_rect.width())
                        .vertical_align(Align::Center),
                );
                if state.needs_focus {
                    response.request_focus();
                    state.needs_focus = false;
                }
                if response.changed() {
                    state.refresh(
                        self.workspace.as_ref(),
                        &self.tabs,
                        self.active_tab,
                        self.workspace_generation,
                        &self.task_config,
                    );
                }

                // Rows window.
                let rows_top = header_rect.bottom();
                let content_rows = state.entries.len().min(visible_capacity);
                let window_start = if content_rows == 0 || state.selected < content_rows {
                    0
                } else {
                    (state.selected + 1 - content_rows).min(state.entries.len() - content_rows)
                };
                let mut hovered_index: Option<usize> = None;
                if state.entries.is_empty() {
                    let message: String = match state.effective_mode() {
                        PaletteMode::Files => {
                            if self.workspace.is_none() {
                                "Open a folder to search files.".to_owned()
                            } else if state.query.trim().is_empty() {
                                "Start typing to find a file.".to_owned()
                            } else {
                                "No files match that search.".to_owned()
                            }
                        }
                        PaletteMode::Commands => "No commands match that search.".to_owned(),
                        PaletteMode::Symbols => {
                            if self.active_tab.is_none() {
                                "Open a file to jump to a symbol.".to_owned()
                            } else if state.query.trim().is_empty() {
                                "This file type has no symbols to list.".to_owned()
                            } else {
                                "No symbols match that search.".to_owned()
                            }
                        }
                        PaletteMode::Tasks => {
                            if self.workspace.is_none() {
                                "Open a folder to load tasks.json.".to_owned()
                            } else if let Some(error) = &self.task_config.error {
                                error.clone()
                            } else if state.query.trim().is_empty() {
                                "No tasks configured. Add tasks.json to the workspace root."
                                    .to_owned()
                            } else {
                                format!("No tasks match \"{}\".", state.query.trim())
                            }
                        }
                    };
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(rect.left() + 38.0, rows_top + 28.0),
                            Vec2::splat(15.0),
                        ),
                        Icon::Info,
                        IconStyle::new(palette.text_faint).stroke(1.4),
                    );
                    painter.text(
                        pos2(rect.left() + 58.0, rows_top + 28.0),
                        Align2::LEFT_CENTER,
                        message,
                        sans(12.5),
                        palette.text_muted,
                    );
                } else {
                    for row_offset in 0..content_rows {
                        let entry_index = window_start + row_offset;
                        let Some(entry) = state.entries.get(entry_index) else {
                            break;
                        };
                        let row_rect = Rect::from_min_size(
                            pos2(rect.left() + 8.0, rows_top + 4.0 + row_offset as f32 * 36.0),
                            vec2(rect.width() - 16.0, 34.0),
                        );
                        let response = ui.interact(
                            row_rect,
                            Id::new(("snow-palette-row", entry_index)),
                            Sense::click(),
                        );
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        if response.hovered() {
                            hovered_index = Some(entry_index);
                        }
                        let selected = state.selected == entry_index;
                        let painter = ui.painter().with_clip_rect(row_rect);
                        if selected {
                            painter.rect_filled(
                                row_rect,
                                CornerRadius::same(7),
                                palette.accent_soft,
                            );
                            painter.rect_filled(
                                Rect::from_min_size(row_rect.min, vec2(2.0, row_rect.height())),
                                CornerRadius::same(1),
                                palette.accent,
                            );
                        } else if response.hovered() {
                            painter.rect_filled(row_rect, CornerRadius::same(7), palette.hover);
                        }
                        let icon_center = pos2(row_rect.left() + 24.0, row_rect.center().y);
                        match entry {
                            PaletteEntry::Command {
                                definition,
                                indices,
                                ..
                            } => {
                                let icon_box =
                                    Rect::from_center_size(icon_center, vec2(26.0, 26.0));
                                painter.rect_filled(
                                    icon_box,
                                    CornerRadius::same(6),
                                    if selected {
                                        palette.overlay
                                    } else {
                                        palette.raised
                                    },
                                );
                                paint_icon(
                                    &painter,
                                    Rect::from_center_size(icon_center, Vec2::splat(15.0)),
                                    command_icon(definition),
                                    IconStyle::new(if selected {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    })
                                    .stroke(1.45),
                                );
                                let shortcut_label =
                                    commands::effective_shortcut_label(definition.id, &keybindings);
                                let shortcut_width = if shortcut_label.is_empty() {
                                    0.0
                                } else {
                                    let galley = painter.layout_no_wrap(
                                        shortcut_label.clone(),
                                        mono(9.5),
                                        palette.text_muted,
                                    );
                                    galley.size().x + 14.0
                                };
                                let category_galley = painter.layout_no_wrap(
                                    definition.category.to_owned(),
                                    sans(10.0),
                                    palette.text_faint,
                                );
                                let right_limit = row_rect.right() - 12.0;
                                let shortcut_left = right_limit - shortcut_width;
                                if !shortcut_label.is_empty() {
                                    let key_rect = Rect::from_min_size(
                                        pos2(shortcut_left, row_rect.center().y - 9.0),
                                        vec2(shortcut_width, 18.0),
                                    );
                                    painter.rect_filled(
                                        key_rect,
                                        CornerRadius::same(4),
                                        palette.raised,
                                    );
                                    painter.rect_stroke(
                                        key_rect,
                                        CornerRadius::same(4),
                                        Stroke::new(1.0, palette.border),
                                        StrokeKind::Inside,
                                    );
                                    let key_galley = painter.layout_no_wrap(
                                        shortcut_label,
                                        mono(9.5),
                                        palette.text_muted,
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
                                let category_left =
                                    right_limit - shortcut_width - 12.0 - category_galley.size().x;
                                painter.galley(
                                    pos2(
                                        category_left,
                                        row_rect.center().y - category_galley.size().y / 2.0,
                                    ),
                                    category_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let label_x = row_rect.left() + 46.0;
                                let label_max = (category_left - 12.0 - label_x).max(40.0);
                                let job = highlighted_label_job(
                                    definition.label,
                                    indices,
                                    palette.text,
                                    palette.accent,
                                    0,
                                    palette.text_faint,
                                    sans(13.0),
                                    label_max,
                                );
                                let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
                                painter.galley(
                                    pos2(label_x, row_rect.center().y - galley.size().y / 2.0),
                                    galley,
                                    Color32::PLACEHOLDER,
                                );
                            }
                            PaletteEntry::File {
                                display, indices, ..
                            } => {
                                widgets::paint_file_badge(
                                    &painter,
                                    Rect::from_center_size(icon_center, Vec2::splat(18.0)),
                                    Language::from_path(Path::new(display.as_str())),
                                    palette,
                                );
                                let label_x = row_rect.left() + 46.0;
                                let label_max = (row_rect.right() - 18.0 - label_x).max(40.0);
                                let name_start = display.rfind('/').map_or(0, |index| index + 1);
                                let job = highlighted_label_job(
                                    display,
                                    indices,
                                    palette.text,
                                    palette.accent,
                                    name_start,
                                    palette.text_faint,
                                    mono(12.5),
                                    label_max,
                                );
                                let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
                                painter.galley(
                                    pos2(label_x, row_rect.center().y - galley.size().y / 2.0),
                                    galley,
                                    Color32::PLACEHOLDER,
                                );
                            }
                            PaletteEntry::Symbol {
                                name,
                                kind,
                                line,
                                indices,
                                ..
                            } => {
                                let icon_box =
                                    Rect::from_center_size(icon_center, vec2(26.0, 26.0));
                                painter.rect_filled(
                                    icon_box,
                                    CornerRadius::same(6),
                                    if selected {
                                        palette.overlay
                                    } else {
                                        palette.raised
                                    },
                                );
                                paint_icon(
                                    &painter,
                                    Rect::from_center_size(icon_center, Vec2::splat(15.0)),
                                    Icon::Symbol,
                                    IconStyle::new(if selected {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    })
                                    .stroke(1.45),
                                );
                                let line_text = format!("Ln {}", line + 1);
                                let line_galley = painter.layout_no_wrap(
                                    line_text,
                                    mono(9.5),
                                    palette.text_faint,
                                );
                                let kind_galley = painter.layout_no_wrap(
                                    kind.label().to_owned(),
                                    mono(9.5),
                                    if selected {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    },
                                );
                                let line_x = row_rect.right() - 14.0 - line_galley.size().x;
                                let kind_x = line_x - 14.0 - kind_galley.size().x;
                                painter.galley(
                                    pos2(kind_x, row_rect.center().y - kind_galley.size().y / 2.0),
                                    kind_galley,
                                    Color32::PLACEHOLDER,
                                );
                                painter.galley(
                                    pos2(line_x, row_rect.center().y - line_galley.size().y / 2.0),
                                    line_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let label_x = row_rect.left() + 46.0;
                                let label_max = (kind_x - 14.0 - label_x).max(40.0);
                                let job = highlighted_label_job(
                                    name,
                                    indices,
                                    palette.text,
                                    palette.accent,
                                    0,
                                    palette.text_faint,
                                    sans(13.0),
                                    label_max,
                                );
                                let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
                                painter.galley(
                                    pos2(label_x, row_rect.center().y - galley.size().y / 2.0),
                                    galley,
                                    Color32::PLACEHOLDER,
                                );
                            }
                            PaletteEntry::Task {
                                label,
                                command,
                                indices,
                                ..
                            } => {
                                let icon_box =
                                    Rect::from_center_size(icon_center, vec2(26.0, 26.0));
                                painter.rect_filled(
                                    icon_box,
                                    CornerRadius::same(6),
                                    if selected {
                                        palette.overlay
                                    } else {
                                        palette.raised
                                    },
                                );
                                paint_icon(
                                    &painter,
                                    Rect::from_center_size(icon_center, Vec2::splat(15.0)),
                                    Icon::Play,
                                    IconStyle::new(if selected {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    })
                                    .stroke(1.45),
                                );
                                let command_galley = widgets::truncated_galley(
                                    ui.ctx(),
                                    command,
                                    mono(10.0),
                                    palette.text_faint,
                                    230.0,
                                );
                                let command_x = row_rect.right() - 14.0 - command_galley.size().x;
                                painter.galley(
                                    pos2(
                                        command_x,
                                        row_rect.center().y - command_galley.size().y / 2.0,
                                    ),
                                    command_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let label_x = row_rect.left() + 46.0;
                                let label_max = (command_x - 14.0 - label_x).max(40.0);
                                let job = highlighted_label_job(
                                    label,
                                    indices,
                                    palette.text,
                                    palette.accent,
                                    0,
                                    palette.text_faint,
                                    sans(13.0),
                                    label_max,
                                );
                                let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
                                painter.galley(
                                    pos2(label_x, row_rect.center().y - galley.size().y / 2.0),
                                    galley,
                                    Color32::PLACEHOLDER,
                                );
                            }
                        }
                        if response.clicked() {
                            chosen = Some(entry_index);
                        }
                    }
                }
                if let Some(index) = hovered_index {
                    state.selected = index;
                }

                // Footer.
                let footer_rect = Rect::from_min_size(
                    pos2(rect.left(), rect.bottom() - 34.0),
                    vec2(rect.width(), 34.0),
                );
                painter.line_segment(
                    [
                        pos2(footer_rect.left() + 1.0, footer_rect.top()),
                        pos2(footer_rect.right() - 1.0, footer_rect.top()),
                    ],
                    Stroke::new(1.0, palette.border),
                );
                let mode_label = match state.effective_mode() {
                    PaletteMode::Commands => "COMMAND PALETTE",
                    PaletteMode::Files => "GO TO FILE",
                    PaletteMode::Symbols => "GO TO SYMBOL",
                    PaletteMode::Tasks => "RUN WORKSPACE TASK",
                };
                let tracked = widgets::tracked_galley(
                    ui.ctx(),
                    mode_label,
                    crate::ui::theme::medium(9.0),
                    palette.text_faint,
                    1.25,
                );
                painter.galley(
                    pos2(
                        rect.left() + 18.0,
                        footer_rect.center().y - tracked.size().y / 2.0,
                    ),
                    tracked,
                    Color32::PLACEHOLDER,
                );
                let hints = "↑↓ navigate   ↵ open   esc close";
                let hints_galley =
                    painter.layout_no_wrap(hints.to_owned(), sans(10.0), palette.text_faint);
                painter.galley(
                    pos2(
                        rect.right() - 18.0 - hints_galley.size().x,
                        footer_rect.center().y - hints_galley.size().y / 2.0,
                    ),
                    hints_galley,
                    Color32::PLACEHOLDER,
                );
            });

        // Keys are read directly: while the palette is open nothing else owns
        // navigation, and single-line TextEdit does not consume arrow keys.
        let (key_escape, key_down, key_up, key_enter) = ctx.input(|input| {
            (
                input.key_pressed(Key::Escape),
                input.key_pressed(Key::ArrowDown),
                input.key_pressed(Key::ArrowUp),
                input.key_pressed(Key::Enter) && !input.modifiers.shift,
            )
        });
        if key_escape {
            close = true;
        }
        if !state.entries.is_empty() {
            if key_down {
                state.selected = (state.selected + 1) % state.entries.len();
            }
            if key_up {
                state.selected = (state.selected + state.entries.len() - 1) % state.entries.len();
            }
            if key_enter {
                chosen = Some(state.selected);
            }
        }

        if let Some(index) = chosen {
            let action = match state.entries.get(index) {
                Some(PaletteEntry::Command { definition, .. }) => {
                    Some(PaletteChoice::Command(definition.id))
                }
                Some(PaletteEntry::File { path, .. }) => Some(PaletteChoice::File(path.clone())),
                Some(PaletteEntry::Symbol { line, column, .. }) => {
                    Some(PaletteChoice::Symbol(*line, *column))
                }
                Some(PaletteEntry::Task { index, .. }) => Some(PaletteChoice::Task(*index)),
                None => None,
            };
            self.palette_overlay = None;
            widgets::clear_text_focus(ctx);
            match action {
                Some(PaletteChoice::Command(id)) => self.execute_command(id, ctx),
                Some(PaletteChoice::File(path)) => {
                    self.open_file(&path);
                    self.suppress_editor_input = true;
                }
                Some(PaletteChoice::Symbol(line, column)) => {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.doc
                            .set_cursor(crate::editor::Position::new(line, column), false);
                        tab.reveal_cursor = true;
                        tab.blink_reset = std::time::Instant::now();
                    }
                    self.suppress_editor_input = true;
                }
                Some(PaletteChoice::Task(index)) => {
                    self.run_workspace_task(index);
                    self.suppress_editor_input = true;
                }
                None => {}
            }
        } else if close {
            self.palette_overlay = None;
            widgets::clear_text_focus(ctx);
        } else {
            self.suppress_editor_input = true;
            self.palette_overlay = Some(state);
        }
    }
}

enum PaletteChoice {
    Command(CommandId),
    File(PathBuf),
    Symbol(usize, usize),
    Task(usize),
}
