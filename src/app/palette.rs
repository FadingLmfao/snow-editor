//! Command palette, quick-open file finder and modal dialogs.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Event, Frame, Id, Key, Margin, Rect,
    Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::commands::{self, COMMANDS, CommandDef, CommandId};
use super::widgets::{self, ButtonKind, DIALOG_INPUT_ID, PALETTE_INPUT_ID};
use super::{
    PendingClose, SaveOutcome, SnowApp, TITLEBAR_HEIGHT, WorkspaceState, displayable_path,
};
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, mono, sans};
use crate::workspace::fuzzy_match;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaletteMode {
    Files,
    Commands,
    Symbols,
    Tasks,
}

#[derive(Clone, PartialEq, Eq)]
struct PaletteCacheKey {
    mode: PaletteMode,
    query: String,
    generation: u64,
    open_tabs: Vec<PathBuf>,
    active_document: Option<(u64, u64)>,
}

enum PaletteEntry {
    Command {
        definition: &'static CommandDef,
        score: i32,
        indices: Vec<usize>,
    },
    File {
        path: PathBuf,
        display: String,
        indices: Vec<usize>,
    },
    Symbol {
        name: String,
        kind: crate::syntax::symbols::SymbolKind,
        line: usize,
        column: usize,
        score: i32,
        indices: Vec<usize>,
    },
    Task {
        index: usize,
        label: String,
        command: String,
        score: i32,
        indices: Vec<usize>,
    },
}

pub(super) struct PaletteState {
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    pub needs_focus: bool,
    entries: Vec<PaletteEntry>,
    cache_key: Option<PaletteCacheKey>,
}

impl PaletteState {
    pub(super) fn new(mode: PaletteMode) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            needs_focus: true,
            entries: Vec::new(),
            cache_key: None,
        }
    }

    fn effective_mode(&self) -> PaletteMode {
        if self.query.starts_with('>') {
            PaletteMode::Commands
        } else if self.query.starts_with('@') {
            PaletteMode::Symbols
        } else {
            self.mode
        }
    }

    fn refresh(
        &mut self,
        workspace: Option<&WorkspaceState>,
        tabs: &[super::Tab],
        active_tab: Option<usize>,
        generation: u64,
        task_config: &crate::tasks::config::TaskConfig,
    ) {
        let effective_mode = self.effective_mode();
        let open_tabs: Vec<PathBuf> = tabs
            .iter()
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let active_document = active_tab
            .and_then(|index| tabs.get(index))
            .map(|tab| (tab.id, tab.doc.version()));
        let key = PaletteCacheKey {
            mode: effective_mode,
            query: self.query.clone(),
            generation,
            open_tabs: open_tabs.clone(),
            active_document,
        };
        if self.cache_key.as_ref() == Some(&key) {
            return;
        }
        let query_changed = self
            .cache_key
            .as_ref()
            .is_none_or(|old| old.mode != key.mode || old.query != key.query);
        let raw_query = self
            .query
            .strip_prefix('>')
            .or_else(|| self.query.strip_prefix('@'))
            .unwrap_or(self.query.as_str());
        let entries = match effective_mode {
            PaletteMode::Commands => build_command_entries(raw_query),
            PaletteMode::Files => build_file_entries(raw_query, workspace, &open_tabs),
            PaletteMode::Symbols => active_tab
                .and_then(|index| tabs.get(index))
                .map(|tab| build_symbol_entries(raw_query, tab.language, tab.doc.text()))
                .unwrap_or_default(),
            PaletteMode::Tasks => build_task_entries(raw_query, task_config),
        };
        self.entries = entries;
        if query_changed || self.entries.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.entries.len() - 1);
        }
        self.cache_key = Some(key);
    }
}

fn build_command_entries(query: &str) -> Vec<PaletteEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return COMMANDS
            .iter()
            .map(|definition| PaletteEntry::Command {
                definition,
                score: 0,
                indices: Vec::new(),
            })
            .collect();
    }
    let mut scored: Vec<PaletteEntry> = Vec::new();
    let lowercase_query = trimmed.to_lowercase();
    for definition in COMMANDS {
        if let Some(found) = fuzzy_match(trimmed, definition.label) {
            scored.push(PaletteEntry::Command {
                definition,
                score: found.score + 20,
                indices: found.indices,
            });
        } else if definition.label.to_lowercase().contains(&lowercase_query) {
            scored.push(PaletteEntry::Command {
                definition,
                score: 10,
                indices: Vec::new(),
            });
        } else if definition
            .keywords
            .to_lowercase()
            .contains(&lowercase_query)
            || definition
                .category
                .to_lowercase()
                .starts_with(&lowercase_query)
        {
            scored.push(PaletteEntry::Command {
                definition,
                score: 5,
                indices: Vec::new(),
            });
        }
    }
    scored.sort_by(|left, right| {
        let key = |entry: &PaletteEntry| match entry {
            PaletteEntry::Command {
                definition, score, ..
            } => (-*score, definition.label),
            PaletteEntry::File { .. } | PaletteEntry::Symbol { .. } | PaletteEntry::Task { .. } => {
                (0, "")
            }
        };
        key(left).cmp(&key(right))
    });
    scored.truncate(60);
    scored
}

