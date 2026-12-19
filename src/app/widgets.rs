//! Small hand-painted UI primitives shared by the app shell.
//!
//! SnowEditor intentionally does not use egui's default button styling: the
//! visual identity depends on crisp hairlines, exact paddings and one accent
//! color. Text entry still uses `egui::TextEdit` for reliable keyboard, IME and
//! clipboard handling, wrapped in the surfaces defined here. Shared controls
//! use accent outlines for keyboard focus and blurred, theme-aware elevation.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, CursorIcon, FontId, Frame, Id, Margin, Painter,
    Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2,
};

use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, with_alpha};

/// Stable widget ids shared with the focus-clearing helper.
pub const PALETTE_INPUT_ID: &str = "snow-palette-input";
pub const FIND_INPUT_ID: &str = "snow-find-input";
pub const FIND_REPLACE_ID: &str = "snow-find-replace";
pub const SEARCH_INPUT_ID: &str = "snow-project-search-input";
pub const DIALOG_INPUT_ID: &str = "snow-dialog-input";

/// Move keyboard focus away from every text input owned by the app. Called when
/// the user clicks the editor surface or closes an input overlay, so the custom
/// editor can receive keys again.
pub fn clear_text_focus(ctx: &Context) {
    ctx.memory_mut(|memory| {
        for id in [
            PALETTE_INPUT_ID,
            FIND_INPUT_ID,
            FIND_REPLACE_ID,
            SEARCH_INPUT_ID,
            DIALOG_INPUT_ID,
        ] {
            memory.surrender_focus(Id::new(id));
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// A painted button. The caller owns layout; this function only draws and
/// reports interaction. Use `.on_hover_text(...)` on the returned response for
/// tooltips.
pub fn button(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    kind: ButtonKind,
    palette: &Palette,
) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();

    let (fill, border, text_color) = match kind {
        ButtonKind::Primary => {
            let fill = if pressed {
                palette.accent
            } else if hovered {
                palette.accent_hover
            } else {
                palette.accent
            };
            (fill, Stroke::NONE, palette.text_on_accent)
        }
        ButtonKind::Secondary => {
            let fill = if pressed {
                palette.active
            } else if hovered {
                palette.hover
            } else {
                palette.raised
            };
            let border = palette.border_strong;
            (fill, Stroke::new(1.0, border), palette.text)
        }
        ButtonKind::Ghost => {
            let fill = if pressed {
                palette.active
            } else if hovered {
                palette.hover
            } else {
                Color32::TRANSPARENT
            };
            (
                fill,
                Stroke::NONE,
                if hovered {
                    palette.text
                } else {
                    palette.text_muted
                },
            )
        }
        ButtonKind::Danger => {
            let fill = if pressed {
                palette.rose
            } else if hovered {
                rgba_over(palette.rose, palette.overlay, 0.22)
            } else {
                rgba_over(palette.rose, palette.overlay, 0.10)
            };
            let border = if hovered {
                palette.rose
            } else {
                with_alpha(palette.rose, 0.5)
            };
            (
                fill,
                Stroke::new(1.0, border),
                if pressed {
                    palette.overlay
                } else {
                    palette.rose
                },
            )
        }
    };

    let painter = ui.painter();
    let clipped = painter.with_clip_rect(rect.expand(2.0));
    let radius = CornerRadius::same(8);
    if fill != Color32::TRANSPARENT {
        clipped.rect_filled(rect, radius, fill);
    }
    if border != Stroke::NONE {
        clipped.rect_stroke(rect, radius, border, StrokeKind::Inside);
    }
    if response.has_focus() {
        clipped.rect_stroke(
            rect,
            radius,
            Stroke::new(1.5, palette.accent),
            StrokeKind::Inside,
        );
    }

    let font = medium(12.5);
    let galley = clipped.layout_no_wrap(label.to_owned(), font, text_color);
    let icon_size = 15.0;
    let gap = if icon.is_some() { 7.0 } else { 0.0 };
    let content_width = galley.size().x + if icon.is_some() { icon_size + gap } else { 0.0 };
    let start_x = rect.center().x - content_width / 2.0;
    let text_y = rect.center().y - galley.size().y / 2.0;

    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            pos2(start_x + icon_size / 2.0, rect.center().y),
            Vec2::splat(icon_size),
        );
        paint_icon(
            &clipped,
            icon_rect,
            icon,
            IconStyle::new(text_color).stroke(1.6),
        );
    }
    let text_x = if icon.is_some() {
        start_x + icon_size + gap
    } else {
        start_x
    };
    paint_galley_clipped(&clipped, pos2(text_x, text_y), galley);

    response
}

fn rgba_over(color: Color32, background: Color32, alpha: f32) -> Color32 {
    let alpha = alpha.clamp(0.0, 1.0);
    let blend =
        |fg: u8, bg: u8| -> u8 { (fg as f32 * alpha + bg as f32 * (1.0 - alpha)).round() as u8 };
    Color32::from_rgb(
        blend(color.r(), background.r()),
        blend(color.g(), background.g()),
        blend(color.b(), background.b()),
    )
}

/// Compact square toolbar button (explorer header, title bar, etc.).
pub fn icon_button(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    icon: Icon,
    active: bool,
    tooltip: Option<&str>,
    palette: &Palette,
) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill = if active {
        palette.accent_soft
    } else if pressed {
        palette.active
    } else if hovered {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    let color = if active {
        palette.accent
    } else if hovered || pressed {
        palette.text
    } else {
        palette.text_muted
    };
    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(7), fill);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.5, palette.accent),
            StrokeKind::Inside,
        );
    }
    let size = (rect.width().min(rect.height()) * 0.56).clamp(14.0, 18.0);
    paint_icon(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(size)),
        icon,
        IconStyle::new(color).stroke(1.5),
    );
    if let Some(tooltip) = tooltip {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}

