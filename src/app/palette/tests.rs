//! Tests for palette mode switching, entry filtering/ranking and highlight layout.

use eframe::egui::Color32;

use super::entries::{
    PaletteEntry, build_command_entries, build_symbol_entries, build_task_entries,
    highlighted_label_job,
};
use super::state::{PaletteMode, PaletteState};
use crate::app::commands::COMMANDS;
use crate::syntax::Language;
use crate::ui::theme::{ThemeKind, sans};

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
