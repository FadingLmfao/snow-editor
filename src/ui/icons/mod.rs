//! SVG icon system.
//!
//! Every icon is a real `.svg` asset under `assets/icons/` (24×24 viewBox,
//! stroke-based, `currentColor`). At first use the assets are parsed into
//! polylines, circles and rounded rectangles, then painted with egui's painter
//! at any size and theme color. The parser supports the SVG subset the icon
//! set uses: `<path>` (with `M/L/H/V/C/S/Q/T/A/Z` and relative variants),
//! `<circle>`, `<rect>`, `<line>`, `<polyline>` and `<polygon>`.
//!
//! The stroke width is passed by the caller (`IconStyle::stroke`), in pixels at
//! a 16 px icon, and scaled with the rendered size so a 16 px toolbar glyph and
//! a 26 px dialog glyph carry the same visual weight.
//!
//! Module layout:
//! - this file: public `Icon`/`IconStyle` API, painting and the cached icon set;
//! - `parser`: the SVG subset parser and its flat geometry representation;
//! - `tests`: icon table, asset and parser coverage.

use std::sync::OnceLock;

use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2};

use parser::{IconGeometry, parse_svg};

mod parser;
#[cfg(test)]
mod tests;

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Snowflake,
    Files,
    Search,
    Settings,
    ChevronRight,
    ChevronDown,
    Close,
    Plus,
    FolderPlus,
    FilePlus,
    Refresh,
    Collapse,
    Sidebar,
    Sun,
    Moon,
    Minimize,
    Maximize,
    Restore,
    Folder,
    File,
    Clock,
    Branch,
    Alert,
    Info,
    Check,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Replace,
    Trash,
    Edit,
    CaseSensitive,
    Copy,
    Minus,
    Save,
    Comment,
    Symbol,
    Play,
    Square,
    Terminal,
    Regex,
    Keyboard,
    Diff,
}

impl Icon {
    pub const ALL: [Icon; 43] = [
        Icon::Snowflake,
        Icon::Files,
        Icon::Search,
        Icon::Settings,
        Icon::ChevronRight,
        Icon::ChevronDown,
        Icon::Close,
        Icon::Plus,
        Icon::FolderPlus,
        Icon::FilePlus,
        Icon::Refresh,
        Icon::Collapse,
        Icon::Sidebar,
        Icon::Sun,
        Icon::Moon,
        Icon::Minimize,
        Icon::Maximize,
        Icon::Restore,
        Icon::Folder,
        Icon::File,
        Icon::Clock,
        Icon::Branch,
        Icon::Alert,
        Icon::Info,
        Icon::Check,
        Icon::ArrowRight,
        Icon::ArrowUp,
        Icon::ArrowDown,
        Icon::Replace,
        Icon::Trash,
        Icon::Edit,
        Icon::CaseSensitive,
        Icon::Copy,
        Icon::Minus,
        Icon::Save,
        Icon::Comment,
        Icon::Symbol,
        Icon::Play,
        Icon::Square,
        Icon::Terminal,
        Icon::Regex,
        Icon::Keyboard,
        Icon::Diff,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Snowflake => "snowflake",
            Self::Files => "files",
            Self::Search => "search",
            Self::Settings => "settings",
            Self::ChevronRight => "chevron-right",
            Self::ChevronDown => "chevron-down",
            Self::Close => "close",
            Self::Plus => "plus",
            Self::FolderPlus => "folder-plus",
            Self::FilePlus => "file-plus",
            Self::Refresh => "refresh",
            Self::Collapse => "collapse",
            Self::Sidebar => "sidebar",
            Self::Sun => "sun",
            Self::Moon => "moon",
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
            Self::Folder => "folder",
            Self::File => "file",
            Self::Clock => "clock",
            Self::Branch => "branch",
            Self::Alert => "alert",
            Self::Info => "info",
            Self::Check => "check",
            Self::ArrowRight => "arrow-right",
            Self::ArrowUp => "arrow-up",
            Self::ArrowDown => "arrow-down",
            Self::Replace => "replace",
            Self::Trash => "trash",
            Self::Edit => "edit",
            Self::CaseSensitive => "case-sensitive",
            Self::Copy => "copy",
            Self::Minus => "minus",
            Self::Save => "save",
            Self::Comment => "comment",
            Self::Symbol => "symbol",
            Self::Play => "play",
            Self::Square => "square",
            Self::Terminal => "terminal",
            Self::Regex => "regex",
            Self::Keyboard => "keyboard",
            Self::Diff => "diff",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Snowflake => include_str!("../../../assets/icons/snowflake.svg"),
            Self::Files => include_str!("../../../assets/icons/files.svg"),
            Self::Search => include_str!("../../../assets/icons/search.svg"),
            Self::Settings => include_str!("../../../assets/icons/settings.svg"),
            Self::ChevronRight => include_str!("../../../assets/icons/chevron-right.svg"),
            Self::ChevronDown => include_str!("../../../assets/icons/chevron-down.svg"),
            Self::Close => include_str!("../../../assets/icons/close.svg"),
            Self::Plus => include_str!("../../../assets/icons/plus.svg"),
            Self::FolderPlus => include_str!("../../../assets/icons/folder-plus.svg"),
            Self::FilePlus => include_str!("../../../assets/icons/file-plus.svg"),
            Self::Refresh => include_str!("../../../assets/icons/refresh.svg"),
            Self::Collapse => include_str!("../../../assets/icons/collapse.svg"),
            Self::Sidebar => include_str!("../../../assets/icons/sidebar.svg"),
            Self::Sun => include_str!("../../../assets/icons/sun.svg"),
            Self::Moon => include_str!("../../../assets/icons/moon.svg"),
            Self::Minimize => include_str!("../../../assets/icons/minimize.svg"),
            Self::Maximize => include_str!("../../../assets/icons/maximize.svg"),
            Self::Restore => include_str!("../../../assets/icons/restore.svg"),
            Self::Folder => include_str!("../../../assets/icons/folder.svg"),
            Self::File => include_str!("../../../assets/icons/file.svg"),
            Self::Clock => include_str!("../../../assets/icons/clock.svg"),
            Self::Branch => include_str!("../../../assets/icons/branch.svg"),
            Self::Alert => include_str!("../../../assets/icons/alert.svg"),
            Self::Info => include_str!("../../../assets/icons/info.svg"),
            Self::Check => include_str!("../../../assets/icons/check.svg"),
            Self::ArrowRight => include_str!("../../../assets/icons/arrow-right.svg"),
            Self::ArrowUp => include_str!("../../../assets/icons/arrow-up.svg"),
            Self::ArrowDown => include_str!("../../../assets/icons/arrow-down.svg"),
            Self::Replace => include_str!("../../../assets/icons/replace.svg"),
            Self::Trash => include_str!("../../../assets/icons/trash.svg"),
            Self::Edit => include_str!("../../../assets/icons/edit.svg"),
            Self::CaseSensitive => include_str!("../../../assets/icons/case-sensitive.svg"),
            Self::Copy => include_str!("../../../assets/icons/copy.svg"),
            Self::Minus => include_str!("../../../assets/icons/minus.svg"),
            Self::Save => include_str!("../../../assets/icons/save.svg"),
            Self::Comment => include_str!("../../../assets/icons/comment.svg"),
            Self::Symbol => include_str!("../../../assets/icons/symbol.svg"),
            Self::Play => include_str!("../../../assets/icons/play.svg"),
            Self::Square => include_str!("../../../assets/icons/square.svg"),
            Self::Terminal => include_str!("../../../assets/icons/terminal.svg"),
            Self::Regex => include_str!("../../../assets/icons/regex.svg"),
            Self::Keyboard => include_str!("../../../assets/icons/keyboard.svg"),
            Self::Diff => include_str!("../../../assets/icons/diff.svg"),
        }
    }

    fn geometry(self) -> &'static IconGeometry {
        &icon_set()[self as usize]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IconStyle {
    pub color: Color32,
    /// Stroke width in pixels at a 16 px icon size; scales with the icon.
    pub stroke_width: f32,
}

