//! Editor display geometry, layout metrics and text-navigation helpers.
//!
//! Coordinate conversions are owned by the editor model (`editor::position`):
//! this module delegates tab expansion and source/display-column mapping to it
//! rather than keeping a second implementation. The two column spaces must not
//! be confused:
//!
//! - the *source* column counts Unicode scalar values in the document line and
//!   is what `Position::column` uses;
//! - the *display* column counts cells in the rendered line after tabs are
//!   expanded. The source-to-expanded mapping (`display_col_for_source`, an
//!   alias for `editor::position::expanded_column`) returns an index into the
//!   expanded string used to place the caret through an egui galley, while the
//!   cell-column mapping (`display_column_for_source`,
//!   `editor::position::display_column`) drives the footer readout and the
//!   horizontal scroll extent.
//!
//! The module also owns the editor's layout metrics (`EditorLayout`), the plain
//! galleys used for hit testing and caret placement, hit testing itself, and
//! the text-navigation helpers (line selection, bracket matching and word
//! bounds). Syntax-coloured galleys and painting live in `super::render`.

use std::sync::Arc;

use eframe::egui::text::{CCursor, LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{self, Color32, Pos2, Ui, vec2};

use crate::app::Tab;
use crate::editor::Position;
use crate::editor::position::display_width;
use crate::ui::theme::mono;

// The editor model owns tab/display-column conversions; keep the names this
// module and its tests have always used as thin aliases, not copies.
pub(super) use crate::editor::position::{
    column_from_expanded as source_col_for_display, expand_tabs,
    expanded_column as display_col_for_source,
};

// -------------------------------------------------------------------------
// Editor layout metrics
// -------------------------------------------------------------------------

// `EditorLayout` was `pub(super)` on the old single-file module (visible to
// `app`); keep that visibility so the re-export in `mod.rs` preserves the path.
pub(in crate::app) struct EditorLayout {
    pub font: egui::FontId,
    pub num_font: egui::FontId,
    pub row_height: f32,
    pub char_width: f32,
    pub gutter_width: f32,
    pub text_x: f32,
    pub top_pad: f32,
    pub tab_width: usize,
}

pub(super) fn editor_layout(
    ui: &Ui,
    tab: &mut Tab,
    font_size: f32,
    tab_width: usize,
) -> EditorLayout {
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

/// Widest line in monospace cells across the document, used for the editor's
/// horizontal scroll extent. The cell math itself lives in the editor model.
pub(super) fn compute_max_display_cols(doc: &crate::editor::Document, tab_width: usize) -> usize {
    let mut max = 0usize;
    for line_index in 0..doc.line_count() {
        max = max.max(display_width(doc.line(line_index), tab_width));
    }
    max
}

// -------------------------------------------------------------------------
// Galleys and x positions
// -------------------------------------------------------------------------

pub(super) fn x_in_galley(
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

pub(super) fn x_for_source_col(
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

// -------------------------------------------------------------------------
// Hit testing and navigation
// -------------------------------------------------------------------------

pub(super) struct HitTest {
    pub(super) position: Position,
    pub(super) line: usize,
    pub(super) in_gutter: bool,
}

pub(super) fn hit_test(
    ui: &Ui,
    tab: &Tab,
    layout: &EditorLayout,
    origin: Pos2,
    pointer: Pos2,
) -> HitTest {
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

pub(super) fn line_selection(doc: &crate::editor::Document, line: usize) -> (Position, Position) {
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
pub(super) fn bracket_match(doc: &crate::editor::Document) -> Option<(Position, Position)> {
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

pub(super) fn word_bounds(line: &str, column: usize) -> (usize, usize) {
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
