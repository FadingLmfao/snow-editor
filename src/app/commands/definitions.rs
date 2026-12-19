//! Static command catalogue: labels, categories, keywords and documented
//! shortcuts shared by the command palette, shortcut sheet and menus.

use super::CommandId;

/// Display label for a command.
pub fn command_label(id: CommandId) -> &'static str {
    COMMANDS
        .iter()
        .find(|definition| definition.id == id)
        .map_or("Unknown command", |definition| definition.label)
}

#[derive(Clone, Copy, Debug)]
pub struct CommandDef {
    pub id: CommandId,
    pub label: &'static str,
    pub category: &'static str,
    /// Display-only shortcut text. The authoritative bindings live in
    /// [`super::shortcut_bindings`]; a unit test checks they stay in sync.
    pub shortcut: &'static str,
    pub keywords: &'static str,
}

pub const COMMANDS: &[CommandDef] = &[
    CommandDef {
        id: CommandId::NewTextFile,
        label: "New Text File",
        category: "File",
        shortcut: "Ctrl+N",
        keywords: "create untitled blank",
    },
    CommandDef {
        id: CommandId::OpenFile,
        label: "Open File…",
        category: "File",
        shortcut: "Ctrl+O",
        keywords: "load browse",
    },
    CommandDef {
        id: CommandId::OpenFolder,
        label: "Open Folder…",
        category: "File",
        shortcut: "Ctrl+Shift+O",
        keywords: "workspace project directory load",
    },
    CommandDef {
        id: CommandId::Save,
        label: "Save",
        category: "File",
        shortcut: "Ctrl+S",
        keywords: "write disk",
    },
    CommandDef {
        id: CommandId::SaveAs,
        label: "Save As…",
        category: "File",
        shortcut: "Ctrl+Shift+S",
        keywords: "write copy rename export",
    },
    CommandDef {
        id: CommandId::SaveAll,
        label: "Save All",
        category: "File",
        shortcut: "Ctrl+Alt+S",
        keywords: "write all documents files save",
    },
    CommandDef {
        id: CommandId::RevertFile,
        label: "Revert File from Disk…",
        category: "File",
        shortcut: "",
        keywords: "reload discard changes undo disk reset",
    },
    CommandDef {
        id: CommandId::CloseTab,
        label: "Close Editor",
        category: "File",
        shortcut: "Ctrl+W",
        keywords: "tab close",
    },
    CommandDef {
        id: CommandId::QuickOpen,
        label: "Go to File…",
        category: "Navigate",
        shortcut: "Ctrl+P",
        keywords: "quick open file search jump",
    },
    CommandDef {
        id: CommandId::CommandPalette,
        label: "Command Palette",
        category: "View",
        shortcut: "Ctrl+Shift+P",
        keywords: "commands actions run",
    },
    CommandDef {
        id: CommandId::Find,
        label: "Find",
        category: "Edit",
        shortcut: "Ctrl+F",
        keywords: "search in file",
    },
    CommandDef {
        id: CommandId::Replace,
        label: "Replace",
        category: "Edit",
        shortcut: "Ctrl+H",
        keywords: "find substitute",
    },
    CommandDef {
        id: CommandId::GoToLine,
        label: "Go to Line…",
        category: "Navigate",
        shortcut: "Ctrl+G",
        keywords: "jump line number",
    },
    CommandDef {
        id: CommandId::ShowExplorer,
        label: "Show Files",
        category: "View",
        shortcut: "Ctrl+Shift+E",
        keywords: "files sidebar tree",
    },
    CommandDef {
        id: CommandId::SearchInFiles,
        label: "Search in Files",
        category: "View",
        shortcut: "Ctrl+Shift+F",
        keywords: "project grep find",
    },
    CommandDef {
        id: CommandId::ToggleSidebar,
        label: "Toggle Sidebar",
        category: "View",
        shortcut: "Ctrl+B",
        keywords: "panel hide show",
    },
    CommandDef {
        id: CommandId::ToggleTheme,
        label: "Toggle Color Theme",
        category: "View",
        shortcut: "Ctrl+Alt+T",
        keywords: "dark light appearance glacier paper nocturne porcelain ember clay",
    },
    CommandDef {
        id: CommandId::IncreaseFontSize,
        label: "Increase Editor Font Size",
        category: "View",
        shortcut: "Ctrl+=",
        keywords: "zoom bigger text",
    },
    CommandDef {
        id: CommandId::DecreaseFontSize,
        label: "Decrease Editor Font Size",
        category: "View",
        shortcut: "Ctrl+-",
        keywords: "zoom smaller text",
    },
    CommandDef {
        id: CommandId::ResetFontSize,
        label: "Reset Editor Font Size",
        category: "View",
        shortcut: "Ctrl+0",
        keywords: "zoom default text",
    },
    CommandDef {
        id: CommandId::ReloadFolder,
        label: "Reload Folder from Disk",
        category: "File",
        shortcut: "",
        keywords: "refresh rescan workspace",
    },
    CommandDef {
        id: CommandId::OpenSettings,
        label: "Open Settings",
        category: "Preferences",
        shortcut: "Ctrl+,",
        keywords: "theme font preferences",
    },
    CommandDef {
        id: CommandId::KeyboardShortcuts,
        label: "Keyboard Shortcuts",
        category: "Help",
        shortcut: "",
        keywords: "keys reference help",
    },
    CommandDef {
        id: CommandId::ToggleLineComment,
        label: "Toggle Line Comment",
        category: "Edit",
        shortcut: "Ctrl+/",
        keywords: "comment uncomment slash code",
    },
    CommandDef {
        id: CommandId::MoveLineUp,
        label: "Move Line Up",
        category: "Edit",
        shortcut: "Alt+Up",
        keywords: "swap reorder selection",
    },
    CommandDef {
        id: CommandId::MoveLineDown,
        label: "Move Line Down",
        category: "Edit",
        shortcut: "Alt+Down",
        keywords: "swap reorder selection",
    },
    CommandDef {
        id: CommandId::DuplicateLine,
        label: "Duplicate Line or Selection",
        category: "Edit",
        shortcut: "Ctrl+Shift+D",
        keywords: "copy clone repeat line",
    },
    CommandDef {
        id: CommandId::GoToSymbol,
        label: "Go to Symbol in Editor…",
        category: "Navigate",
        shortcut: "Ctrl+T",
        keywords: "outline functions classes structs headings jump symbols",
    },
    CommandDef {
        id: CommandId::RunDefaultTask,
        label: "Run Task",
        category: "Run",
        shortcut: "F5",
        keywords: "play execute build cargo check current file",
    },
    CommandDef {
        id: CommandId::RunCargoCheck,
        label: "Run: Cargo Check",
        category: "Run",
        shortcut: "",
        keywords: "cargo rust compile build check errors",
    },
    CommandDef {
        id: CommandId::RunCargoTest,
        label: "Run: Cargo Test",
        category: "Run",
        shortcut: "",
        keywords: "cargo rust unit tests verify",
    },
    CommandDef {
        id: CommandId::RunCargoRun,
        label: "Run: Cargo Run",
        category: "Run",
        shortcut: "",
        keywords: "cargo rust execute binary program",
    },
    CommandDef {
        id: CommandId::RunCurrentFile,
        label: "Run: Current File",
        category: "Run",
        shortcut: "",
        keywords: "python node bash ruby script execute run file",
    },
    CommandDef {
        id: CommandId::RunWorkspaceTask,
        label: "Run Workspace Task…",
        category: "Run",
        shortcut: "",
        keywords: "tasks.json configured task build run test script",
    },
    CommandDef {
        id: CommandId::StopTask,
        label: "Stop Running Task",
        category: "Run",
        shortcut: "Shift+F5",
        keywords: "kill cancel terminate stop",
    },
    CommandDef {
        id: CommandId::ToggleOutput,
        label: "Toggle Output Panel",
        category: "Run",
        shortcut: "Ctrl+Shift+U",
        keywords: "show hide panel results terminal tasks",
    },
    CommandDef {
        id: CommandId::OpenConsole,
        label: "Open Console",
        category: "Run",
        shortcut: "Ctrl+`",
        keywords: "terminal shell command build run console prompt",
    },
    CommandDef {
        id: CommandId::ClearOutput,
        label: "Clear Output",
        category: "Run",
        shortcut: "",
        keywords: "clear console log panel",
    },
    CommandDef {
        id: CommandId::ShowGit,
        label: "Show Git",
        category: "View",
        shortcut: "Ctrl+Shift+G",
        keywords: "source control branch changes status diff repository",
    },
    CommandDef {
        id: CommandId::RefreshGit,
        label: "Git: Refresh Status",
        category: "Git",
        shortcut: "",
        keywords: "reload git status branch changes source control",
    },
    CommandDef {
        id: CommandId::ShowDiff,
        label: "Git: Show Diff for Active File",
        category: "Git",
        shortcut: "",
        keywords: "diff changes compare patch git file",
    },
    CommandDef {
        id: CommandId::GoToDefinition,
        label: "Go to Definition",
        category: "Language",
        shortcut: "F12",
        keywords: "lsp jump declaration symbol navigate type",
    },
    CommandDef {
        id: CommandId::ShowHover,
        label: "Show Hover Information",
        category: "Language",
        shortcut: "Ctrl+Shift+I",
        keywords: "lsp documentation docs type info quick tooltip",
    },
    CommandDef {
        id: CommandId::TriggerCompletion,
        label: "Trigger Completion",
        category: "Language",
        shortcut: "Ctrl+Space",
        keywords: "lsp autocomplete suggest intellisense suggestions",
    },
    CommandDef {
        id: CommandId::FormatDocument,
        label: "Format Document",
        category: "Language",
        shortcut: "Shift+Alt+F",
        keywords: "lsp beautify rustfmt prettier indent style",
    },
    CommandDef {
        id: CommandId::NextDiagnostic,
        label: "Go to Next Problem",
        category: "Language",
        shortcut: "F8",
        keywords: "lsp diagnostic error warning problem next",
    },
    CommandDef {
        id: CommandId::PreviousDiagnostic,
        label: "Go to Previous Problem",
        category: "Language",
        shortcut: "Shift+F8",
        keywords: "lsp diagnostic error warning problem previous",
    },
    CommandDef {
        id: CommandId::RestartLanguageServers,
        label: "Restart Language Servers",
        category: "Language",
        shortcut: "",
        keywords: "lsp reload server restart reset",
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalogue_has_unique_ids_and_shortcuts() {
        let mut ids = HashSet::new();
        let mut shortcuts = HashSet::new();
        for definition in COMMANDS {
            assert!(ids.insert(definition.id), "duplicate command id");
            if !definition.shortcut.is_empty() {
                assert!(
                    shortcuts.insert(definition.shortcut),
                    "duplicate shortcut {}",
                    definition.shortcut
                );
            }
            assert!(!definition.label.is_empty());
            assert!(!definition.category.is_empty());
        }
        assert_eq!(ids.len(), COMMANDS.len());
    }

    #[test]
    fn every_variant_is_in_the_catalogue() {
        // Keep this explicit list of variants in sync with the catalogue.
        let all = [
            CommandId::NewTextFile,
            CommandId::OpenFile,
            CommandId::OpenFolder,
            CommandId::Save,
            CommandId::SaveAs,
            CommandId::SaveAll,
            CommandId::RevertFile,
            CommandId::CloseTab,
            CommandId::QuickOpen,
            CommandId::CommandPalette,
            CommandId::Find,
            CommandId::Replace,
            CommandId::GoToLine,
            CommandId::ToggleSidebar,
            CommandId::ToggleTheme,
            CommandId::IncreaseFontSize,
            CommandId::DecreaseFontSize,
            CommandId::ResetFontSize,
            CommandId::ShowExplorer,
            CommandId::SearchInFiles,
            CommandId::OpenSettings,
            CommandId::ReloadFolder,
            CommandId::KeyboardShortcuts,
            CommandId::ToggleLineComment,
            CommandId::MoveLineUp,
            CommandId::MoveLineDown,
            CommandId::DuplicateLine,
            CommandId::GoToSymbol,
            CommandId::RunDefaultTask,
            CommandId::RunCargoCheck,
            CommandId::RunCargoTest,
            CommandId::RunCargoRun,
            CommandId::RunCurrentFile,
            CommandId::RunWorkspaceTask,
            CommandId::StopTask,
            CommandId::ToggleOutput,
            CommandId::OpenConsole,
            CommandId::ClearOutput,
            CommandId::ShowGit,
            CommandId::RefreshGit,
            CommandId::ShowDiff,
            CommandId::GoToDefinition,
            CommandId::ShowHover,
            CommandId::TriggerCompletion,
            CommandId::FormatDocument,
            CommandId::NextDiagnostic,
            CommandId::PreviousDiagnostic,
            CommandId::RestartLanguageServers,
        ];
        let catalogue: HashSet<CommandId> =
            COMMANDS.iter().map(|definition| definition.id).collect();
        for id in all {
            assert!(
                catalogue.contains(&id),
                "missing catalogue entry for {id:?}"
            );
        }
        assert_eq!(COMMANDS.len(), all.len());
    }

    #[test]
    fn every_command_has_a_unique_config_key() {
        let mut seen = HashSet::new();
        for definition in COMMANDS {
            assert!(
                seen.insert(definition.id.config_key()),
                "duplicate config key for {:?}",
                definition.id
            );
            assert!(!definition.id.config_key().is_empty());
        }
    }
}
