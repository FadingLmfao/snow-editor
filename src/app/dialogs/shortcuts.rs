//! Keyboard shortcuts sheet and rebinding capture flow.
//!
//! Rows show the effective shortcut label (settings override or default); clicking
//! a command row starts capture, the next key chord is validated against the
//! command catalogue, conflicts are reported, and successful bindings are saved
//! immediately through `SnowApp::persist_settings`. The shortcut table and the
//! sheet layout stay together so the displayed defaults are easy to audit.
//! Row context menus persist an empty override to remove all bindings for a
//! command, including alternate default chords.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, Id, Key, Rect, Sense, pos2, vec2,
};

use crate::app::commands::{self, CommandId};
use crate::app::widgets::{self, ButtonKind};
use crate::app::{ShortcutEditorState, SnowApp};
use crate::ui::icons::Icon;
use crate::ui::theme::{mono, sans};

use super::{Dialog, dialog_frame};

impl SnowApp {
    pub(super) fn show_shortcuts_dialog(&mut self, ctx: &egui::Context) {
        let palette = self.palette();
        type ShortcutRow = (&'static str, Option<CommandId>, &'static str);
        type ShortcutSection = (&'static str, &'static [ShortcutRow]);
        const COLUMNS: &[&[ShortcutSection]] = &[
            &[
                (
                    "General",
                    &[
                        ("Command palette", Some(CommandId::CommandPalette), ""),
                        ("Go to file", Some(CommandId::QuickOpen), ""),
                        ("Go to line", Some(CommandId::GoToLine), ""),
                        ("Go to symbol", Some(CommandId::GoToSymbol), ""),
                        ("Show files", Some(CommandId::ShowExplorer), ""),
                        ("Show Git", Some(CommandId::ShowGit), ""),
                        ("Show file diff", Some(CommandId::ShowDiff), ""),
                        ("Toggle sidebar", Some(CommandId::ToggleSidebar), ""),
                        ("Toggle theme", Some(CommandId::ToggleTheme), ""),
                        ("Open settings", Some(CommandId::OpenSettings), ""),
                    ],
                ),
                (
                    "File",
                    &[
                        ("New text file", Some(CommandId::NewTextFile), ""),
                        ("Open file", Some(CommandId::OpenFile), ""),
                        ("Open folder", Some(CommandId::OpenFolder), ""),
                        ("Save", Some(CommandId::Save), ""),
                        ("Save as", Some(CommandId::SaveAs), ""),
                        ("Save all", Some(CommandId::SaveAll), ""),
                        ("Close editor", Some(CommandId::CloseTab), ""),
                    ],
                ),
            ],
            &[
                (
                    "Editing",
                    &[
                        ("Undo / redo", None, "Ctrl+Z / Ctrl+Y"),
                        ("Select all", None, "Ctrl+A"),
                        ("Cut / copy / paste", None, "Ctrl+X / C / V"),
                        ("Find", Some(CommandId::Find), ""),
                        ("Replace", Some(CommandId::Replace), ""),
                        ("Search in folder", Some(CommandId::SearchInFiles), ""),
                        ("Next / previous match", None, "F3 / Shift+F3"),
                        (
                            "Toggle line comment",
                            Some(CommandId::ToggleLineComment),
                            "",
                        ),
                        ("Move line up", Some(CommandId::MoveLineUp), ""),
                        ("Move line down", Some(CommandId::MoveLineDown), ""),
                        ("Duplicate line", Some(CommandId::DuplicateLine), ""),
                        ("Indent / outdent", None, "Tab / Shift+Tab"),
                        ("New line with indent", None, "Enter"),
                        ("Auto-close brackets", None, "Type ( [ { \" '"),
                    ],
                ),
                (
                    "View",
                    &[
                        ("Font size", None, "Ctrl+= / Ctrl+- / Ctrl+0"),
                        ("Toggle output", Some(CommandId::ToggleOutput), ""),
                        ("Move by word", None, "Ctrl+← / →"),
                        ("Document start / end", None, "Ctrl+Home / End"),
                    ],
                ),
            ],
            &[
                (
                    "Run",
                    &[
                        ("Run default task", Some(CommandId::RunDefaultTask), ""),
                        ("Stop running task", Some(CommandId::StopTask), ""),
                        ("Open console", Some(CommandId::OpenConsole), ""),
                        ("Run workspace task", Some(CommandId::RunWorkspaceTask), ""),
                        ("Run Cargo check", Some(CommandId::RunCargoCheck), ""),
                        ("Run Cargo test", Some(CommandId::RunCargoTest), ""),
                        ("Run Cargo run", Some(CommandId::RunCargoRun), ""),
                        ("Run current file", Some(CommandId::RunCurrentFile), ""),
                    ],
                ),
                (
                    "Mouse",
                    &[
                        ("Place cursor", None, "Click"),
                        ("Add / remove cursor", None, "Alt+Click"),
                        ("Column selection", None, "Alt+Shift+Drag"),
                        ("Extend selection", None, "Shift+Click"),
                        ("Select word", None, "Double-click"),
                        ("Select line", None, "Triple-click"),
                        ("Select range", None, "Drag"),
                    ],
                ),
            ],
        ];
        let row_height = 20.0;
        let heading_height = 26.0;
        let group_gap = 4.0;
        let table_top = 70.0;
        let footer_height = 34.0;
        let column_height = |column: &[ShortcutSection]| -> f32 {
            column
                .iter()
                .map(|(_, rows)| heading_height + rows.len() as f32 * row_height + group_gap)
                .sum::<f32>()
        };
        let body_height = COLUMNS
            .iter()
            .map(|column| column_height(column))
            .fold(0.0_f32, f32::max);
        let width = (ctx.content_rect().width() - 40.0).clamp(720.0, 940.0);
        let height = table_top + body_height + footer_height;
        let capture = self.shortcut_editor.capture;
        let message = self.shortcut_editor.message.clone();
        let keybindings = self.settings.keybindings.clone();
        let has_overrides = !keybindings.is_empty();
        let mut close = false;
        let mut reset_clicked = false;
        let mut start_capture: Option<CommandId> = None;
        let mut remove_shortcut = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 26.0, rect.top() + 16.0),
                Align2::LEFT_TOP,
                "Keyboard shortcuts",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            painter.text(
                pos2(rect.left() + 26.0, rect.top() + 42.0),
                Align2::LEFT_TOP,
                "Click to rebind. Right-click to remove a shortcut. Changes are saved immediately.",
                sans(11.5),
                palette.text_muted,
            );
            let close_rect = Rect::from_center_size(
                pos2(rect.right() - 28.0, rect.top() + 28.0),
                vec2(28.0, 28.0),
            );
            if widgets::icon_button(
                ui,
                "shortcuts-close",
                close_rect,
                Icon::Close,
                false,
                Some("Close (Esc)"),
                palette,
            )
            .clicked()
            {
                close = true;
            }
            if has_overrides {
                let reset_rect = Rect::from_min_size(
                    pos2(
                        close_rect.left() - 10.0 - 92.0,
                        close_rect.center().y - 14.0,
                    ),
                    vec2(92.0, 28.0),
                );
                if widgets::button(
                    ui,
                    "shortcuts-reset",
                    reset_rect,
                    "Reset all",
                    None,
                    ButtonKind::Ghost,
                    palette,
                )
                .clicked()
                {
                    reset_clicked = true;
                }
            }
            let column_gap = 16.0;
            let column_width = (rect.width() - 52.0 - column_gap * 2.0) / 3.0;
            for (column_index, column) in COLUMNS.iter().enumerate() {
                let mut y = rect.top() + table_top;
                let x = rect.left() + 26.0 + column_index as f32 * (column_width + column_gap);
                let shortcut_right = x + column_width;
                for (heading, rows) in column.iter() {
                    let head = widgets::tracked_galley(
                        ui.ctx(),
                        heading,
                        crate::ui::theme::medium(9.0),
                        palette.accent,
                        1.2,
                    );
                    painter.galley(pos2(x, y + 4.0), head, Color32::PLACEHOLDER);
                    y += heading_height;
                    for (label, command, fixed) in rows.iter() {
                        let hover_rect = Rect::from_min_size(
                            pos2(x - 4.0, y - 1.0),
                            vec2(column_width + 8.0, row_height),
                        );
                        let key_text = match command {
                            Some(id) => {
                                if capture == Some(*id) {
                                    "Press keys…".to_owned()
                                } else {
                                    let effective =
                                        commands::effective_shortcut_label(*id, &keybindings);
                                    if effective.is_empty() {
                                        "Unbound".to_owned()
                                    } else {
                                        effective
                                    }
                                }
                            }
                            None => (*fixed).to_owned(),
                        };
                        let mut hovered = false;
                        if let Some(id) = command {
                            let response = ui
                                .interact(
                                    hover_rect,
                                    Id::new(("shortcut-row", id.config_key())),
                                    Sense::click(),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Click to rebind. Right-click to remove shortcut.");
                            response.context_menu(|ui| {
                                let bound = !commands::effective_shortcut_label(*id, &keybindings)
                                    .is_empty();
                                if ui
                                    .add_enabled(bound, egui::Button::new("Remove shortcut"))
                                    .clicked()
                                {
                                    remove_shortcut = Some(*id);
                                    ui.close();
                                }
                            });
                            hovered = response.hovered();
                            if response.clicked() {
                                start_capture = Some(*id);
                            }
                            if hovered || capture == Some(*id) {
                                ui.painter().rect_filled(
                                    hover_rect,
                                    CornerRadius::same(5),
                                    if capture == Some(*id) {
                                        palette.accent_soft
                                    } else {
                                        palette.hover
                                    },
                                );
                            }
                        }
                        let key_color = if capture == *command {
                            palette.accent
                        } else {
                            palette.text_faint
                        };
                        let key_galley = painter.layout_no_wrap(key_text, mono(9.5), key_color);
                        let key_w = key_galley.size().x;
                        let label_max = (shortcut_right - key_w - 10.0 - x).max(40.0);
                        let label_galley = widgets::truncated_galley(
                            ui.ctx(),
                            label,
                            sans(11.0),
                            if hovered {
                                palette.text
                            } else {
                                palette.text_muted
                            },
                            label_max,
                        );
                        painter.galley(
                            pos2(x, y + row_height / 2.0 - label_galley.size().y / 2.0),
                            label_galley,
                            Color32::PLACEHOLDER,
                        );
                        painter.galley(
                            pos2(
                                shortcut_right - key_w,
                                y + row_height / 2.0 - key_galley.size().y / 2.0,
                            ),
                            key_galley,
                            Color32::PLACEHOLDER,
                        );
                        y += row_height;
                    }
                    y += group_gap;
                }
            }
            let footer = if let Some(id) = capture {
                format!(
                    "Press keys for “{}”  ·  Esc cancels",
                    commands::command_label(id)
                )
            } else if let Some(status) = &message {
                status.clone()
            } else {
                "Click any shortcut to rebind it  ·  Esc closes this sheet".to_owned()
            };
            let footer_color = if capture.is_some() {
                palette.accent
            } else if message.is_some() {
                palette.text
            } else {
                palette.text_faint
            };
            painter.text(
                pos2(rect.center().x, rect.bottom() - footer_height / 2.0),
                Align2::CENTER_CENTER,
                footer,
                sans(10.5),
                footer_color,
            );
        });

        if let Some(command) = remove_shortcut {
            self.settings
                .keybindings
                .insert(command.config_key().to_owned(), String::new());
            self.persist_settings();
            self.shortcut_editor = ShortcutEditorState {
                capture: None,
                message: Some(format!(
                    "Shortcut removed for {}.",
                    commands::command_label(command)
                )),
            };
            self.dialog = Some(Dialog::Shortcuts);
            return;
        }
        if reset_clicked {
            self.settings.keybindings.clear();
            self.persist_settings();
            self.shortcut_editor = ShortcutEditorState {
                capture: None,
                message: Some("Shortcuts reset to defaults.".to_owned()),
            };
            self.dialog = Some(Dialog::Shortcuts);
            return;
        }
        if let Some(command) = start_capture {
            self.shortcut_editor.capture = Some(command);
            self.shortcut_editor.message = None;
            self.dialog = Some(Dialog::Shortcuts);
            return;
        }
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if let Some(command) = self.shortcut_editor.capture {
            if outside || close || escape {
                self.shortcut_editor.capture = None;
                self.shortcut_editor.message = Some("Rebind cancelled.".to_owned());
                self.dialog = Some(Dialog::Shortcuts);
                return;
            }
            let captured = ctx.input(|input| {
                input.events.iter().find_map(|event| {
                    if let Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                    {
                        Some((*key, *modifiers))
                    } else {
                        None
                    }
                })
            });
            if let Some((key, modifiers)) = captured {
                if let Some(chord) = commands::chord_from_key(key, modifiers) {
                    if let Some(conflict) =
                        commands::shortcut_conflict(&self.settings.keybindings, command, &chord)
                    {
                        self.shortcut_editor.capture = None;
                        self.shortcut_editor.message =
                            Some(format!("{chord} is already used by {conflict}."));
                    } else {
                        self.settings
                            .keybindings
                            .insert(command.config_key().to_owned(), chord.clone());
                        self.persist_settings();
                        self.shortcut_editor.capture = None;
                        self.shortcut_editor.message = Some(format!(
                            "{} is now {chord}.",
                            commands::command_label(command)
                        ));
                    }
                } else {
                    self.shortcut_editor.capture = None;
                    self.shortcut_editor.message =
                        Some("That key cannot be used for a shortcut.".to_owned());
                }
            }
            self.dialog = Some(Dialog::Shortcuts);
            return;
        }
        if outside || escape || close {
            self.dismiss_dialog(ctx);
        } else {
            self.dialog = Some(Dialog::Shortcuts);
        }
    }
}
