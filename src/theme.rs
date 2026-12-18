//! Visual language for SnowEditor.
//!
//! # Direction: "floating studio"
//!
//! SnowEditor is a tool you stare at for hours, so the interface behaves like a
//! quiet studio: warm graphite cards floating on a near-black canvas, crisp
//! off-white text, and one ember accent reserved for focus, selection and the
//! active document. Violet keywords, mint types, sage strings and apricot
//! numbers give code a painterly, editorial warmth instead of default-IDE blue.
//! Surfaces are layered by elevation and paper-like cards, not glass or neon.
//!
//! Typography pairs a humanist system UI face with a strict coding face
//! (Cascadia Mono / Consolas on Windows, falling back to bundled fonts
//! elsewhere). Display type is light-weight and generously spaced.
//!
//! Two themes are provided: `GlacierNight` (displayed as **Nocturne**, the
//! default) and `PaperSnow` (displayed as **Porcelain**, a soft warm light
//! theme). Both share the same tonal system so hierarchy survives a switch.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    TextStyle, Visuals,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    #[default]
    GlacierNight,
    PaperSnow,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 2] = [ThemeKind::GlacierNight, ThemeKind::PaperSnow];

    pub fn label(self) -> &'static str {
        match self {
            Self::GlacierNight => "Nocturne",
            Self::PaperSnow => "Porcelain",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::GlacierNight => "Warm graphite · ember accents",
            Self::PaperSnow => "Soft porcelain · ink & clay",
        }
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::GlacierNight => &GLACIER_NIGHT,
            Self::PaperSnow => &PAPER_SNOW,
        }
    }
}

/// A complete semantic color set. Components reference roles, never raw hex.
#[derive(Debug)]
pub struct Palette {
    pub is_dark: bool,
    pub name: &'static str,

    // Surfaces, from deepest to highest elevation.
    pub canvas: Color32,
    pub chrome: Color32,
    /// Surface of the floating editor card (distinct from the app backdrop).
    pub editor: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub overlay: Color32,
    pub hover: Color32,
    pub active: Color32,
    pub input: Color32,

    // Lines and selection.
    pub border: Color32,
    pub border_strong: Color32,
    pub selection: Color32,
    pub selection_inactive: Color32,
    pub accent_soft: Color32,
    pub backdrop: Color32,
    pub shadow: Color32,

    // Text and semantic accents.
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    pub text_on_accent: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub amber: Color32,
    pub rose: Color32,
    pub green: Color32,

    // Syntax roles.
    pub syn_keyword: Color32,
    pub syn_type: Color32,
    pub syn_function: Color32,
    pub syn_string: Color32,
    pub syn_number: Color32,
    pub syn_comment: Color32,
    pub syn_operator: Color32,
    pub syn_punctuation: Color32,
    pub syn_property: Color32,
    pub syn_tag: Color32,
    pub syn_attribute: Color32,
    pub syn_constant: Color32,
    pub syn_heading: Color32,
    pub syn_link: Color32,
    pub syn_macro: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const fn rgba(hex: u32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, alpha)
}

pub static GLACIER_NIGHT: Palette = Palette {
    is_dark: true,
    name: "Nocturne",

    canvas: rgb(0x09090B),
    chrome: rgb(0x0B0B0E),
    editor: rgb(0x0D0D10),
    panel: rgb(0x111115),
    raised: rgb(0x1A1A20),
    overlay: rgb(0x15151A),
    hover: rgb(0x1E1E25),
    active: rgb(0x27272F),
    input: rgb(0x09090C),

    border: rgb(0x232329),
    border_strong: rgb(0x36363F),
    selection: rgb(0x3D2E25),
    selection_inactive: rgb(0x2A2521),
    accent_soft: rgba(0xFF9E6B, 0x26),
    backdrop: rgba(0x050506, 0xBA),
    shadow: rgba(0x000000, 0x99),

    text: rgb(0xF2EDE6),
    text_muted: rgb(0xA7A29A),
    text_faint: rgb(0x74706A),
    text_on_accent: rgb(0x211006),
    accent: rgb(0xFF9E6B),
    accent_hover: rgb(0xFFB58E),
    amber: rgb(0xFFC078),
    rose: rgb(0xFF7E86),
    green: rgb(0x9AD9A5),

    syn_keyword: rgb(0xC9A7FF),
    syn_type: rgb(0x7FD9CF),
    syn_function: rgb(0xFFD9A0),
    syn_string: rgb(0xB7DE8C),
    syn_number: rgb(0xFF9A76),
    syn_comment: rgb(0x74706A),
    syn_operator: rgb(0xB8B2A9),
    syn_punctuation: rgb(0x88837B),
    syn_property: rgb(0xE3D3BB),
    syn_tag: rgb(0xFFB38A),
    syn_attribute: rgb(0x7FD9CF),
    syn_constant: rgb(0xFF9A76),
    syn_heading: rgb(0xF2EDE6),
    syn_link: rgb(0xFF9E6B),
    syn_macro: rgb(0xF0B6FF),
};