/// A small toggle chip with a text label (e.g. `Aa`, `.*`).
pub fn chip(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    label: &str,
    active: bool,
    tooltip: &str,
    palette: &Palette,
) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = response.hovered();
    let fill = if active {
        palette.accent_soft
    } else if hovered {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    let border = if response.has_focus() {
        palette.accent
    } else if active {
        with_alpha(palette.accent, 0.55)
    } else if hovered {
        palette.border_strong
    } else {
        palette.border
    };
    let color = if active {
        palette.accent
    } else if hovered {
        palette.text
    } else {
        palette.text_muted
    };
    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(6), fill);
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let galley = painter.layout_no_wrap(label.to_owned(), medium(11.5), color);
    paint_galley_clipped(
        painter,
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
    );
    response.on_hover_text(tooltip)
}

/// Paint the rounded surface and border of an input field. Returns the inner
/// rect available to the text edit. The caller places/clips any leading icon.
pub fn paint_input_surface(
    ui: &Ui,
    rect: Rect,
    focused: bool,
    hovered: bool,
    palette: &Palette,
) -> Rect {
    let painter = ui.painter();
    let radius = CornerRadius::same(8);
    if focused {
        let halo = rect.expand(2.0);
        painter.rect_stroke(
            halo,
            CornerRadius::same(10),
            Stroke::new(2.0, with_alpha(palette.accent, 0.22)),
            StrokeKind::Middle,
        );
    }
    painter.rect_filled(rect, radius, palette.input);
    let border = if focused {
        palette.accent
    } else if hovered {
        palette.border_strong
    } else {
        palette.border
    };
    painter.rect_stroke(rect, radius, Stroke::new(1.0, border), StrokeKind::Inside);
    rect
}

