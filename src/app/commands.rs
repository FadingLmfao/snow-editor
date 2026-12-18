//! Command catalogue shared by the command palette, shortcut handler and menus.

use eframe::egui::{Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    NewTextFile,
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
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
    StopTask,
    ToggleOutput,
    ClearOutput,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandDef {
    pub id: CommandId,
    pub label: &'static str,
    pub category: &'static str,
    /// Display-only shortcut text. The authoritative bindings live in
    /// `SnowApp::handle_shortcuts`; a unit test checks they stay in sync.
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
        id: CommandId::ClearOutput,
        label: "Clear Output",
        category: "Run",
        shortcut: "",
        keywords: "clear console log panel",
    },
];

/// Ordered keyboard bindings. More specific chords come first because
/// `InputState::consume_key` matches modifiers logically (an extra Shift or Alt
/// on the event is ignored), so `Ctrl+Shift+P` must be checked before `Ctrl+P`.
pub fn shortcut_bindings() -> Vec<(Modifiers, Key, CommandId)> {
    use CommandId::*;
    let command = Modifiers::COMMAND;
    let shift = Modifiers::SHIFT;
    let alt = Modifiers::ALT;
    vec![
        (command | shift, Key::P, CommandPalette),
        (Modifiers::NONE, Key::F1, CommandPalette),
        (command, Key::P, QuickOpen),
        (command | shift, Key::O, OpenFolder),
        (command, Key::O, OpenFile),
        (command | shift, Key::S, SaveAs),
        (command, Key::S, Save),
        (command | shift, Key::F, SearchInFiles),
        (command | shift, Key::E, ShowExplorer),
        (command | alt, Key::T, ToggleTheme),
        (command | shift, Key::U, ToggleOutput),
        (command | shift, Key::D, DuplicateLine),
        (command, Key::T, GoToSymbol),
        (command, Key::Slash, ToggleLineComment),
        (alt, Key::ArrowUp, MoveLineUp),
        (alt, Key::ArrowDown, MoveLineDown),
        (shift, Key::F5, StopTask),
        (Modifiers::NONE, Key::F5, RunDefaultTask),
        (command, Key::B, ToggleSidebar),
        (command, Key::W, CloseTab),
        (command, Key::N, NewTextFile),
        (command, Key::Comma, OpenSettings),
        (command, Key::F, Find),
        (command, Key::H, Replace),
        (command, Key::G, GoToLine),
        (command | shift, Key::Equals, IncreaseFontSize),
        (command | shift, Key::Plus, IncreaseFontSize),
        (command, Key::Equals, IncreaseFontSize),
        (command, Key::Plus, IncreaseFontSize),
        (command, Key::Minus, DecreaseFontSize),
        (command, Key::Num0, ResetFontSize),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use CommandId::*;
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
            CommandId::StopTask,
            CommandId::ToggleOutput,
            CommandId::ClearOutput,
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
    fn shortcut_bindings_are_unique_and_ordered() {
        let bindings = shortcut_bindings();
        for (index, (modifiers, key, _)) in bindings.iter().enumerate() {
            for (other_modifiers, other_key, _) in &bindings[index + 1..] {
                assert_ne!(
                    (modifiers, key),
                    (other_modifiers, other_key),
                    "duplicate shortcut binding for {key:?}"
                );
            }
        }
        let position = |wanted: CommandId| {
            bindings
                .iter()
                .position(|(_, _, id)| *id == wanted)
                .expect("binding exists")
        };
        // Palette chords must be tested before the plain quick-open chord.
        assert!(position(CommandPalette) < position(QuickOpen));
        assert!(position(OpenFolder) < position(OpenFile));
        assert!(position(SaveAs) < position(Save));
        assert!(position(SearchInFiles) < position(Find));
        assert!(
            bindings
                .iter()
                .any(|(mods, key, id)| *mods == Modifiers::COMMAND
                    && *key == Key::P
                    && *id == QuickOpen)
        );
        assert!(bindings.iter().any(|(mods, key, id)| *mods
            == (Modifiers::COMMAND | Modifiers::SHIFT)
            && *key == Key::P
            && *id == CommandPalette));
    }

    #[test]
    fn every_documented_shortcut_has_a_binding() {
        let bindings = shortcut_bindings();
        for definition in COMMANDS {
            if definition.shortcut.is_empty() || definition.id == CommandId::KeyboardShortcuts {
                continue;
            }
            assert!(
                bindings.iter().any(|(_, _, id)| *id == definition.id),
                "{} lists `{}` but has no binding",
                definition.label,
                definition.shortcut
            );
        }
    }
}
