//! Palette entry model and builders for each palette mode.
//!
//! Each entry carries its fuzzy-match score and highlight indices so the view can
//! render matches without recomputing them. The builders are pure functions of the
//! current query and the relevant application data (command catalogue, workspace
//! index, active document symbols or task configuration).

use std::path::PathBuf;

use eframe::egui::{
    self, Color32,
    text::{LayoutJob, TextFormat, TextWrapping},
};

use crate::app::commands::{COMMANDS, CommandDef, CommandId};
use crate::app::{WorkspaceState, displayable_path};
use crate::syntax::Language;
use crate::ui::icons::Icon;
use crate::workspace::fuzzy_match;

pub(super) enum PaletteEntry {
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

pub(super) fn build_command_entries(query: &str) -> Vec<PaletteEntry> {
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

pub(super) fn build_task_entries(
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

pub(super) fn build_file_entries(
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

pub(super) fn build_symbol_entries(
    query: &str,
    language: Language,
    text: &str,
) -> Vec<PaletteEntry> {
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

pub(super) fn command_icon(definition: &CommandDef) -> Icon {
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
        GoToDefinition => Icon::ArrowRight,
        ShowHover => Icon::Info,
        TriggerCompletion => Icon::Symbol,
        FormatDocument => Icon::Edit,
        NextDiagnostic | PreviousDiagnostic => Icon::Alert,
        RestartLanguageServers => Icon::Refresh,
    }
}

/// Build a single-line LayoutJob that highlights fuzzy-match byte indices.
#[allow(clippy::too_many_arguments)]
pub(super) fn highlighted_label_job(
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
