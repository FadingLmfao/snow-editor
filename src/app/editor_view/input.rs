//! Editor input: the in-editor find/replace overlay and keyboard handling.
//!
//! The overlay paints its own floating widget, drives `FindState` refresh and
//! calls the `Tab` find/replace operations; `handle_editor_keyboard` translates
//! egui input events into document edits and cursor motions through
//! `apply_editor_key`.

use std::time::Instant;

use eframe::egui::{self, Color32, Event, Id, Key, Modifiers, Rect, Vec2, pos2, vec2};

use crate::app::widgets::{self, FIND_INPUT_ID, FIND_REPLACE_ID};
use crate::app::{SnowApp, StatusKind, Tab};
use crate::editor::Motion;
use crate::ui::icons::{Icon, IconStyle, paint_icon};

// -------------------------------------------------------------------------
// Find overlay
// -------------------------------------------------------------------------

impl SnowApp {
    pub(in crate::app) fn show_find_overlay(&mut self, ctx: &egui::Context) {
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
                self.push_toast(crate::app::ToastKind::Info, "No matches to replace.");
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

/// Apply this frame's copy/cut/paste/text/key events to `tab`, marking the
/// cursor for reveal when anything moved or edited.
pub(super) fn handle_editor_keyboard(ctx: &egui::Context, tab: &mut Tab, page_rows: usize) {
    let events = ctx.input(|input| input.events.clone());
    if events.is_empty() {
        return;
    }
    let mut moved_or_edited = false;
    for event in events {
        match event {
            Event::Copy => {
                if tab.doc.selections().any(|s| !s.is_empty()) {
                    ctx.copy_text(tab.doc.selected_text_all());
                }
            }
            Event::Cut => {
                if tab.doc.selections().any(|s| !s.is_empty()) {
                    ctx.copy_text(tab.doc.selected_text_all());
                    tab.doc.cut_selections();
                    moved_or_edited = true;
                }
            }
            Event::Paste(text) => {
                if !text.is_empty() {
                    tab.doc.paste_text(&text);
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
pub(super) fn apply_editor_key(
    tab: &mut Tab,
    key: Key,
    modifiers: Modifiers,
    page_rows: usize,
) -> bool {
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