/// A single-line input with the SnowEditor surface and focus treatment.
/// `surface` is the full input rectangle; `pad_left` reserves space for leading
/// icons or labels.
#[allow(clippy::too_many_arguments)]
pub fn singleline_input(
    ui: &mut Ui,
    id: &str,
    surface: Rect,
    value: &mut String,
    hint: &str,
    font: FontId,
    pad_left: f32,
    palette: &Palette,
) -> Response {
    let id = Id::new(id);
    let focused = ui.memory(|memory| memory.has_focus(id));
    let hovered = ui.rect_contains_pointer(surface);
    paint_input_surface(ui, surface, focused, hovered, palette);

    let inner = Rect::from_min_max(
        pos2(surface.left() + pad_left, surface.top()),
        pos2(surface.right() - 10.0, surface.bottom()),
    );
    let hint_text = RichText::new(hint)
        .font(font.clone())
        .color(palette.text_faint);
    ui.put(
        inner,
        TextEdit::singleline(value)
            .id(id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .font(font)
            .text_color(palette.text)
            .hint_text(hint_text)
            .desired_width(inner.width())
            .vertical_align(Align::Center),
    )
}

/// Lay out a single line of text truncated with an ellipsis to `max_width`.
pub fn truncated_galley(
    ctx: &Context,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    job.append(text, 0.0, egui::text::TextFormat::simple(font, color));
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

/// Lay out tracked (letter-spaced) small-caps style labels.
pub fn tracked_galley(
    ctx: &Context,
    text: &str,
    font: FontId,
    color: Color32,
    tracking: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    let mut format = egui::text::TextFormat::simple(font, color);
    format.extra_letter_spacing = tracking;
    job.append(text, 0.0, format);
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}

fn paint_galley_clipped(painter: &Painter, pos: Pos2, galley: Arc<egui::Galley>) {
    painter.galley(pos, galley, Color32::PLACEHOLDER);
}

/// Blurred shadow shared by overlays and menus.
pub fn paint_shadow(ui: &Ui, rect: Rect, radius: u8, palette: &Palette) {
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: with_alpha(palette.shadow, 0.7),
        }
        .as_shape(rect, CornerRadius::same(radius)),
    );
}

/// Paint a rounded surface card with a hairline border.
pub fn paint_surface(ui: &Ui, rect: Rect, radius: u8, fill: Color32, border: Color32) {
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(radius), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

/// A floating panel surface: layered shadow, rounded fill and a hairline border.
pub fn paint_card(
    ui: &Ui,
    rect: Rect,
    radius: u8,
    fill: Color32,
    palette: &Palette,
    elevated: bool,
) {
    let painter = ui.painter();
    if elevated {
        painter.add(
            egui::epaint::Shadow {
                offset: [0, 4],
                blur: 18,
                spread: 0,
                color: with_alpha(palette.shadow, 0.6),
            }
            .as_shape(rect, CornerRadius::same(radius)),
        );
    }
    painter.rect_filled(rect, CornerRadius::same(radius), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(radius),
        Stroke::new(1.0, palette.border),
        StrokeKind::Inside,
    );
}

/// A compact two-letter file-type badge used in tabs, the explorer and quick
/// open. One shape, one type scale, color-coded by language: recognizable at a
/// glance without shipping a logo pack.
pub fn paint_file_badge(painter: &Painter, rect: Rect, language: Language, palette: &Palette) {
    let accent = language_accent(palette, language);
    painter.rect_filled(rect, CornerRadius::same(4), with_alpha(accent, 0.16));
    let abbreviation = language_abbreviation(language);
    let font = crate::ui::theme::mono((rect.height() * 0.52).clamp(7.0, 9.5));
    let galley = painter.layout_no_wrap(abbreviation.to_owned(), font, accent);
    painter.galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        Color32::PLACEHOLDER,
    );
}

pub fn language_accent(palette: &Palette, language: Language) -> Color32 {
    match language {
        Language::Rust => palette.amber,
        Language::JavaScript => palette.syn_string,
        Language::TypeScript => palette.syn_keyword,
        Language::Json => palette.syn_type,
        Language::Python => palette.syn_keyword,
        Language::Html => palette.syn_number,
        Language::Css => palette.syn_keyword,
        Language::Markdown => palette.accent,
        Language::Toml => palette.syn_property,
        Language::Yaml => palette.green,
        Language::CLike => palette.syn_type,
        Language::Shell => palette.green,
        Language::PlainText => palette.text_muted,
    }
}

pub fn language_abbreviation(language: Language) -> &'static str {
    match language {
        Language::Rust => "RS",
        Language::JavaScript => "JS",
        Language::TypeScript => "TS",
        Language::Json => "{}",
        Language::Python => "PY",
        Language::Html => "<>",
        Language::Css => "#",
        Language::Markdown => "MD",
        Language::Toml => "TM",
        Language::Yaml => "YM",
        Language::CLike => "C",
        Language::Shell => "SH",
        Language::PlainText => "T",
    }
}
