//! Ambient background art for the root layout and the welcome specimen card.
//! The specimen card renders a real snippet through the live syntax engine so
//! it always matches the active theme.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::super::widgets;
use crate::syntax::{Highlighter, Language, LineState, TokenKind};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, mono, sans, syntax_color, with_alpha};

/// Soft radial ambient light behind the floating cards: one ember bloom from
/// the top-right and a fainter warm lift from the bottom-left. Built as a
/// triangle fan so it stays smooth and costs almost nothing.
pub(super) fn paint_ambient_backdrop(ui: &Ui, screen: Rect, palette: &Palette) {
    let painter = ui.painter().with_clip_rect(screen);
    let radius = (screen.width().max(screen.height()) * 0.72).max(420.0);
    paint_radial_glow(
        &painter,
        pos2(
            screen.right() - screen.width() * 0.12,
            screen.top() - screen.height() * 0.04,
        ),
        radius,
        with_alpha(palette.accent, if palette.is_dark { 0.095 } else { 0.07 }),
    );
    paint_radial_glow(
        &painter,
        pos2(
            screen.left() + screen.width() * 0.06,
            screen.bottom() + screen.height() * 0.08,
        ),
        radius * 0.85,
        with_alpha(palette.amber, if palette.is_dark { 0.03 } else { 0.035 }),
    );
}