pub static PAPER_SNOW: Palette = Palette {
    is_dark: false,
    name: "Porcelain",

    canvas: rgb(0xEFEBE3),
    chrome: rgb(0xF4F1EA),
    editor: rgb(0xFCFAF5),
    panel: rgb(0xF6F3EC),
    raised: rgb(0xFFFFFF),
    overlay: rgb(0xFFFDF9),
    hover: rgb(0xEAE5DB),
    active: rgb(0xE1DACD),
    input: rgb(0xFFFFFF),

    border: rgb(0xDDD7CB),
    border_strong: rgb(0xC6BFB1),
    selection: rgb(0xF5CDB2),
    selection_inactive: rgb(0xEFE4D8),
    accent_soft: rgba(0xC2410C, 0x1C),
    backdrop: rgba(0x2A241E, 0x4A),
    shadow: rgba(0x3A3028, 0x33),

    text: rgb(0x211E1A),
    text_muted: rgb(0x6C665D),
    text_faint: rgb(0x999287),
    text_on_accent: rgb(0xFFF9F3),
    accent: rgb(0xC2410C),
    accent_hover: rgb(0xA5360A),
    amber: rgb(0xA15C12),
    rose: rgb(0xBC3A48),
    green: rgb(0x2E7A4D),

    syn_keyword: rgb(0x7A3EC8),
    syn_type: rgb(0x0C7C74),
    syn_function: rgb(0x2C5EA8),
    syn_string: rgb(0x4D7C0F),
    syn_number: rgb(0xC2410C),
    syn_comment: rgb(0x9A9388),
    syn_operator: rgb(0x57514A),
    syn_punctuation: rgb(0x78726A),
    syn_property: rgb(0x7A4A24),
    syn_tag: rgb(0x7A3EC8),
    syn_attribute: rgb(0x0C7C74),
    syn_constant: rgb(0xC2410C),
    syn_heading: rgb(0x211E1A),
    syn_link: rgb(0xC2410C),
    syn_macro: rgb(0xA21CAF),
};

// -------------------------------------------------------------------------
// Typography
// -------------------------------------------------------------------------

pub const MEDIUM_FAMILY: &str = "snow-medium";
pub const DISPLAY_FAMILY: &str = "snow-display";

/// The proportional UI font (Segoe UI / system fallback).
pub fn sans(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from(MEDIUM_FAMILY)))
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from(DISPLAY_FAMILY)))
}

