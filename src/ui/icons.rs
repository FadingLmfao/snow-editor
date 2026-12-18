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

use std::sync::OnceLock;

use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2};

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
            Self::Snowflake => include_str!("../../assets/icons/snowflake.svg"),
            Self::Files => include_str!("../../assets/icons/files.svg"),
            Self::Search => include_str!("../../assets/icons/search.svg"),
            Self::Settings => include_str!("../../assets/icons/settings.svg"),
            Self::ChevronRight => include_str!("../../assets/icons/chevron-right.svg"),
            Self::ChevronDown => include_str!("../../assets/icons/chevron-down.svg"),
            Self::Close => include_str!("../../assets/icons/close.svg"),
            Self::Plus => include_str!("../../assets/icons/plus.svg"),
            Self::FolderPlus => include_str!("../../assets/icons/folder-plus.svg"),
            Self::FilePlus => include_str!("../../assets/icons/file-plus.svg"),
            Self::Refresh => include_str!("../../assets/icons/refresh.svg"),
            Self::Collapse => include_str!("../../assets/icons/collapse.svg"),
            Self::Sidebar => include_str!("../../assets/icons/sidebar.svg"),
            Self::Sun => include_str!("../../assets/icons/sun.svg"),
            Self::Moon => include_str!("../../assets/icons/moon.svg"),
            Self::Minimize => include_str!("../../assets/icons/minimize.svg"),
            Self::Maximize => include_str!("../../assets/icons/maximize.svg"),
            Self::Restore => include_str!("../../assets/icons/restore.svg"),
            Self::Folder => include_str!("../../assets/icons/folder.svg"),
            Self::File => include_str!("../../assets/icons/file.svg"),
            Self::Clock => include_str!("../../assets/icons/clock.svg"),
            Self::Branch => include_str!("../../assets/icons/branch.svg"),
            Self::Alert => include_str!("../../assets/icons/alert.svg"),
            Self::Info => include_str!("../../assets/icons/info.svg"),
            Self::Check => include_str!("../../assets/icons/check.svg"),
            Self::ArrowRight => include_str!("../../assets/icons/arrow-right.svg"),
            Self::ArrowUp => include_str!("../../assets/icons/arrow-up.svg"),
            Self::ArrowDown => include_str!("../../assets/icons/arrow-down.svg"),
            Self::Replace => include_str!("../../assets/icons/replace.svg"),
            Self::Trash => include_str!("../../assets/icons/trash.svg"),
            Self::Edit => include_str!("../../assets/icons/edit.svg"),
            Self::CaseSensitive => include_str!("../../assets/icons/case-sensitive.svg"),
            Self::Copy => include_str!("../../assets/icons/copy.svg"),
            Self::Minus => include_str!("../../assets/icons/minus.svg"),
            Self::Save => include_str!("../../assets/icons/save.svg"),
            Self::Comment => include_str!("../../assets/icons/comment.svg"),
            Self::Symbol => include_str!("../../assets/icons/symbol.svg"),
            Self::Play => include_str!("../../assets/icons/play.svg"),
            Self::Square => include_str!("../../assets/icons/square.svg"),
            Self::Terminal => include_str!("../../assets/icons/terminal.svg"),
            Self::Regex => include_str!("../../assets/icons/regex.svg"),
            Self::Keyboard => include_str!("../../assets/icons/keyboard.svg"),
            Self::Diff => include_str!("../../assets/icons/diff.svg"),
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

// -------------------------------------------------------------------------
// Parsed SVG geometry
// -------------------------------------------------------------------------

#[derive(Debug, Default)]
struct IconGeometry {
    paths: Vec<PathShape>,
    circles: Vec<CircleShape>,
    rects: Vec<RectShape>,
}