fn build_task_entries(
    query: &str,
    task_config: &crate::tasks::config::TaskConfig,
) -> Vec<PaletteEntry> {
    let trimmed = query.trim();
    let lowercase_query = trimmed.to_lowercase();
    let mut scored: Vec<PaletteEntry> = Vec::new();
    for (index, definition) in task_config.tasks.iter().enumerate() {
        let command = definition.command_line();
        if trimmed.is_empty() {
            scored.push(PaletteEntry::Task {
                index,
                label: definition.label.clone(),
                command,
                score: 0,
                indices: Vec::new(),
            });
        } else if let Some(found) = fuzzy_match(trimmed, &definition.label) {
            scored.push(PaletteEntry::Task {
                index,
                label: definition.label.clone(),
                command,
                score: found.score + 20,
                indices: found.indices,
            });
        } else if definition.label.to_lowercase().contains(&lowercase_query) {
            scored.push(PaletteEntry::Task {
                index,
                label: definition.label.clone(),
                command,
                score: 10,
                indices: Vec::new(),
            });
        } else if command.to_lowercase().contains(&lowercase_query) {
            scored.push(PaletteEntry::Task {
                index,
                label: definition.label.clone(),
                command,
                score: 5,
                indices: Vec::new(),
            });
        }
    }
    scored.sort_by(|left, right| {
        let key = |entry: &PaletteEntry| match entry {
            PaletteEntry::Task { index, score, .. } => (-*score, *index),
            _ => (0, 0),
        };
        key(left).cmp(&key(right))
    });
    scored.truncate(60);
    scored
}

fn build_file_entries(
    query: &str,
    workspace: Option<&WorkspaceState>,
    open_tabs: &[PathBuf],
) -> Vec<PaletteEntry> {
    let Some(workspace) = workspace else {
        return Vec::new();
    };
    let index = &workspace.index;
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut entries: Vec<PaletteEntry> = Vec::new();
        let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for path in open_tabs.iter().chain(index.files.iter()) {
            if entries.len() >= 40 {
                break;
            }
            if !seen.insert(path.clone()) {
                continue;
            }
            let display = if path.starts_with(&index.root) {
                index.relative(path)
            } else {
                displayable_path(path).display().to_string()
            };
            if display.is_empty() {
                continue;
            }
            entries.push(PaletteEntry::File {
                path: path.clone(),
                display,
                indices: Vec::new(),
            });
        }
        return entries;
    }
    let mut scored: Vec<(i32, PaletteEntry)> = Vec::new();
    for path in &index.files {
        let display = index.relative(path);
        if let Some(found) = fuzzy_match(trimmed, &display) {
            scored.push((
                found.score,
                PaletteEntry::File {
                    path: path.clone(),
                    display,
                    indices: found.indices,
                },
            ));
        }
    }
    scored.sort_by(|left, right| {
        right.0.cmp(&left.0).then_with(|| {
            let left_display = match &left.1 {
                PaletteEntry::File { display, .. } => display,
                _ => "",
            };
            let right_display = match &right.1 {
                PaletteEntry::File { display, .. } => display,
                _ => "",
            };
            left_display
                .len()
                .cmp(&right_display.len())
                .then_with(|| left_display.cmp(right_display))
        })
    });
    scored.truncate(60);
    scored.into_iter().map(|(_, entry)| entry).collect()
}

fn build_symbol_entries(query: &str, language: Language, text: &str) -> Vec<PaletteEntry> {
    use crate::syntax::symbols::symbols_for;
    let symbols = symbols_for(language, text);
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return symbols
            .into_iter()
            .map(|symbol| PaletteEntry::Symbol {
                name: symbol.name,
                kind: symbol.kind,
                line: symbol.line,
                column: symbol.column,
                score: 0,
                indices: Vec::new(),
            })
            .collect();
    }
    let mut scored: Vec<PaletteEntry> = Vec::new();
    let lowercase_query = trimmed.to_lowercase();
    for symbol in symbols {
        if let Some(found) = fuzzy_match(trimmed, &symbol.name) {
            scored.push(PaletteEntry::Symbol {
                name: symbol.name,
                kind: symbol.kind,
                line: symbol.line,
                column: symbol.column,
                score: found.score + 20,
                indices: found.indices,
            });
        } else if symbol.name.to_lowercase().contains(&lowercase_query) {
            scored.push(PaletteEntry::Symbol {
                name: symbol.name,
                kind: symbol.kind,
                line: symbol.line,
                column: symbol.column,
                score: 10,
                indices: Vec::new(),
            });
        }
    }
    scored.sort_by(|left, right| {
        let key = |entry: &PaletteEntry| -> (i32, String) {
            match entry {
                PaletteEntry::Symbol { name, score, .. } => (-*score, name.clone()),
                _ => (0, String::new()),
            }
        };
        key(left).cmp(&key(right))
    });
    scored.truncate(80);
    scored
}

fn command_icon(definition: &CommandDef) -> Icon {
    use CommandId::*;
    match definition.id {
        NewTextFile => Icon::FilePlus,
        OpenFile => Icon::File,
        OpenFolder => Icon::Folder,
        Save => Icon::Save,
        SaveAs => Icon::Edit,
        SaveAll => Icon::Save,
        RevertFile => Icon::Refresh,
        CloseTab => Icon::Close,
        QuickOpen => Icon::Search,
        CommandPalette => Icon::Snowflake,
        Find => Icon::Search,
        Replace => Icon::Replace,
        GoToLine => Icon::ArrowRight,
        ShowExplorer => Icon::Files,
        SearchInFiles => Icon::Search,
        ToggleSidebar => Icon::Sidebar,
        ToggleTheme => Icon::Sun,
        IncreaseFontSize => Icon::Plus,
        DecreaseFontSize => Icon::Minus,
        ResetFontSize => Icon::Refresh,
        ReloadFolder => Icon::Refresh,
        OpenSettings => Icon::Settings,
        KeyboardShortcuts => Icon::Info,
        ToggleLineComment => Icon::Comment,
        MoveLineUp => Icon::ArrowUp,
        MoveLineDown => Icon::ArrowDown,
        DuplicateLine => Icon::Copy,
        GoToSymbol => Icon::Symbol,
        RunDefaultTask | RunCargoCheck | RunCargoTest | RunCargoRun | RunCurrentFile => Icon::Play,
        RunWorkspaceTask => Icon::Play,
        StopTask => Icon::Square,
        ToggleOutput => Icon::Terminal,
        OpenConsole => Icon::Terminal,
        ClearOutput => Icon::Trash,
        ShowGit => Icon::Branch,
        RefreshGit => Icon::Refresh,
        ShowDiff => Icon::Diff,
    }
}