/// Install the editor's font stack. System fonts are used when present so the
/// app feels native on each OS; egui's bundled fonts remain as fallbacks, so a
/// missing font file can never make the UI unreadable.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let ui_regular = load_first(&system_font_dirs(), &["segoeui.ttf", "SegUIVar.ttf"]);
    let ui_medium = load_first(&system_font_dirs(), &["seguisb.ttf", "segoeuib.ttf"]);
    let ui_light = load_first(&system_font_dirs(), &["segoeuil.ttf", "segoeuisl.ttf"]);
    let mono_regular = load_first(
        &system_font_dirs(),
        &[
            "CascadiaMono.ttf",
            "CascadiaCode.ttf",
            "consola.ttf",
            "DejaVuSansMono.ttf",
            "LiberationMono-Regular.ttf",
        ],
    );

    let mut regular_chain = Vec::new();
    if let Some((name, bytes)) = ui_regular {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        regular_chain.push(name);
    }
    regular_chain.extend([
        "Ubuntu-Light".to_owned(),
        "NotoEmoji-Regular".to_owned(),
        "emoji-icon-font".to_owned(),
    ]);
    fonts
        .families
        .insert(FontFamily::Proportional, regular_chain.clone());

    let mut medium_chain = Vec::new();
    if let Some((name, bytes)) = ui_medium {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        medium_chain.push(name);
    }
    medium_chain.extend(regular_chain.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name(Arc::from(MEDIUM_FAMILY)), medium_chain);

    let mut display_chain = Vec::new();
    if let Some((name, bytes)) = ui_light {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        display_chain.push(name);
    }
    display_chain.extend(regular_chain.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name(Arc::from(DISPLAY_FAMILY)), display_chain);

    let mut mono_chain = Vec::new();
    if let Some((name, bytes)) = mono_regular {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        mono_chain.push(name);
    }
    mono_chain.extend([
        "Hack".to_owned(),
        "Ubuntu-Light".to_owned(),
        "NotoEmoji-Regular".to_owned(),
        "emoji-icon-font".to_owned(),
    ]);
    fonts.families.insert(FontFamily::Monospace, mono_chain);

    ctx.set_fonts(fonts);
}

fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(windir) = std::env::var("WINDIR") {
        dirs.push(PathBuf::from(windir).join("Fonts"));
    }
    dirs.push(PathBuf::from("C:\\Windows\\Fonts"));
    dirs.push(PathBuf::from("/usr/share/fonts/truetype"));
    dirs.push(PathBuf::from("/usr/share/fonts/truetype/dejavu"));
    dirs.push(PathBuf::from("/usr/share/fonts/truetype/liberation"));
    dirs.push(PathBuf::from("/usr/share/fonts/truetype/noto"));
    dirs.push(PathBuf::from("/usr/share/fonts"));
    dirs.push(PathBuf::from("/Library/Fonts"));
    dirs.push(PathBuf::from("/System/Library/Fonts"));
    dirs.push(PathBuf::from("/System/Library/Fonts/Supplemental"));
    dirs
}

fn load_first(dirs: &[PathBuf], file_names: &[&str]) -> Option<(String, Vec<u8>)> {
    for file_name in file_names {
        for dir in dirs {
            let path = dir.join(file_name);
            if let Ok(bytes) = std::fs::read(&path) {
                let key = format!(
                    "snow-{}",
                    file_name
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect::<String>()
                        .to_lowercase()
                );
                return Some((key, bytes));
            }
        }
    }
    None
}

/// Apply palette + widget sizing to every egui theme. The app paints most of
/// its chrome manually; this keeps text inputs, scrollbars and tooltips in the
/// same visual world.
pub fn apply_theme(ctx: &Context, palette: &Palette) {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.text_muted);
    visuals.panel_fill = palette.chrome;
    visuals.window_fill = palette.overlay;
    visuals.window_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.extreme_bg_color = palette.input;
    visuals.text_edit_bg_color = Some(palette.input);
    visuals.faint_bg_color = palette.panel;
    visuals.code_bg_color = palette.raised;
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.amber;
    visuals.error_fg_color = palette.rose;
    visuals.selection.bg_fill = palette.selection;
    visuals.selection.stroke = Stroke::new(1.0, palette.text);
    visuals.text_cursor.stroke = Stroke::new(1.8, palette.accent);
    visuals.button_frame = false;
    visuals.striped = false;
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: palette.shadow,
    };

    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.bg_fill = palette.raised;
        widget.weak_bg_fill = palette.raised;
        widget.bg_stroke = Stroke::new(1.0, palette.border);
        widget.fg_stroke = Stroke::new(1.0, palette.text);
        widget.corner_radius = CornerRadius::same(6);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_fill = palette.chrome;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.inactive.weak_bg_fill = palette.raised;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.hovered.weak_bg_fill = palette.hover;
    visuals.widgets.hovered.bg_fill = palette.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.active.weak_bg_fill = palette.active;
    visuals.widgets.active.bg_fill = palette.active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text);
    visuals.widgets.open.weak_bg_fill = palette.active;
    visuals.widgets.open.bg_fill = palette.active;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette.text);

    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size = egui::vec2(32.0, 26.0);
        style.spacing.scroll.floating = true;
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating_width = 5.0;
        style.spacing.scroll.dormant_handle_opacity = 0.0;
        style.spacing.scroll.active_handle_opacity = 0.55;
        style.spacing.scroll.interact_handle_opacity = 0.8;
        style.text_styles.insert(TextStyle::Body, sans(13.0));
        style.text_styles.insert(TextStyle::Button, sans(13.0));
        style.text_styles.insert(TextStyle::Small, sans(11.0));
        style.text_styles.insert(TextStyle::Monospace, mono(13.0));
        style.text_styles.insert(TextStyle::Heading, medium(17.0));
    });
}

