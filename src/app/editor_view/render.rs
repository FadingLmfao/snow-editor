//! Virtualized rendering of the editor code surface.
//!
//! `render_editor` lays out and paints only the lines intersecting the viewport,
//! so per-frame work is proportional to visible rows rather than file size.
//! This module owns the editor layout/render loop and the syntax-highlighted
//! galley used to paint code; display geometry and hit testing live in
//! `super::geometry`, keyboard handling in `super::input`, and card chrome
//! (tab strip, header, footer) in `super::chrome`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Color32, CursorIcon, Id, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2,
    scroll_area::ScrollBarVisibility, vec2,
};

use crate::app::lsp::{DefinitionClick, DiagnosticSpan, HoverTarget, LspState};
use crate::app::widgets;
use crate::app::{BracketCache, SnowApp, Tab};
use crate::editor::Position;
use crate::syntax::TokenKind;
use crate::ui::theme::{Palette, syntax_color, with_alpha};

use super::diagnostics::{line_diagnostics, severity_color, worst_severity};
use super::geometry::{
    EditorLayout, HitTest, bracket_match, editor_layout, expand_tabs, hit_test, line_selection,
    word_bounds, x_for_source_col, x_in_galley,
};
use super::input::handle_editor_keyboard;

impl SnowApp {
    pub(in crate::app) fn show_editor_region(&mut self, ui: &mut Ui, rect: Rect) {
        self.editor_rect = rect;
        let palette = self.palette();
        ui.painter().rect_filled(rect, 0, palette.editor);
        // The render pass republishes the LSP editor anchors every frame; a tab
        // switch or an empty editor leaves them cleared rather than stale.
        self.lsp.caret_rect = None;
        self.lsp.hover_target = None;
        self.lsp.definition_click = None;
        let Some(index) = self.active_tab else {
            self.show_empty_main(ui, rect);
            return;
        };
        let keyboard_enabled = self.palette_overlay.is_none()
            && self.dialog.is_none()
            && self.context_menu.is_none()
            && self.diff_view.is_none()
            && !self.suppress_editor_input
            && !ui.memory(|memory| memory.has_focus(Id::new(crate::app::output::CONSOLE_INPUT_ID)));
        let mouse_enabled = self.palette_overlay.is_none()
            && self.dialog.is_none()
            && self.context_menu.is_none()
            && self.diff_view.is_none();
        let tab_width = self.settings.tab_width;
        let font_size = self.settings.font_size;
        // Borrow the tab and the LSP state separately so the render pass can
        // read diagnostics and publish anchors without borrowing all of `self`.
        let Self { tabs, lsp, .. } = self;
        let Some(tab) = tabs.get_mut(index) else {
            return;
        };
        let diagnostics = lsp.diagnostic_spans_for(tab);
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
                &diagnostics,
                lsp,
            );
        });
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
    diagnostics: &[DiagnosticSpan],
    lsp: &mut LspState,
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
                // Publish the text position under the pointer for the LSP
                // controller's hover dwell timer. Only resting pointers over
                // text count: not the gutter, the row padding or a drag.
                // Popup cards live on a higher layer, so `hovered` is already
                // false while the pointer is over a card.
                let pointer_down = ui.input(|input| input.pointer.any_down());
                if response.hovered()
                    && !response.dragged()
                    && !pointer_down
                    && let Some(pointer) = response.hover_pos()
                {
                    let hover_hit = hit_test(ui, tab, &layout, origin, pointer);
                    if hit_is_over_text(&hover_hit, pointer, origin, &layout, total_lines) {
                        lsp.hover_target = Some(HoverTarget {
                            tab_id: tab.id,
                            position: hover_hit.position,
                            pointer,
                        });
                    }
                }
                let shift = ui.input(|input| input.modifiers.shift);
                let command_click = ui.input(|input| {
                    let modifiers = input.modifiers;
                    (modifiers.command || modifiers.ctrl) && !modifiers.alt
                });
                let pointer = response
                    .interact_pointer_pos()
                    .or_else(|| ui.input(|input| input.pointer.latest_pos()));
                if let Some(pointer) = pointer {
                    let hit = hit_test(ui, tab, &layout, origin, pointer);
                    let mut used_pointer = false;
                    let alt = ui.input(|input| input.modifiers.alt);
                    if alt && shift && (response.drag_started() || response.dragged()) {
                        let anchor = ui
                            .input(|input| input.pointer.press_origin())
                            .map(|pointer| hit_test(ui, tab, &layout, origin, pointer).position)
                            .unwrap_or(hit.position);
                        tab.doc
                            .select_columns(anchor, hit.position, layout.tab_width);
                        used_pointer = true;
                    } else if alt && response.clicked() && !hit.in_gutter {
                        tab.doc.toggle_cursor(hit.position);
                        used_pointer = true;
                    } else if command_click
                        && response.clicked()
                        && hit_is_over_text(&hit, pointer, origin, &layout, total_lines)
                    {
                        // Ctrl/Cmd+click asks for go-to-definition; the cursor
                        // and selection stay exactly where they were.
                        lsp.definition_click = Some(DefinitionClick {
                            tab_id: tab.id,
                            position: hit.position,
                        });
                        used_pointer = true;
                    } else if response.triple_clicked() {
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
            let selections: Vec<_> = tab.doc.selections().collect();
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
                // Publish the caret's screen rectangle for completion anchoring,
                // independent of blink state and selection.
                if line == active_line {
                    let caret_x = x_in_galley(
                        &galley,
                        line_text,
                        cursor_position.column,
                        &display,
                        layout.tab_width,
                    );
                    lsp.caret_rect = Some(Rect::from_min_size(
                        pos2(origin.x + layout.text_x + caret_x, row_top),
                        vec2(layout.char_width.max(2.0), layout.row_height),
                    ));
                }
                let diagnostic_marks = if diagnostics.is_empty() {
                    Vec::new()
                } else {
                    line_diagnostics(diagnostics, line, line_text.chars().count())
                };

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
                // A small severity dot left of the line number marks the worst
                // diagnostic touching this row without shifting the text.
                if let Some(worst) = worst_severity(&diagnostic_marks) {
                    gutter_painter.circle_filled(
                        pos2(viewport_left + 11.0, row_top + layout.row_height / 2.0),
                        2.5,
                        severity_color(palette, worst),
                    );
                }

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
                for selection in &selections {
                    let (selection_start, selection_end) = selection.ordered();
                    if selection.is_empty()
                        || line < selection_start.line
                        || line > selection_end.line
                    {
                        continue;
                    }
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

                // Inline diagnostics: a wavy underline just above the row
                // bottom. Marks arrive least-severe first, so overlapping spans
                // leave the most severe colour on top; zero-width spans become
                // a short mark at the diagnostic position.
                for mark in &diagnostic_marks {
                    let x0 = x_in_galley(
                        &galley,
                        line_text,
                        mark.start_col,
                        &display,
                        layout.tab_width,
                    );
                    let mut x1 =
                        x_in_galley(&galley, line_text, mark.end_col, &display, layout.tab_width);
                    if mark.end_col <= mark.start_col || x1 <= x0 + 0.5 {
                        x1 = x0 + (layout.char_width * 0.7).max(5.0);
                    }
                    paint_diagnostic_squiggle(
                        &text_painter,
                        origin.x + layout.text_x + x0,
                        origin.x + layout.text_x + x1,
                        row_top + layout.row_height - 2.5,
                        severity_color(palette, mark.severity),
                    );
                }

                // Caret.
                if selections
                    .iter()
                    .any(|s| s.is_empty() && s.head.line == line)
                {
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
                        for cursor in selections
                            .iter()
                            .filter(|s| s.is_empty())
                            .map(|s| s.head)
                            .filter(|p| p.line == line)
                        {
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
            }
        });
    let _ = scroll;
}

// -------------------------------------------------------------------------
// Syntax-coloured galley
// -------------------------------------------------------------------------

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

// -------------------------------------------------------------------------
// LSP helpers
// -------------------------------------------------------------------------

/// Whether a hit test landed on actual text cells rather than the gutter, the
/// gap before the first character or the empty space below the last line.
fn hit_is_over_text(
    hit: &HitTest,
    pointer: Pos2,
    origin: Pos2,
    layout: &EditorLayout,
    total_lines: usize,
) -> bool {
    !hit.in_gutter
        && pointer.x >= origin.x + layout.text_x
        && pointer.y >= origin.y + layout.top_pad
        && pointer.y < origin.y + layout.top_pad + total_lines as f32 * layout.row_height
}

/// Paint a small wavy underline for a diagnostic span.
///
/// The wave phase is derived from the absolute x coordinate, so overlapping
/// spans produce the same wave at the same screen x and the more severe colour
/// (painted later) covers the others cleanly.
fn paint_diagnostic_squiggle(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    let width = x1 - x0;
    if width < 0.75 {
        return;
    }
    const STEP: f32 = 2.0;
    const AMPLITUDE: f32 = 1.15;
    const PERIOD: f32 = 6.0;
    let segments = (width / STEP).ceil().max(1.0) as usize;
    let mut points = Vec::with_capacity(segments + 1);
    for index in 0..=segments {
        let x = (x0 + index as f32 * STEP).min(x1);
        let wave = ((x / PERIOD) * std::f32::consts::TAU).sin() * AMPLITUDE;
        points.push(pos2(x, y + wave));
    }
    painter.add(egui::Shape::line(points, Stroke::new(1.25, color)));
}