#[derive(Clone, Debug)]
struct PathShape {
    points: Vec<(f32, f32)>,
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
struct CircleShape {
    cx: f32,
    cy: f32,
    r: f32,
    filled: bool,
}

#[derive(Clone, Copy, Debug)]
struct RectShape {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rx: f32,
    ry: f32,
}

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

fn parse_svg(source: &str) -> Result<IconGeometry, String> {
    let mut geometry = IconGeometry::default();
    let mut index = 0usize;
    while let Some(relative) = source[index..].find('<') {
        let start = index + relative + 1;
        let Some(close_rel) = source[start..].find('>') else {
            return Err("unterminated tag".to_owned());
        };
        let close = start + close_rel;
        let tag = source[start..close].trim();
        index = close + 1;
        if tag.is_empty() || tag.starts_with('/') || tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let self_closing = tag.ends_with('/');
        let tag = tag.trim_end_matches('/').trim();
        let mut split = tag.splitn(2, |c: char| c.is_ascii_whitespace());
        let name = split.next().unwrap_or("");
        let attributes = split.next().unwrap_or("");
        match name {
            "path" => {
                let d = attribute(attributes, "d").ok_or_else(|| "path without d".to_owned())?;
                if is_filled_only(attributes)? {
                    return Err("filled paths are not supported".to_owned());
                }
                parse_path_data(d, &mut geometry.paths)?;
            }
            "circle" => {
                let cx = number_attribute(attributes, "cx")?.unwrap_or(0.0);
                let cy = number_attribute(attributes, "cy")?.unwrap_or(0.0);
                let r = number_attribute(attributes, "r")?
                    .ok_or_else(|| "circle without r".to_owned())?;
                geometry.circles.push(CircleShape {
                    cx,
                    cy,
                    r,
                    filled: is_filled_only(attributes)?,
                });
            }
            "rect" => {
                if is_filled_only(attributes)? {
                    return Err("filled rects are not supported".to_owned());
                }
                let x = number_attribute(attributes, "x")?.unwrap_or(0.0);
                let y = number_attribute(attributes, "y")?.unwrap_or(0.0);
                let w = number_attribute(attributes, "width")?
                    .ok_or_else(|| "rect without width".to_owned())?;
                let h = number_attribute(attributes, "height")?
                    .ok_or_else(|| "rect without height".to_owned())?;
                let rx = number_attribute(attributes, "rx")?.unwrap_or(0.0);
                let ry = number_attribute(attributes, "ry")?.unwrap_or(rx);
                geometry.rects.push(RectShape { x, y, w, h, rx, ry });
            }
            "line" => {
                let x1 = number_attribute(attributes, "x1")?.unwrap_or(0.0);
                let y1 = number_attribute(attributes, "y1")?.unwrap_or(0.0);
                let x2 = number_attribute(attributes, "x2")?.unwrap_or(0.0);
                let y2 = number_attribute(attributes, "y2")?.unwrap_or(0.0);
                geometry.paths.push(PathShape {
                    points: vec![(x1, y1), (x2, y2)],
                    closed: false,
                });
            }
            "polyline" | "polygon" => {
                let points = attribute(attributes, "points")
                    .ok_or_else(|| "polyline without points".to_owned())?;
                let numbers = parse_number_list(points)?;
                let mut parsed = Vec::with_capacity(numbers.len() / 2);
                for pair in numbers.chunks_exact(2) {
                    parsed.push((pair[0], pair[1]));
                }
                geometry.paths.push(PathShape {
                    points: parsed,
                    closed: name == "polygon",
                });
            }
            // The root <svg> element and any metadata are ignored.
            _ => {
                let _ = self_closing;
            }
        }
    }
    Ok(geometry)
}

fn is_filled_only(attributes: &str) -> Result<bool, String> {
    let fill = attribute(attributes, "fill");
    let stroke = attribute(attributes, "stroke");
    Ok(fill == Some("currentColor") && stroke == Some("none"))
}

fn attribute<'a>(attributes: &'a str, wanted: &str) -> Option<&'a str> {
    let bytes = attributes.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let name_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'=' {
            index += 1;
        }
        if name_start == index {
            break;
        }
        let name = &attributes[name_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let quote = bytes[index];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        let value = &attributes[value_start..index];
        index += 1;
        if name == wanted {
            return Some(value);
        }
    }
    None
}

fn number_attribute(attributes: &str, name: &str) -> Result<Option<f32>, String> {
    let Some(value) = attribute(attributes, name) else {
        return Ok(None);
    };
    value
        .trim()
        .parse::<f32>()
        .map(Some)
        .map_err(|_| format!("invalid number `{value}` for {name}"))
}

fn parse_number_list(input: &str) -> Result<Vec<f32>, String> {
    let mut parser = NumberReader {
        input: input.as_bytes(),
        pos: 0,
    };
    let mut numbers = Vec::new();
    loop {
        parser.skip_separators();
        if parser.pos >= parser.input.len() {
            break;
        }
        numbers.push(parser.read_number()?);
    }
    Ok(numbers)
}

// -------------------------------------------------------------------------
// Path data (`d="..."`) parser
// -------------------------------------------------------------------------

struct NumberReader<'a> {
    input: &'a [u8],
    pos: usize,
}