/// Syntax token role color lookup, kept here so the editor never hard-codes
/// colors and every theme stays coherent.
pub fn syntax_color(palette: &Palette, kind: crate::syntax::TokenKind) -> Color32 {
    use crate::syntax::TokenKind;
    match kind {
        TokenKind::Plain => palette.text,
        TokenKind::Keyword => palette.syn_keyword,
        TokenKind::Type => palette.syn_type,
        TokenKind::Function => palette.syn_function,
        TokenKind::String => palette.syn_string,
        TokenKind::Number => palette.syn_number,
        TokenKind::Comment => palette.syn_comment,
        TokenKind::Operator => palette.syn_operator,
        TokenKind::Punctuation => palette.syn_punctuation,
        TokenKind::Property => palette.syn_property,
        TokenKind::Tag => palette.syn_tag,
        TokenKind::Attribute => palette.syn_attribute,
        TokenKind::Constant => palette.syn_constant,
        TokenKind::Heading => palette.syn_heading,
        TokenKind::Link => palette.syn_link,
        TokenKind::Macro => palette.syn_macro,
    }
}

/// Alpha-composite `color` over `background` with the given opacity. Useful
/// for hover washes and disabled states on top of arbitrary surfaces.
pub fn with_alpha(color: Color32, alpha: f32) -> Color32 {
    let alpha = (alpha.clamp(0.0, 1.0) * color.a() as f32).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// A subtle panel hairline drawn on the right or bottom edge.
pub fn hairline(palette: &Palette) -> Stroke {
    Stroke::new(1.0, palette.border)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_themes_define_distinct_surfaces() {
        for palette in [&GLACIER_NIGHT, &PAPER_SNOW] {
            assert_ne!(palette.canvas, palette.panel);
            assert_ne!(palette.canvas, palette.editor);
            assert_ne!(palette.editor, palette.panel);
            assert_ne!(palette.panel, palette.raised);
            assert_ne!(palette.text, palette.canvas);
            assert_ne!(palette.accent, palette.text);
        }
    }

    #[test]
    fn themes_are_round_trippable_through_serde() {
        for theme in ThemeKind::ALL {
            let json = serde_json::to_string(&theme).unwrap();
            let decoded: ThemeKind = serde_json::from_str(&json).unwrap();
            assert_eq!(theme, decoded);
        }
        assert_eq!(
            serde_json::to_string(&ThemeKind::GlacierNight).unwrap(),
            "\"glacier-night\""
        );
    }

    #[test]
    fn alpha_scaling_bounds_the_result() {
        let base = Color32::from_rgba_unmultiplied(200, 100, 50, 200);
        assert_eq!(with_alpha(base, 0.0).a(), 0);
        assert_eq!(with_alpha(base, 1.0).a(), 200);
        assert_eq!(with_alpha(base, 2.0).a(), 200);
        assert_eq!(with_alpha(base, 0.5).a(), 100);
    }
}