/// Build a single-line LayoutJob that highlights fuzzy-match byte indices.
#[allow(clippy::too_many_arguments)]
fn highlighted_label_job(
    text: &str,
    indices: &[usize],
    base_color: Color32,
    matched_color: Color32,
    prefix_end: usize,
    prefix_color: Color32,
    font: egui::FontId,
    max_width: f32,
) -> LayoutJob {
    let mut matched = vec![false; text.len()];
    for &index in indices {
        if let Some(character) = text.get(index..).and_then(|rest| rest.chars().next()) {
            for flag in &mut matched[index..index + character.len_utf8()] {
                *flag = true;
            }
        }
    }
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let mut run_start = 0usize;
    let mut run_matched = false;
    let mut run_prefix = true;
    let flush =
        |job: &mut LayoutJob, start: usize, end: usize, is_matched: bool, is_prefix: bool| {
            if start >= end {
                return;
            }
            let color = if is_matched {
                matched_color
            } else if is_prefix {
                prefix_color
            } else {
                base_color
            };
            job.append(
                &text[start..end],
                0.0,
                TextFormat::simple(font.clone(), color),
            );
        };
    for (index, character) in text.char_indices() {
        let is_matched = matched[index];
        let is_prefix = index < prefix_end;
        if index == 0 {
            run_start = 0;
            run_matched = is_matched;
            run_prefix = is_prefix;
        } else if is_matched != run_matched || is_prefix != run_prefix {
            flush(&mut job, run_start, index, run_matched, run_prefix);
            run_start = index;
            run_matched = is_matched;
            run_prefix = is_prefix;
        }
        let _ = character;
    }
    flush(&mut job, run_start, text.len(), run_matched, run_prefix);
    job
}

// -------------------------------------------------------------------------
// Palette overlay
// -------------------------------------------------------------------------