impl NumberReader<'_> {
    fn skip_separators(&mut self) {
        while self.pos < self.input.len()
            && (self.input[self.pos].is_ascii_whitespace() || self.input[self.pos] == b',')
        {
            self.pos += 1;
        }
    }

    fn peek_command(&mut self) -> Option<u8> {
        self.skip_separators();
        self.input
            .get(self.pos)
            .copied()
            .filter(u8::is_ascii_alphabetic)
    }

    fn read_number(&mut self) -> Result<f32, String> {
        self.skip_separators();
        let start = self.pos;
        if self
            .input
            .get(self.pos)
            .is_some_and(|byte| matches!(byte, b'+' | b'-'))
        {
            self.pos += 1;
        }
        let mut digits = false;
        while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
            digits = true;
            self.pos += 1;
        }
        if self.input.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
                digits = true;
                self.pos += 1;
            }
        }
        if !digits {
            return Err(format!("expected a number at byte {}", self.pos));
        }
        if self
            .input
            .get(self.pos)
            .is_some_and(|byte| matches!(byte, b'e' | b'E'))
        {
            let exponent_start = self.pos;
            self.pos += 1;
            if self
                .input
                .get(self.pos)
                .is_some_and(|byte| matches!(byte, b'+' | b'-'))
            {
                self.pos += 1;
            }
            let mut exponent_digits = false;
            while self.input.get(self.pos).is_some_and(u8::is_ascii_digit) {
                exponent_digits = true;
                self.pos += 1;
            }
            if !exponent_digits {
                self.pos = exponent_start;
            }
        }
        let text = std::str::from_utf8(&self.input[start..self.pos])
            .map_err(|_| "non-UTF-8 path data".to_owned())?;
        text.parse::<f32>()
            .map_err(|_| format!("invalid number `{text}`"))
    }

    fn read_flag(&mut self) -> Result<bool, String> {
        self.skip_separators();
        match self.input.get(self.pos) {
            Some(b'0') => {
                self.pos += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.pos += 1;
                Ok(true)
            }
            _ => Err(format!("expected an arc flag at byte {}", self.pos)),
        }
    }
}

fn parse_path_data(data: &str, output: &mut Vec<PathShape>) -> Result<(), String> {
    let mut reader = NumberReader {
        input: data.as_bytes(),
        pos: 0,
    };
    let mut command: Option<u8> = None;
    let mut current = (0.0_f32, 0.0_f32);
    let mut subpath_start = current;
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut cubic_control: Option<(f32, f32)> = None;
    let mut quadratic_control: Option<(f32, f32)> = None;

    let flush = |points: &mut Vec<(f32, f32)>, closed: bool, output: &mut Vec<PathShape>| {
        if points.len() >= 2 {
            output.push(PathShape {
                points: std::mem::take(points),
                closed,
            });
        } else {
            points.clear();
        }
    };

    loop {
        reader.skip_separators();
        if reader.pos >= reader.input.len() {
            break;
        }
        if let Some(next) = reader.peek_command() {
            reader.pos += 1;
            command = Some(next);
        }
        let Some(active) = command else {
            return Err("path data must start with a command".to_owned());
        };
        let relative = active.is_ascii_lowercase();
        let upper = active.to_ascii_uppercase();
        let map = |x: f32, y: f32, current: (f32, f32)| {
            if relative {
                (current.0 + x, current.1 + y)
            } else {
                (x, y)
            }
        };
        match upper {
            b'M' => {
                let x = reader.read_number()?;
                let y = reader.read_number()?;
                if !points.is_empty() {
                    flush(&mut points, false, output);
                }
                current = map(x, y, current);
                subpath_start = current;
                points.push(current);
                cubic_control = None;
                quadratic_control = None;
                // Following pairs are implicit line-tos.
                command = Some(if relative { b'l' } else { b'L' });
            }
            b'L' => {
                let x = reader.read_number()?;
                let y = reader.read_number()?;
                current = map(x, y, current);
                points.push(current);
                cubic_control = None;
                quadratic_control = None;
            }
            b'H' => {
                let x = reader.read_number()?;
                current.0 = if relative { current.0 + x } else { x };
                points.push(current);
                cubic_control = None;
                quadratic_control = None;
            }
            b'V' => {
                let y = reader.read_number()?;
                current.1 = if relative { current.1 + y } else { y };
                points.push(current);
                cubic_control = None;
                quadratic_control = None;
            }
            b'C' => {
                let c1 = map(reader.read_number()?, reader.read_number()?, current);
                let c2 = map(reader.read_number()?, reader.read_number()?, current);
                let end = map(reader.read_number()?, reader.read_number()?, current);
                sample_cubic(current, c1, c2, end, &mut points);
                cubic_control = Some(c2);
                quadratic_control = None;
                current = end;
            }
            b'S' => {
                let c1 = match cubic_control {
                    Some(control) => (2.0 * current.0 - control.0, 2.0 * current.1 - control.1),
                    None => current,
                };
                let c2 = map(reader.read_number()?, reader.read_number()?, current);
                let end = map(reader.read_number()?, reader.read_number()?, current);
                sample_cubic(current, c1, c2, end, &mut points);
                cubic_control = Some(c2);
                quadratic_control = None;
                current = end;
            }
            b'Q' => {
                let control = map(reader.read_number()?, reader.read_number()?, current);
                let end = map(reader.read_number()?, reader.read_number()?, current);
                sample_quadratic(current, control, end, &mut points);
                quadratic_control = Some(control);
                cubic_control = None;
                current = end;
            }
            b'T' => {
                let control = match quadratic_control {
                    Some(previous) => (2.0 * current.0 - previous.0, 2.0 * current.1 - previous.1),
                    None => current,
                };
                let end = map(reader.read_number()?, reader.read_number()?, current);
                sample_quadratic(current, control, end, &mut points);
                quadratic_control = Some(control);
                cubic_control = None;
                current = end;
            }
            b'A' => {
                let rx = reader.read_number()?;
                let ry = reader.read_number()?;
                let rotation = reader.read_number()?;
                let large_arc = reader.read_flag()?;
                let sweep = reader.read_flag()?;
                let end = map(reader.read_number()?, reader.read_number()?, current);
                sample_arc(
                    current,
                    rx,
                    ry,
                    rotation,
                    large_arc,
                    sweep,
                    end,
                    &mut points,
                );
                current = end;
                cubic_control = None;
                quadratic_control = None;
            }
            b'Z' => {
                flush(&mut points, true, output);
                current = subpath_start;
                cubic_control = None;
                quadratic_control = None;
                command = None;
            }
            other => {
                return Err(format!("unsupported path command `{}`", other as char));
            }
        }
    }
    flush(&mut points, false, output);
    Ok(())
}

