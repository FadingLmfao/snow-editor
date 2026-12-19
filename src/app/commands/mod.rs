//! Command catalogue, shortcut definitions and binding resolution.
//!
//! This module is a pure data/configuration layer: the command table, shortcut
//! parsing and user-override resolution can be inspected and tested without
//! constructing application state. Command execution lives in
//! [`crate::app::dispatch`], which consumes the catalogue defined here.
//!
//! `CommandId` lives at this module root because it is the shared key across
//! the catalogue, `settings.json` keybinding overrides and dispatch.

mod definitions;
mod shortcuts;

pub use definitions::{COMMANDS, CommandDef, command_label};
pub use shortcuts::{
    chord_from_key, effective_shortcut_bindings, effective_shortcut_label, encode_shortcut,
    shortcut_conflict,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    NewTextFile,
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
    SaveAll,
    RevertFile,
    CloseTab,
    QuickOpen,
    CommandPalette,
    Find,
    Replace,
    GoToLine,
    ToggleSidebar,
    ToggleTheme,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    ShowExplorer,
    SearchInFiles,
    OpenSettings,
    ReloadFolder,
    KeyboardShortcuts,
    ToggleLineComment,
    MoveLineUp,
    MoveLineDown,
    DuplicateLine,
    GoToSymbol,
    RunDefaultTask,
    RunCargoCheck,
    RunCargoTest,
    RunCargoRun,
    RunCurrentFile,
    RunWorkspaceTask,
    StopTask,
    ToggleOutput,
    OpenConsole,
    ClearOutput,
    ShowGit,
    RefreshGit,
    ShowDiff,
    GoToDefinition,
    ShowHover,
    TriggerCompletion,
    FormatDocument,
    NextDiagnostic,
    PreviousDiagnostic,
    RestartLanguageServers,
}

impl CommandId {
    /// Stable identifier used in `settings.json` keybinding overrides.
    pub fn config_key(self) -> &'static str {
        match self {
            Self::NewTextFile => "new_text_file",
            Self::OpenFile => "open_file",
            Self::OpenFolder => "open_folder",
            Self::Save => "save",
            Self::SaveAs => "save_as",
            Self::SaveAll => "save_all",
            Self::RevertFile => "revert_file",
            Self::CloseTab => "close_tab",
            Self::QuickOpen => "quick_open",
            Self::CommandPalette => "command_palette",
            Self::Find => "find",
            Self::Replace => "replace",
            Self::GoToLine => "go_to_line",
            Self::ToggleSidebar => "toggle_sidebar",
            Self::ToggleTheme => "toggle_theme",
            Self::IncreaseFontSize => "increase_font_size",
            Self::DecreaseFontSize => "decrease_font_size",
            Self::ResetFontSize => "reset_font_size",
            Self::ShowExplorer => "show_files",
            Self::SearchInFiles => "search_in_files",
            Self::OpenSettings => "open_settings",
            Self::ReloadFolder => "reload_folder",
            Self::KeyboardShortcuts => "keyboard_shortcuts",
            Self::ToggleLineComment => "toggle_line_comment",
            Self::MoveLineUp => "move_line_up",
            Self::MoveLineDown => "move_line_down",
            Self::DuplicateLine => "duplicate_line",
            Self::GoToSymbol => "go_to_symbol",
            Self::RunDefaultTask => "run_default_task",
            Self::RunCargoCheck => "run_cargo_check",
            Self::RunCargoTest => "run_cargo_test",
            Self::RunCargoRun => "run_cargo_run",
            Self::RunCurrentFile => "run_current_file",
            Self::RunWorkspaceTask => "run_workspace_task",
            Self::StopTask => "stop_task",
            Self::ToggleOutput => "toggle_output",
            Self::OpenConsole => "open_console",
            Self::ClearOutput => "clear_output",
            Self::ShowGit => "show_git",
            Self::RefreshGit => "refresh_git",
            Self::ShowDiff => "show_diff",
            Self::GoToDefinition => "go_to_definition",
            Self::ShowHover => "show_hover",
            Self::TriggerCompletion => "trigger_completion",
            Self::FormatDocument => "format_document",
            Self::NextDiagnostic => "next_diagnostic",
            Self::PreviousDiagnostic => "previous_diagnostic",
            Self::RestartLanguageServers => "restart_language_servers",
        }
    }
}