impl SnowApp {
    pub(super) fn show_palette_overlay(&mut self, ctx: &egui::Context) {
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

// -------------------------------------------------------------------------
// Dialogs
// -------------------------------------------------------------------------

pub(super) enum PathPurpose {
    OpenFolder,
    OpenFile,
    SaveAsTab(usize),
}

pub(super) enum Dialog {
    Unsaved {
        tab_id: u64,
        pending: PendingClose,
        name: String,
        error: Option<String>,
    },
    NewEntry {
        parent: PathBuf,
        is_dir: bool,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
    Rename {
        target: PathBuf,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
    Delete {
        target: PathBuf,
        is_dir: bool,
        error: Option<String>,
    },
    Revert {
        tab_id: u64,
        name: String,
        error: Option<String>,
    },
    ReplaceAll {
        query: String,
        replacement: String,
        case_sensitive: bool,
        use_regex: bool,
        hits: usize,
        files: usize,
    },
    GitCommit {
        message: String,
        needs_focus: bool,
        error: Option<String>,
    },
    GoToLine {
        input: String,
        error: Option<String>,
        needs_focus: bool,
        line_count: usize,
    },
    Shortcuts,
    PathPrompt {
        purpose: PathPurpose,
        input: String,
        error: Option<String>,
        needs_focus: bool,
    },
}

impl Dialog {
    pub(super) fn unsaved(tab_id: u64, pending: PendingClose, name: String) -> Self {
        Self::Unsaved {
            tab_id,
            pending,
            name,
            error: None,
        }
    }

    pub(super) fn new_entry(parent: PathBuf, is_dir: bool) -> Self {
        Self::NewEntry {
            parent,
            is_dir,
            input: String::new(),
            error: None,
            needs_focus: true,
        }
    }

    pub(super) fn rename(target: PathBuf, current_name: &str) -> Self {
        Self::Rename {
            target,
            input: current_name.to_owned(),
            error: None,
            needs_focus: true,
        }
    }

    pub(super) fn delete(target: PathBuf, is_dir: bool) -> Self {
        Self::Delete {
            target,
            is_dir,
            error: None,
        }
    }

    pub(super) fn path_prompt(purpose: PathPurpose, input: String) -> Self {
        Self::PathPrompt {
            purpose,
            input,
            error: None,
            needs_focus: true,
        }
    }
}

impl SnowApp {
    pub(super) fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.suppress_editor_input = true;
        match dialog {
            Dialog::Unsaved {
                tab_id,
                pending,
                name,
                error,
            } => self.show_unsaved_dialog(ctx, tab_id, pending, name, error),
            Dialog::NewEntry {
                parent,
                is_dir,
                input,
                error,
                needs_focus,
            } => self.show_new_entry_dialog(ctx, parent, is_dir, input, error, needs_focus),
            Dialog::Rename {
                target,
                input,
                error,
                needs_focus,
            } => self.show_rename_dialog(ctx, target, input, error, needs_focus),
            Dialog::Delete {
                target,
                is_dir,
                error,
            } => self.show_delete_dialog(ctx, target, is_dir, error),
            Dialog::Revert {
                tab_id,
                name,
                error,
            } => self.show_revert_dialog(ctx, tab_id, name, error),
            Dialog::ReplaceAll {
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            } => self.show_replace_all_dialog(
                ctx,
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            ),
            Dialog::GitCommit {
                message,
                needs_focus,
                error,
            } => self.show_git_commit_dialog(ctx, message, needs_focus, error),
            Dialog::GoToLine {
                input,
                error,
                needs_focus,
                line_count,
            } => self.show_goto_line_dialog(ctx, input, error, needs_focus, line_count),
            Dialog::Shortcuts => self.show_shortcuts_dialog(ctx),
            Dialog::PathPrompt {
                purpose,
                input,
                error,
                needs_focus,
            } => self.show_path_prompt_dialog(ctx, purpose, input, error, needs_focus),
        }
        if self.dialog.is_some() {
            self.suppress_editor_input = true;
        }
    }

    pub(super) fn dismiss_dialog(&mut self, ctx: &egui::Context) {
        self.dialog = None;
        self.shortcut_editor = Default::default();
        widgets::clear_text_focus(ctx);
        if self.pending_close.is_some() {
            self.pending_close = None;
            self.discard_on_close.clear();
        }
    }

    fn show_unsaved_dialog(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        pending: PendingClose,
        name: String,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 480.0;
        let height = 206.0;
        let mut action: Option<u8> = None; // 0 cancel, 1 save, 2 discard
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 22.0),
                Align2::LEFT_TOP,
                "Save changes?",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message = format!("“{name}” has unsaved changes. Save them before closing?");
            let message_galley =
                painter.layout(message, sans(12.0), palette.text_muted, width - 48.0);
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            if let Some(error) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 108.0),
                    Align2::LEFT_TOP,
                    error,
                    sans(11.0),
                    palette.rose,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let save_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 86.0, buttons_y),
                vec2(86.0, 34.0),
            );
            let discard_rect = Rect::from_min_size(
                pos2(save_rect.left() - 10.0 - 104.0, buttons_y),
                vec2(104.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(discard_rect.left() - 10.0 - 82.0, buttons_y),
                vec2(82.0, 34.0),
            );
            if widgets::button(
                ui,
                "unsaved-save",
                save_rect,
                "Save",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "unsaved-discard",
                discard_rect,
                "Don't Save",
                None,
                ButtonKind::Secondary,
                palette,
            )
            .clicked()
            {
                action = Some(2);
            }
            if widgets::button(
                ui,
                "unsaved-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.cancel_close_flow(ctx);
            return;
        }
        match action {
            Some(1) => {
                let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
                    self.cancel_close_flow(ctx);
                    return;
                };
                if self.tabs[index].doc.path().is_some() {
                    match self.save_tab(index) {
                        Ok(()) => self.finish_saved_close(tab_id, pending, ctx),
                        Err(message) => {
                            self.dialog = Some(Dialog::Unsaved {
                                tab_id,
                                pending,
                                name,
                                error: Some(message),
                            });
                        }
                    }
                } else {
                    let outcome = self.save_as_dialog(index);
                    match outcome {
                        SaveOutcome::Saved => self.finish_saved_close(tab_id, pending, ctx),
                        SaveOutcome::Failed => {
                            if self.dialog.is_none() {
                                self.dialog = Some(Dialog::Unsaved {
                                    tab_id,
                                    pending,
                                    name,
                                    error: Some("Could not save the file.".to_owned()),
                                });
                            }
                        }
                        SaveOutcome::Cancelled => {
                            if self.dialog.is_none() {
                                self.dialog = Some(Dialog::Unsaved {
                                    tab_id,
                                    pending,
                                    name,
                                    error: None,
                                });
                            }
                        }
                    }
                }
            }
            Some(2) => self.finish_discarded_close(tab_id, pending, ctx),
            _ => {
                self.dialog = Some(Dialog::Unsaved {
                    tab_id,
                    pending,
                    name,
                    error,
                });
            }
        }
    }

    fn show_new_entry_dialog(
        &mut self,
        ctx: &egui::Context,
        parent: PathBuf,
        is_dir: bool,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 430.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let parent_display = self
            .workspace
            .as_ref()
            .map(|workspace| {
                let relative = parent
                    .strip_prefix(&workspace.index.root)
                    .ok()
                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                if relative.is_empty() {
                    format!("In {}", workspace.index.root_name)
                } else {
                    format!("In {}/{}", workspace.index.root_name, relative)
                }
            })
            .unwrap_or_default();
        let location = if parent_display.is_empty() {
            "In the open folder".to_owned()
        } else {
            parent_display
        };
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                if is_dir { "New Folder" } else { "New File" },
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let location_galley = widgets::truncated_galley(
                ui.ctx(),
                &location,
                sans(11.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                location_galley,
                Color32::PLACEHOLDER,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                if is_dir { "Folder name" } else { "File name" },
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            match &error {
                Some(message) => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        message,
                        sans(11.0),
                        palette.rose,
                    );
                }
                None => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        "Names cannot contain / or \\.",
                        sans(11.0),
                        palette.text_faint,
                    );
                }
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let create_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(create_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "new-entry-create",
                create_rect,
                "Create",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "new-entry-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_new_entry(&parent, is_dir, &input) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::NewEntry {
                        parent,
                        is_dir,
                        input,
                        error: Some(message),
                        needs_focus: true,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::NewEntry {
                parent,
                is_dir,
                input,
                error,
                needs_focus: false,
            });
        }
    }

    fn show_rename_dialog(
        &mut self,
        ctx: &egui::Context,
        target: PathBuf,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 430.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let old_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Rename",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let subtitle = widgets::truncated_galley(
                ui.ctx(),
                &format!("Renaming “{old_name}”"),
                sans(11.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                subtitle,
                Color32::PLACEHOLDER,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                "New name",
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            match &error {
                Some(message) => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        message,
                        sans(11.0),
                        palette.rose,
                    );
                }
                None => {
                    painter.text(
                        pos2(rect.left() + 24.0, hint_y),
                        Align2::LEFT_TOP,
                        "Open editors keep their contents and follow the new path.",
                        sans(11.0),
                        palette.text_faint,
                    );
                }
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let rename_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(rename_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "rename-confirm",
                rename_rect,
                "Rename",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "rename-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_rename(&target, &input) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Rename {
                        target,
                        input,
                        error: Some(message),
                        needs_focus: true,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Rename {
                target,
                input,
                error,
                needs_focus: false,
            });
        }
    }

    fn show_delete_dialog(
        &mut self,
        ctx: &egui::Context,
        target: PathBuf,
        is_dir: bool,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 450.0;
        let height = 204.0;
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_owned());
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                format!("Delete “{name}”?"),
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message = if is_dir {
                "This folder and everything inside it will be permanently deleted. Open editors inside it will be closed."
            } else {
                "This file will be permanently deleted, and its open document will be closed."
            };
            let message_galley = painter.layout(
                message.to_owned(),
                sans(12.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            let hint_y = rect.top() + 110.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "This cannot be undone.",
                    sans(11.0),
                    palette.amber,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let delete_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 92.0, buttons_y),
                vec2(92.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(delete_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "delete-confirm",
                delete_rect,
                "Delete",
                Some(Icon::Trash),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "delete-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.handle_delete(&target) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Delete {
                        target,
                        is_dir,
                        error: Some(message),
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Delete {
                target,
                is_dir,
                error,
            });
        }
    }

    fn show_revert_dialog(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        name: String,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 460.0;
        let height = 196.0;
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                format!("Revert “{name}” from disk?"),
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let message_galley = painter.layout(
                "In-memory edits will be discarded and the file reloaded from disk. The undo history for this document will be reset."
                    .to_owned(),
                sans(12.0),
                palette.text_muted,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                message_galley,
                Color32::PLACEHOLDER,
            );
            let hint_y = rect.top() + 112.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "This cannot be undone.",
                    sans(11.0),
                    palette.amber,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let revert_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 102.0, buttons_y),
                vec2(102.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(revert_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "revert-confirm",
                revert_rect,
                "Revert",
                Some(Icon::Refresh),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "revert-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            match self.revert_tab(tab_id) {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                }
                Err(message) => {
                    self.dialog = Some(Dialog::Revert {
                        tab_id,
                        name,
                        error: Some(message),
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::Revert {
                tab_id,
                name,
                error,
            });
        }
    }

    fn show_git_commit_dialog(
        &mut self,
        ctx: &egui::Context,
        mut message: String,
        needs_focus: bool,
        error: Option<String>,
    ) {
        let palette = self.palette();
        let width = 480.0;
        let height = 232.0;
        let staged = self
            .git
            .status()
            .map(|status| status.entries.iter().filter(|entry| entry.staged).count())
            .unwrap_or(0);
        let branch = self
            .git
            .status()
            .map(|status| status.branch.clone())
            .unwrap_or_default();
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Commit staged changes",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let summary = format!(
                "{} file{} staged on branch {}.",
                staged,
                if staged == 1 { "" } else { "s" },
                if branch.is_empty() { "?" } else { &branch }
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 52.0),
                Align2::LEFT_TOP,
                summary,
                sans(12.0),
                palette.text_muted,
            );
            let input_rect = Rect::from_min_max(
                pos2(rect.left() + 24.0, rect.top() + 76.0),
                pos2(rect.right() - 24.0, rect.top() + 110.0),
            );
            let response = widgets::singleline_input(
                ui,
                "git-commit-input",
                input_rect,
                &mut message,
                "Commit message",
                sans(12.5),
                14.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                self.suppress_editor_input = true;
            }
            let input_focused = ui.memory(|memory| memory.has_focus(Id::new("git-commit-input")));
            if input_focused && ui.input(|input| input.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            if let Some(error) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 120.0),
                    Align2::LEFT_TOP,
                    error.clone(),
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, rect.top() + 120.0),
                    Align2::LEFT_TOP,
                    "This commits everything currently staged in the repository.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let commit_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 96.0, buttons_y),
                vec2(96.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(commit_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "git-commit-confirm",
                commit_rect,
                "Commit",
                Some(Icon::Check),
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "git-commit-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            if message.trim().is_empty() {
                self.dialog = Some(Dialog::GitCommit {
                    message,
                    needs_focus: true,
                    error: Some("Enter a commit message.".to_owned()),
                });
            } else if self
                .git
                .status()
                .is_none_or(|status| !status.entries.iter().any(|entry| entry.staged))
            {
                self.dialog = Some(Dialog::GitCommit {
                    message,
                    needs_focus: true,
                    error: Some("Nothing is staged to commit.".to_owned()),
                });
            } else {
                self.start_git_commit(message);
                self.dialog = None;
                widgets::clear_text_focus(ctx);
            }
        } else {
            self.dialog = Some(Dialog::GitCommit {
                message,
                needs_focus: false,
                error,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_replace_all_dialog(
        &mut self,
        ctx: &egui::Context,
        query: String,
        replacement: String,
        case_sensitive: bool,
        use_regex: bool,
        hits: usize,
        files: usize,
    ) {
        let palette = self.palette();
        let width = 520.0;
        let height = 252.0;
        let mut action: Option<u8> = None;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Replace across files?",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            let heading = format!(
                "{} match{} in {} file{} will be replaced:",
                hits,
                if hits == 1 { "" } else { "es" },
                files,
                if files == 1 { "" } else { "s" }
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 54.0),
                Align2::LEFT_TOP,
                heading,
                sans(12.0),
                palette.text_muted,
            );
            let preview_box = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 82.0),
                vec2(width - 48.0, 52.0),
            );
            widgets::paint_surface(ui, preview_box, 7, palette.input, palette.border);
            let mode = match (use_regex, case_sensitive) {
                (true, true) => "regex · Aa",
                (true, false) => "regex",
                (false, true) => "literal · Aa",
                (false, false) => "literal",
            };
            let mode_galley =
                painter.layout_no_wrap(mode.to_owned(), sans(9.5), palette.text_faint);
            painter.galley(
                pos2(
                    preview_box.right() - 12.0 - mode_galley.size().x,
                    preview_box.top() + 8.0,
                ),
                mode_galley,
                Color32::PLACEHOLDER,
            );
            let query_galley = widgets::truncated_galley(
                ctx,
                if query.is_empty() { "(empty)" } else { &query },
                mono(11.5),
                palette.rose,
                width - 170.0,
            );
            painter.galley(
                pos2(preview_box.left() + 12.0, preview_box.top() + 8.0),
                query_galley,
                Color32::PLACEHOLDER,
            );
            let replacement_galley = widgets::truncated_galley(
                ctx,
                if replacement.is_empty() {
                    "(empty)"
                } else {
                    &replacement
                },
                mono(11.5),
                palette.green,
                width - 170.0,
            );
            painter.galley(
                pos2(preview_box.left() + 12.0, preview_box.top() + 28.0),
                replacement_galley,
                Color32::PLACEHOLDER,
            );
            let warning = painter.layout(
                "Files with unsaved changes are skipped. Files are rewritten on disk; this cannot be undone automatically."
                    .to_owned(),
                sans(11.0),
                palette.amber,
                width - 48.0,
            );
            painter.galley(
                pos2(rect.left() + 24.0, rect.top() + 146.0),
                warning,
                Color32::PLACEHOLDER,
            );
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let replace_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 112.0, buttons_y),
                vec2(112.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(replace_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "replace-all-confirm",
                replace_rect,
                "Replace all",
                Some(Icon::Replace),
                ButtonKind::Danger,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "replace-all-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            self.start_project_replace(query, replacement, case_sensitive, use_regex);
            self.dialog = None;
            widgets::clear_text_focus(ctx);
        } else {
            self.dialog = Some(Dialog::ReplaceAll {
                query,
                replacement,
                case_sensitive,
                use_regex,
                hits,
                files,
            });
        }
    }

    fn show_goto_line_dialog(
        &mut self,
        ctx: &egui::Context,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
        line_count: usize,
    ) {
        let palette = self.palette();
        let width = 390.0;
        let height = 206.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                "Go to Line",
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                Align2::LEFT_TOP,
                format!("Line number between 1 and {line_count}"),
                sans(11.0),
                palette.text_muted,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                "Line number",
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "Type a line number and press Enter.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let go_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 78.0, buttons_y),
                vec2(78.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(go_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "goto-line-go",
                go_rect,
                "Go",
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "goto-line-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            let trimmed = input.trim();
            let parsed = if trimmed.is_empty() {
                Err("Enter a line number.".to_owned())
            } else {
                trimmed
                    .parse::<usize>()
                    .map_err(|_| "Enter a whole number for the line.".to_owned())
            };
            let result = match parsed {
                Ok(line) => self.jump_to_line(line),
                Err(message) => Err(message),
            };
            match result {
                Ok(()) => {
                    self.dialog = None;
                    widgets::clear_text_focus(ctx);
                    self.suppress_editor_input = true;
                }
                Err(message) => {
                    self.dialog = Some(Dialog::GoToLine {
                        input,
                        error: Some(message),
                        needs_focus: true,
                        line_count,
                    });
                }
            }
        } else {
            self.dialog = Some(Dialog::GoToLine {
                input,
                error,
                needs_focus: false,
                line_count,
            });
        }
    }

    fn show_path_prompt_dialog(
        &mut self,
        ctx: &egui::Context,
        purpose: PathPurpose,
        mut input: String,
        error: Option<String>,
        needs_focus: bool,
    ) {
        let palette = self.palette();
        let width = 540.0;
        let height = 224.0;
        let mut action: Option<u8> = None;
        let mut focus_requested = false;
        let (title, verb) = match &purpose {
            PathPurpose::OpenFolder => ("Open Folder", "Open"),
            PathPurpose::OpenFile => ("Open File", "Open"),
            PathPurpose::SaveAsTab(_) => ("Save As", "Save"),
        };
        let (outside, ()) = dialog_frame(ctx, width, height, palette, |ui, rect| {
            let painter = ui.painter().with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 20.0),
                Align2::LEFT_TOP,
                title,
                crate::ui::theme::medium(15.0),
                palette.text,
            );
            painter.text(
                pos2(rect.left() + 24.0, rect.top() + 50.0),
                Align2::LEFT_TOP,
                "Enter an absolute path.",
                sans(11.0),
                palette.text_muted,
            );
            let input_rect = Rect::from_min_size(
                pos2(rect.left() + 24.0, rect.top() + 78.0),
                vec2(width - 48.0, 36.0),
            );
            let response = widgets::singleline_input(
                ui,
                DIALOG_INPUT_ID,
                input_rect,
                &mut input,
                "Path",
                sans(13.0),
                12.0,
                palette,
            );
            if needs_focus {
                response.request_focus();
                focus_requested = true;
            }
            let input_focused =
                focus_requested || ui.memory(|memory| memory.has_focus(Id::new(DIALOG_INPUT_ID)));
            if input_focused && ctx.input(|i| i.key_pressed(Key::Enter)) {
                action = Some(1);
            }
            let hint_y = rect.top() + 124.0;
            if let Some(message) = &error {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    message,
                    sans(11.0),
                    palette.rose,
                );
            } else {
                painter.text(
                    pos2(rect.left() + 24.0, hint_y),
                    Align2::LEFT_TOP,
                    "The native file picker is not available on this platform.",
                    sans(11.0),
                    palette.text_faint,
                );
            }
            let buttons_y = rect.bottom() - 20.0 - 34.0;
            let confirm_rect = Rect::from_min_size(
                pos2(rect.right() - 24.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            let cancel_rect = Rect::from_min_size(
                pos2(confirm_rect.left() - 10.0 - 84.0, buttons_y),
                vec2(84.0, 34.0),
            );
            if widgets::button(
                ui,
                "path-confirm",
                confirm_rect,
                verb,
                None,
                ButtonKind::Primary,
                palette,
            )
            .clicked()
            {
                action = Some(1);
            }
            if widgets::button(
                ui,
                "path-cancel",
                cancel_rect,
                "Cancel",
                None,
                ButtonKind::Ghost,
                palette,
            )
            .clicked()
            {
                action = Some(0);
            }
        });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if outside || escape || action == Some(0) {
            self.dismiss_dialog(ctx);
            return;
        }
        if action == Some(1) {
            let trimmed = input.trim();
            if trimmed.is_empty() {
                self.dialog = Some(Dialog::PathPrompt {
                    purpose,
                    input,
                    error: Some("Enter a path.".to_owned()),
                    needs_focus: true,
                });
                return;
            }
            let path = PathBuf::from(trimmed);
            match purpose {
                PathPurpose::OpenFolder => {
                    if path.is_dir() {
                        self.dialog = None;
                        widgets::clear_text_focus(ctx);
                        self.start_open_folder(path);
                    } else {
                        self.dialog = Some(Dialog::PathPrompt {
                            purpose: PathPurpose::OpenFolder,
                            input,
                            error: Some("That folder does not exist.".to_owned()),
                            needs_focus: true,
                        });
                    }
                }
                PathPurpose::OpenFile => {
                    if path.is_file() {
                        self.dialog = None;
                        widgets::clear_text_focus(ctx);
                        self.open_file(&path);
                    } else {
                        self.dialog = Some(Dialog::PathPrompt {
                            purpose: PathPurpose::OpenFile,
                            input,
                            error: Some("That file does not exist.".to_owned()),
                            needs_focus: true,
                        });
                    }
                }
                PathPurpose::SaveAsTab(index) => {
                    if index >= self.tabs.len() {
                        self.dismiss_dialog(ctx);
                        return;
                    }
                    let outcome = self.save_tab_as_path(index, &path);
                    match outcome {
                        SaveOutcome::Saved => {
                            self.dialog = None;
                            widgets::clear_text_focus(ctx);
                            if let Some(pending) = self.pending_close
                                && let Some(tab_id) = self.tabs.get(index).map(|tab| tab.id)
                            {
                                self.finish_saved_close(tab_id, pending, ctx);
                            }
                        }
                        _ => {
                            self.dialog = Some(Dialog::PathPrompt {
                                purpose: PathPurpose::SaveAsTab(index),
                                input,
                                error: Some("Could not save to that path.".to_owned()),
                                needs_focus: true,
                            });
                        }
                    }
                }
            }
        } else {
            self.dialog = Some(Dialog::PathPrompt {
                purpose,
                input,
                error,
                needs_focus: false,
            });
        }
    }

    fn show_shortcuts_dialog(&mut self, ctx: &egui::Context) {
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
                "Click a shortcut to rebind it. Changes are saved immediately.",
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
                                        "palette".to_owned()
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
                                .on_hover_text("Click to rebind");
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

        if reset_clicked {
            self.settings.keybindings.clear();
            self.persist_settings();
            self.shortcut_editor = super::ShortcutEditorState {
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

/// Common modal backdrop + surface. Returns `(clicked_outside, closure_result)`.
fn dialog_frame<R>(
    ctx: &egui::Context,
    width: f32,
    height: f32,
    palette: &Palette,
    add: impl FnOnce(&mut Ui, Rect) -> R,
) -> (bool, R) {
    let screen = ctx.content_rect();
    let pos = pos2(
        (screen.center().x - width / 2.0).clamp(
            screen.left() + 12.0,
            (screen.right() - width - 12.0).max(screen.left() + 12.0),
        ),
        (screen.center().y - height / 2.0).clamp(
            screen.top() + 12.0,
            (screen.bottom() - height - 12.0).max(screen.top() + 12.0),
        ),
    );
    let rect = Rect::from_min_size(pos, vec2(width, height));
    let mut outside = false;
    egui::Area::new(Id::new("snow-dialog-backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let response = ui.interact(screen, Id::new("snow-dialog-backdrop-hit"), Sense::click());
            ui.painter().rect_filled(screen, 0, palette.backdrop);
            let pointer_outside = ui.input(|input| {
                input
                    .pointer
                    .interact_pos()
                    .is_none_or(|pointer| !rect.contains(pointer))
            });
            if response.clicked() && pointer_outside {
                outside = true;
            }
        });
    let mut result: Option<R> = None;
    egui::Area::new(Id::new("snow-dialog"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            widgets::paint_shadow(ui, rect, 13, palette);
            widgets::paint_surface(ui, rect, 13, palette.overlay, palette.border_strong);
            result = Some(add(ui, rect));
        });
    (outside, result.expect("dialog content closure always runs"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;

    #[test]
    fn palette_effective_mode_switches_on_leading_chevron() {
        let mut state = PaletteState::new(PaletteMode::Files);
        assert_eq!(state.effective_mode(), PaletteMode::Files);
        state.query = ">find".to_owned();
        assert_eq!(state.effective_mode(), PaletteMode::Commands);
        state.query = "src/main".to_owned();
        assert_eq!(state.effective_mode(), PaletteMode::Files);
        let commands = PaletteState::new(PaletteMode::Commands);
        assert_eq!(commands.effective_mode(), PaletteMode::Commands);
        state.query = "@run".to_owned();
        assert_eq!(state.effective_mode(), PaletteMode::Symbols);
        let symbols = PaletteState::new(PaletteMode::Symbols);
        assert_eq!(symbols.effective_mode(), PaletteMode::Symbols);
    }

    #[test]
    fn symbol_entries_filter_and_preserve_kind_and_line() {
        let source = "fn main() {}\n\npub struct Engine {\n    value: i32,\n}\n";
        let all = build_symbol_entries("", Language::Rust, source);
        assert_eq!(all.len(), 2);
        let filtered = build_symbol_entries("eng", Language::Rust, source);
        assert_eq!(filtered.len(), 1);
        match &filtered[0] {
            PaletteEntry::Symbol {
                name,
                kind,
                line,
                column,
                ..
            } => {
                assert_eq!(name, "Engine");
                assert_eq!(*kind, crate::syntax::symbols::SymbolKind::Struct);
                assert_eq!(*line, 2);
                assert_eq!(*column, 11);
            }
            _ => panic!("expected a symbol entry"),
        }
        assert!(build_symbol_entries("run", Language::Rust, source).is_empty());
    }

    #[test]
    fn command_entries_rank_label_matches_first() {
        let entries = build_command_entries("save");
        assert!(!entries.is_empty());
        let first_label = match &entries[0] {
            PaletteEntry::Command { definition, .. } => definition.label,
            _ => "",
        };
        assert!(first_label.to_lowercase().contains("save"), "{first_label}");
        assert!(entries.iter().any(|entry| matches!(entry, PaletteEntry::Command { definition, .. } if definition.label == "Save")));

        let save_first = build_command_entries("save as");
        match &save_first[0] {
            PaletteEntry::Command { definition, .. } => assert_eq!(definition.label, "Save As…"),
            _ => panic!("expected a command entry"),
        }
    }

    #[test]
    fn empty_command_query_lists_every_command() {
        let entries = build_command_entries("");
        assert_eq!(entries.len(), COMMANDS.len());
    }

    #[test]
    fn highlight_job_handles_unicode_indices() {
        let job = highlighted_label_job(
            "café/main.rs",
            &[0, 5, 6],
            Color32::WHITE,
            Color32::RED,
            5,
            Color32::GRAY,
            sans(12.0),
            200.0,
        );
        assert_eq!(job.text, "café/main.rs");
        // Sections must cover the text without gaps.
        let mut cursor = 0;
        for section in &job.sections {
            assert_eq!(section.byte_range.start.0, cursor);
            cursor = section.byte_range.end.0;
        }
        assert_eq!(cursor, job.text.len());
    }

    #[test]
    fn theme_palette_round_trip_not_needed_but_variants_are_stable() {
        assert_eq!(ThemeKind::ALL.len(), 2);
    }

    #[test]
    fn task_entries_filter_by_label_and_command() {
        use crate::tasks::config::{TaskConfig, TaskDefinition};
        let config = TaskConfig {
            source: None,
            error: None,
            tasks: vec![
                TaskDefinition {
                    label: "Build".to_owned(),
                    command: "cargo".to_owned(),
                    args: vec!["build".to_owned()],
                    cwd: None,
                    options: None,
                },
                TaskDefinition {
                    label: "Print toolchain info".to_owned(),
                    command: "rustc --version".to_owned(),
                    args: Vec::new(),
                    cwd: None,
                    options: None,
                },
            ],
        };
        let all = build_task_entries("", &config);
        assert_eq!(all.len(), 2);
        let build = build_task_entries("build", &config);
        assert!(matches!(
            &build[0],
            PaletteEntry::Task { index: 0, label, .. } if label == "Build"
        ));
        let command = build_task_entries("rustc", &config);
        assert!(matches!(&command[0], PaletteEntry::Task { index: 1, .. }));
        assert!(build_task_entries("zzzz", &config).is_empty());
        let tasks_mode = PaletteState::new(PaletteMode::Tasks);
        assert_eq!(tasks_mode.effective_mode(), PaletteMode::Tasks);
    }
}