fn sample_cubic(
    start: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    end: (f32, f32),
    output: &mut Vec<(f32, f32)>,
) {
    let length = distance(start, c1) + distance(c1, c2) + distance(c2, end);
    let steps = ((length / 2.0).ceil() as usize).clamp(6, 36);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * u * start.0
            + 3.0 * u * u * t * c1.0
            + 3.0 * u * t * t * c2.0
            + t * t * t * end.0;
        let y = u * u * u * start.1
            + 3.0 * u * u * t * c1.1
            + 3.0 * u * t * t * c2.1
            + t * t * t * end.1;
        output.push((x, y));
    }
}

fn sample_quadratic(
    start: (f32, f32),
    control: (f32, f32),
    end: (f32, f32),
    output: &mut Vec<(f32, f32)>,
) {
    let length = distance(start, control) + distance(control, end);
    let steps = ((length / 2.0).ceil() as usize).clamp(4, 28);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * start.0 + 2.0 * u * t * control.0 + t * t * end.0;
        let y = u * u * start.1 + 2.0 * u * t * control.1 + t * t * end.1;
        output.push((x, y));
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_arc(
    start: (f32, f32),
    rx: f32,
    ry: f32,
    rotation_deg: f32,
    large_arc: bool,
    sweep: bool,
    end: (f32, f32),
    output: &mut Vec<(f32, f32)>,
) {
    // Endpoint-to-center parameterisation (SVG 1.1 implementation notes).
    if (start.0 - end.0).abs() < f32::EPSILON && (start.1 - end.1).abs() < f32::EPSILON {
        return;
    }
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    if rx < f32::EPSILON || ry < f32::EPSILON {
        output.push(end);
        return;
    }
    let phi = rotation_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (start.0 - end.0) * 0.5;
    let dy = (start.1 - end.1) * 0.5;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let numerator = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let denominator = rx2 * y1p2 + ry2 * x1p2;
    let coefficient = if denominator < f32::EPSILON {
        0.0
    } else {
        let sign = if large_arc != sweep { 1.0 } else { -1.0 };
        sign * (numerator / denominator).sqrt()
    };
    let cxp = coefficient * rx * y1p / ry;
    let cyp = -coefficient * ry * x1p / rx;
    let cx = cos_phi * cxp - sin_phi * cyp + (start.0 + end.0) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (start.1 + end.1) * 0.5;
    let vector_angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let length = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        if length < f32::EPSILON {
            0.0
        } else {
            (dot / length).clamp(-1.0, 1.0).acos()
        }
    };
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let mut theta1 = vector_angle(1.0, 0.0, ux, uy);
    if uy < 0.0 {
        theta1 = -theta1;
    }
    let mut delta = vector_angle(ux, uy, vx, vy);
    if ux * vy - uy * vx < 0.0 {
        delta = -delta;
    }
    if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    } else if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    }
    let steps = ((delta.abs() / (std::f32::consts::PI / 16.0)).ceil() as usize).clamp(4, 48);
    for step in 1..=steps {
        let angle = theta1 + delta * (step as f32 / steps as f32);
        let (sin_t, cos_t) = angle.sin_cos();
        let x = cx + cos_phi * rx * cos_t - sin_phi * ry * sin_t;
        let y = cy + sin_phi * rx * cos_t + cos_phi * ry * sin_t;
        output.push((x, y));
    }
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_builder_is_chainable() {
        let style = IconStyle::new(Color32::WHITE).stroke(1.25);
        assert_eq!(style.stroke_width, 1.25);
        assert_eq!(style.color, Color32::WHITE);
    }

    #[test]
    fn icon_table_matches_enum_indices() {
        assert_eq!(Icon::ALL.len(), 43);
        for (index, icon) in Icon::ALL.iter().enumerate() {
            assert_eq!(*icon as usize, index, "{} is out of order", icon.name());
        }
    }

    #[test]
    fn every_svg_asset_parses_and_has_geometry() {
        for icon in Icon::ALL {
            let source = icon.source();
            assert!(
                source.contains("<svg") && source.contains("</svg>"),
                "{} is not an SVG document",
                icon.name()
            );
            assert!(
                source.contains("currentColor"),
                "{} must be themeable",
                icon.name()
            );
            let geometry = parse_svg(source)
                .unwrap_or_else(|error| panic!("{} failed to parse: {error}", icon.name()));
            let has_shapes = !geometry.paths.is_empty()
                || !geometry.circles.is_empty()
                || !geometry.rects.is_empty();
            assert!(has_shapes, "{} parsed to no geometry", icon.name());
            for path in &geometry.paths {
                assert!(
                    path.points.len() >= 2,
                    "{} has a degenerate path",
                    icon.name()
                );
                for &(x, y) in &path.points {
                    assert!(
                        x.is_finite() && y.is_finite(),
                        "{} produced a non-finite point",
                        icon.name()
                    );
                    assert!(
                        (-40.0..=64.0).contains(&x) && (-40.0..=64.0).contains(&y),
                        "{} produced an out-of-range point ({x}, {y})",
                        icon.name()
                    );
                }
            }
        }
    }

    #[test]
    fn svg_parser_supports_shapes_and_path_commands() {
        let svg = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor">
            <path d="M2 12h20M12 2v20M4 18l4-4c1-1 2-1 3 0s2 1 3 0q2-2 4 0t4 0a4 4 0 0 1-4 4z"/>
            <circle cx="12" cy="8" r="1" fill="currentColor" stroke="none"/>
            <circle cx="19" cy="5" r="2"/>
            <rect x="3" y="4" width="8" height="6" rx="2"/>
            <line x1="1" y1="1" x2="2" y2="2"/>
            <polyline points="1,2 3,4 5,6"/>
            <polygon points="6,7 8,9 10,11"/>
        </svg>"#;
        let geometry = parse_svg(svg).unwrap();
        assert_eq!(geometry.circles.len(), 2);
        assert!(geometry.circles[0].filled);
        assert!(!geometry.circles[1].filled);
        assert_eq!(geometry.rects.len(), 1);
        assert_eq!(geometry.rects[0].rx, 2.0);
        assert!(geometry.paths.len() >= 5);
        // Arcs are sampled into many points and closed paths are marked.
        let arc_path = geometry
            .paths
            .iter()
            .find(|path| path.closed)
            .expect("closed path");
        assert!(arc_path.points.len() > 8);
        let polygon = geometry
            .paths
            .iter()
            .find(|path| path.points.len() == 3 && path.closed)
            .expect("polygon");
        assert_eq!(polygon.points[0], (6.0, 7.0));
    }

    #[test]
    fn relative_commands_and_arcs_stay_inside_the_viewbox() {
        let svg = r#"<svg><path d="m12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z"/></svg>"#;
        let geometry = parse_svg(svg).unwrap();
        let path = &geometry.paths[0];
        assert!(path.closed);
        assert!(path.points.len() >= 12);
        for &(x, y) in &path.points {
            assert!((1.0..=23.0).contains(&x), "x={x}");
            assert!((1.0..=23.0).contains(&y), "y={y}");
        }
    }
}