impl IconStyle {
    pub fn new(color: Color32) -> Self {
        Self {
            color,
            stroke_width: 1.5,
        }
    }

    pub fn stroke(mut self, width: f32) -> Self {
        self.stroke_width = width;
        self
    }
}

/// Paint an SVG icon centered in `rect`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, style: IconStyle) {
    let size = rect.width().min(rect.height());
    if size <= 0.0 || !rect.is_finite() {
        return;
    }
    let scale = size / 24.0;
    let center = rect.center();
    let map = |x: f32, y: f32| pos2(center.x + (x - 12.0) * scale, center.y + (y - 12.0) * scale);
    let stroke_px = (style.stroke_width * (size / 16.0)).max(0.75);
    let stroke = Stroke::new(stroke_px, style.color);
    // Round caps on open paths keep the modern SVG feel. Skip them for
    // translucent watermarks so overlapping alpha never builds up into beads.
    let round_caps = style.color.a() >= 200;
    let cap_radius = stroke_px * 0.5;
    let geometry = icon.geometry();

    for path in &geometry.paths {
        if path.points.len() < 2 {
            continue;
        }
        let points: Vec<Pos2> = path.points.iter().map(|&(x, y)| map(x, y)).collect();
        if path.closed {
            painter.add(Shape::closed_line(points, stroke));
        } else {
            if round_caps {
                let first = points[0];
                let last = *points.last().expect("length checked above");
                painter.circle_filled(first, cap_radius, style.color);
                painter.circle_filled(last, cap_radius, style.color);
            }
            painter.add(Shape::line(points, stroke));
        }
    }

    for circle in &geometry.circles {
        let radius = circle.r * scale;
        if radius <= 0.0 {
            continue;
        }
        let center = map(circle.cx, circle.cy);
        if circle.filled {
            painter.circle_filled(center, radius, style.color);
        } else {
            painter.circle_stroke(center, radius, stroke);
        }
    }

    for rect in &geometry.rects {
        let min = map(rect.x, rect.y);
        let max = map(rect.x + rect.w, rect.y + rect.h);
        let mapped = Rect::from_min_max(min, max);
        let radius = (((rect.rx + rect.ry) * 0.5) * scale)
            .round()
            .clamp(0.0, 255.0) as u8;
        painter.rect_stroke(
            mapped,
            CornerRadius::same(radius),
            stroke,
            StrokeKind::Middle,
        );
    }
}

/// Convenience wrapper for the common case.
pub fn icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    paint_icon(painter, rect, icon, IconStyle::new(color));
}

/// Parse every bundled SVG once and cache the geometry in `Icon::ALL` order.
fn icon_set() -> &'static [IconGeometry] {
    static SET: OnceLock<Vec<IconGeometry>> = OnceLock::new();
    SET.get_or_init(|| {
        Icon::ALL
            .iter()
            .map(|icon| match parse_svg(icon.source()) {
                Ok(geometry) => geometry,
                Err(error) => {
                    debug_assert!(false, "invalid SVG for `{}`: {error}", icon.name());
                    IconGeometry::default()
                }
            })
            .collect()
    })
}