fn paint_radial_glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(center, color);
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    let segments = 48;
    for index in 0..=segments {
        let angle = index as f32 / segments as f32 * std::f32::consts::TAU;
        let point = center + vec2(angle.cos(), angle.sin()) * radius;
        mesh.colored_vertex(point, edge);
    }
    for index in 0..segments {
        mesh.add_triangle(0, index + 1, index + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
}

// -------------------------------------------------------------------------
// Product specimen card
// -------------------------------------------------------------------------

pub(super) fn paint_specimen_card(ui: &mut Ui, ctx: &egui::Context, card: Rect, palette: &Palette) {
    // A second sheet peeking out behind the preview gives the card physical
    // depth without decoration or glow.
    let back = card.translate(vec2(14.0, 14.0));
    widgets::paint_surface(
        ui,
        back,
        14,
        with_alpha(palette.panel, if palette.is_dark { 0.6 } else { 0.75 }),
        with_alpha(palette.border, 0.9),
    );
    widgets::paint_shadow(ui, card, 14, palette);
    widgets::paint_surface(ui, card, 14, palette.editor, palette.border_strong);
    let painter = ui.painter().with_clip_rect(card);
    let header_height = 42.0;

    // Header mirrors the real editor header, so the preview feels like a
    // smaller sibling of the app rather than a generic code screenshot.
    let header_rect = Rect::from_min_size(card.min, vec2(card.width(), header_height));
    painter.rect_filled(header_rect, CornerRadius::same(14), palette.editor);
    painter.line_segment(
        [
            pos2(card.left() + 1.0, header_rect.bottom()),
            pos2(card.right() - 1.0, header_rect.bottom()),
        ],
        Stroke::new(1.0, palette.border),
    );
    widgets::paint_file_badge(
        &painter,
        Rect::from_center_size(
            pos2(card.left() + 28.0, header_rect.center().y),
            Vec2::splat(18.0),
        ),
        Language::Rust,
        palette,
    );
    let title_galley = painter.layout_no_wrap("main.rs".to_owned(), medium(11.5), palette.text);
    let title_x = card.left() + 44.0;
    painter.galley(
        pos2(
            title_x,
            header_rect.center().y - title_galley.size().y / 2.0,
        ),
        title_galley.clone(),
        Color32::PLACEHOLDER,
    );
    let path_galley =
        painter.layout_no_wrap("atlas  /  src".to_owned(), sans(10.0), palette.text_faint);
    painter.galley(
        pos2(
            title_x + title_galley.size().x + 10.0,
            header_rect.center().y - path_galley.size().y / 2.0,
        ),
        path_galley,
        Color32::PLACEHOLDER,
    );
    let theme_tag = palette.name.to_uppercase();
    let tag = widgets::tracked_galley(ctx, &theme_tag, medium(8.5), palette.text_faint, 1.2);
    painter.galley(
        pos2(
            card.right() - 18.0 - tag.size().x,
            header_rect.center().y - tag.size().y / 2.0,
        ),
        tag,
        Color32::PLACEHOLDER,
    );

    // A genuine snippet highlighted by the same engine as the editor.
    let snippet = [
        "use std::time::Instant;",
        "",
        "fn main() -> Result<(), Box<dyn Error>> {",
        "    let editor = Snow::open(\"~/atlas\")?;",
        "    let started = Instant::now();",
        "    editor.run()?;",
        "    println!(\"ready in {:?}\", started.elapsed());",
        "    Ok(())",
        "}",
    ];
    let highlighter = Highlighter::new(Language::Rust);
    let mut state = LineState::default();
    let font = mono(11.0);
    let num_font = mono(9.5);
    let line_height = 20.0;
    let text_x = card.left() + 48.0;
    let mut y = header_rect.bottom() + 13.0;
    let active_preview_line = 4usize;
    let code_width = card.right() - text_x - 20.0;
    let mut active_caret_x: Option<f32> = None;

    for (index, line) in snippet.iter().enumerate() {
        let (spans, next_state) = highlighter.highlight_line(line, state);
        state = next_state;
        let row_rect = Rect::from_min_size(
            pos2(card.left() + 6.0, y - 2.0),
            vec2(card.width() - 12.0, line_height),
        );
        if index == active_preview_line {
            painter.rect_filled(row_rect, CornerRadius::same(5), palette.panel);
            let bar = Rect::from_min_size(
                pos2(row_rect.left(), row_rect.top() + 3.0),
                vec2(2.0, line_height - 6.0),
            );
            painter.rect_filled(bar, CornerRadius::same(1), palette.accent);
        }
        let number = format!("{:>2}", index + 1);
        let number_color = if index == active_preview_line {
            palette.text_muted
        } else {
            palette.text_faint
        };
        let number_galley = painter.layout_no_wrap(number, num_font.clone(), number_color);
        painter.galley(
            pos2(card.left() + 30.0 - number_galley.size().x, y + 2.0),
            number_galley,
            Color32::PLACEHOLDER,
        );

        let mut job = LayoutJob::default();
        job.wrap = TextWrapping {
            max_width: code_width,
            ..Default::default()
        };
        job.break_on_newline = false;
        for span in &spans {
            let start = span.start.min(line.len());
            let end = span.end.min(line.len());
            if start >= end || !line.is_char_boundary(start) || !line.is_char_boundary(end) {
                continue;
            }
            let color = syntax_color(palette, span.kind);
            let mut format = TextFormat::simple(font.clone(), color);
            format.line_height = Some(line_height);
            if span.kind == TokenKind::Comment {
                format.italics = true;
            }
            job.append(&line[start..end], 0.0, format);
        }
        if !line.is_empty() {
            let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
            if index == active_preview_line {
                active_caret_x = Some(text_x + galley.size().x + 3.0);
            }
            painter.galley(pos2(text_x, y), galley, Color32::PLACEHOLDER);
        }
        y += line_height;
    }

    // Blinking caret on the preview's active line.
    let phase = (ctx.input(|input| input.time) as f32) % 1.2;
    if phase < 0.72 {
        let caret_x = active_caret_x.unwrap_or(text_x + 240.0);
        let row_y = header_rect.bottom() + 13.0 + active_preview_line as f32 * line_height;
        painter.rect_filled(
            Rect::from_min_size(pos2(caret_x, row_y + 3.0), vec2(1.6, line_height - 6.0)),
            CornerRadius::same(1),
            palette.accent,
        );
    }

    // Floating command pill, slightly overlapping the card's lower-left edge.
    let pill = Rect::from_min_size(
        pos2(card.left() - 26.0, card.bottom() - 30.0),
        vec2(198.0, 34.0),
    );
    widgets::paint_shadow(ui, pill, 10, palette);
    widgets::paint_surface(ui, pill, 10, palette.overlay, palette.border_strong);
    let painter = ui.painter().with_clip_rect(pill.expand(2.0));
    paint_icon(
        &painter,
        Rect::from_center_size(pos2(pill.left() + 17.0, pill.center().y), Vec2::splat(14.0)),
        Icon::Search,
        IconStyle::new(palette.accent).stroke(1.4),
    );
    let key_text = if cfg!(target_os = "macos") {
        "⌘P"
    } else {
        "Ctrl P"
    };
    let key_galley = painter.layout_no_wrap(key_text.to_owned(), mono(9.5), palette.text_muted);
    let key_rect = Rect::from_center_size(
        pos2(pill.left() + 54.0, pill.center().y),
        vec2(key_galley.size().x + 12.0, 18.0),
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
    painter.text(
        pos2(key_rect.right() + 9.0, pill.center().y),
        Align2::LEFT_CENTER,
        "Jump to any file",
        sans(11.0),
        palette.text_muted,
    );
}
