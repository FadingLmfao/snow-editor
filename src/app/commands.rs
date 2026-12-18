//! Command catalogue shared by the command palette, shortcut handler and menus.

use std::collections::BTreeMap;

use eframe::egui::{Key, Modifiers};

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
        }
    }
}

pub fn command_label(id: CommandId) -> &'static str {
    COMMANDS
        .iter()
        .find(|definition| definition.id == id)
        .map_or("Unknown command", |definition| definition.label)
}

fn modifier_count(modifiers: Modifiers) -> u8 {
    modifiers.alt as u8
        + modifiers.shift as u8
        + modifiers.ctrl as u8
        + modifiers.command as u8
        + modifiers.mac_cmd as u8
}

fn key_display(key: Key) -> String {
    match key {
        Key::ArrowUp => "Up".to_owned(),
        Key::ArrowDown => "Down".to_owned(),
        Key::ArrowLeft => "Left".to_owned(),
        Key::ArrowRight => "Right".to_owned(),
        Key::Escape => "Esc".to_owned(),
        Key::Enter => "Enter".to_owned(),
        Key::Space => "Space".to_owned(),
        Key::Backspace => "Backspace".to_owned(),
        Key::Delete => "Delete".to_owned(),
        Key::Home => "Home".to_owned(),
        Key::End => "End".to_owned(),
        Key::PageUp => "PageUp".to_owned(),
        Key::PageDown => "PageDown".to_owned(),
        Key::Tab => "Tab".to_owned(),
        Key::Minus => "-".to_owned(),
        Key::Plus => "+".to_owned(),
        Key::Equals => "=".to_owned(),
        Key::Slash => "/".to_owned(),
        Key::Comma => ",".to_owned(),
        Key::Period => ".".to_owned(),
        Key::Backtick => "`".to_owned(),
        other => other.name().to_owned(),
    }
}

/// Format a key chord the way the shortcut sheet and `settings.json` expect
/// it, for example `Ctrl+Shift+P`, `Alt+Up`, `Ctrl+/` or `F5`.
pub fn format_shortcut(key: Key, modifiers: Modifiers) -> String {
    let mut parts: Vec<String> = Vec::new();
    if modifiers.command {
        parts.push("Ctrl".to_owned());
    }
    if modifiers.alt {
        parts.push("Alt".to_owned());
    }
    if modifiers.shift {
        parts.push("Shift".to_owned());
    }
    parts.push(key_display(key));
    parts.join("+")
}

/// Parse a chord string from the shortcut editor or `settings.json`.
pub fn parse_shortcut(spec: &str) -> Option<(Modifiers, Key)> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for raw in spec.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmd" | "command" | "super" | "meta" => {
                modifiers |= Modifiers::COMMAND;
            }
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" | "option" => modifiers |= Modifiers::ALT,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Key::from_name(token);
                key?;
            }
        }
    }
    let key = key?;
    if matches!(key, Key::Copy | Key::Cut | Key::Paste) {
        return None;
    }
    Some((modifiers, key))
}

/// Build the chord label from a captured key event's modifiers.
pub fn chord_from_key(key: Key, modifiers: Modifiers) -> Option<String> {
    if matches!(key, Key::Copy | Key::Cut | Key::Paste) {
        return None;
    }
    let mut normalized = Modifiers::NONE;
    if modifiers.command {
        normalized |= Modifiers::COMMAND;
    }
    if modifiers.alt {
        normalized |= Modifiers::ALT;
    }
    if modifiers.shift {
        normalized |= Modifiers::SHIFT;
    }
    Some(format_shortcut(key, normalized))
}

/// Resolve the active shortcut bindings after applying user overrides.
pub fn effective_shortcut_bindings(
    overrides: &BTreeMap<String, String>,
) -> Vec<(Modifiers, Key, CommandId)> {
    let mut bindings = shortcut_bindings();
    for (command_key, chord) in overrides {
        let Some(command) = COMMANDS
            .iter()
            .find(|definition| definition.id.config_key() == command_key)
            .map(|definition| definition.id)
        else {
            continue;
        };
        bindings.retain(|(_, _, id)| *id != command);
        if let Some((modifiers, key)) = parse_shortcut(chord) {
            bindings.retain(|(existing_mods, existing_key, _)| {
                !(*existing_mods == modifiers && *existing_key == key)
            });
            bindings.push((modifiers, key, command));
        }
    }
    // More specific chords must be tested before less specific ones because
    // egui's logical modifier matching ignores extra Shift/Alt.
    bindings.sort_by_key(|(modifiers, _, _)| std::cmp::Reverse(modifier_count(*modifiers)));
    bindings
}

/// Display label for a command, honouring an override when present.
pub fn effective_shortcut_label(id: CommandId, overrides: &BTreeMap<String, String>) -> String {
    if let Some(override_value) = overrides.get(id.config_key()) {
        if override_value.trim().is_empty() {
            return String::new();
        }
        return parse_shortcut(override_value)
            .map(|(modifiers, key)| format_shortcut(key, modifiers))
            .unwrap_or_else(|| override_value.clone());
    }
    COMMANDS
        .iter()
        .find(|definition| definition.id == id)
        .map_or_else(String::new, |definition| definition.shortcut.to_owned())
}

/// Return the command already using `chord` (ignoring `command` itself), if
/// any. Used to reject conflicting rebinds in the shortcut editor.
pub fn shortcut_conflict(
    overrides: &BTreeMap<String, String>,
    command: CommandId,
    chord: &str,
) -> Option<&'static str> {
    let (modifiers, key) = parse_shortcut(chord)?;
    effective_shortcut_bindings(overrides)
        .into_iter()
        .find(|(existing_mods, existing_key, id)| {
            *id != command && *existing_mods == modifiers && *existing_key == key
        })
        .map(|(_, _, id)| command_label(id))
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
        (command | alt, Key::S, SaveAll),
        (command, Key::S, Save),
        (command | shift, Key::F, SearchInFiles),
        (command | shift, Key::E, ShowExplorer),
        (command | shift, Key::G, ShowGit),
        (command | alt, Key::T, ToggleTheme),
        (command | shift, Key::U, ToggleOutput),
        (command, Key::Backtick, OpenConsole),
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

    #[test]
    fn shortcut_strings_round_trip_and_reject_invalid_input() {
        assert_eq!(
            parse_shortcut("Ctrl+Shift+P"),
            Some((Modifiers::COMMAND | Modifiers::SHIFT, Key::P))
        );
        assert_eq!(
            format_shortcut(Key::P, Modifiers::COMMAND | Modifiers::SHIFT),
            "Ctrl+Shift+P"
        );
        assert_eq!(format_shortcut(Key::Slash, Modifiers::COMMAND), "Ctrl+/");
        assert_eq!(format_shortcut(Key::ArrowUp, Modifiers::ALT), "Alt+Up");
        assert_eq!(format_shortcut(Key::F5, Modifiers::NONE), "F5");
        for spec in [
            "Ctrl+Shift+P",
            "Ctrl+/",
            "Alt+Up",
            "Shift+F5",
            "F5",
            "Ctrl+Alt+S",
            "Ctrl+,",
            "Ctrl+0",
            "Ctrl+Shift+Down",
            "Ctrl+`",
        ] {
            let (modifiers, key) = parse_shortcut(spec).unwrap_or_else(|| panic!("{spec}"));
            assert_eq!(
                parse_shortcut(&format_shortcut(key, modifiers)),
                Some((modifiers, key)),
                "{spec}"
            );
        }
        assert!(parse_shortcut("").is_none());
        assert!(parse_shortcut("Ctrl+").is_none());
        assert!(parse_shortcut("Nope+G").is_none());
        assert!(parse_shortcut("A+B").is_none());
        assert!(parse_shortcut("Ctrl+Copy").is_none());
    }

    #[test]
    fn keybindings_overrides_replace_defaults_and_detect_conflicts() {
        let mut overrides = BTreeMap::new();
        assert_eq!(effective_shortcut_label(Save, &overrides), "Ctrl+S");
        overrides.insert("save".to_owned(), "Ctrl+Alt+Shift+S".to_owned());
        let bindings = effective_shortcut_bindings(&overrides);
        assert!(!bindings.iter().any(|(mods, key, id)| {
            *id == Save && *mods == Modifiers::COMMAND && *key == Key::S
        }));
        assert!(bindings.iter().any(|(mods, key, id)| {
            *id == Save
                && *mods == (Modifiers::COMMAND | Modifiers::SHIFT | Modifiers::ALT)
                && *key == Key::S
        }));
        assert_eq!(
            effective_shortcut_label(Save, &overrides),
            "Ctrl+Alt+Shift+S"
        );
        // Ctrl+S was freed when Save moved to another chord.
        assert_eq!(shortcut_conflict(&overrides, Find, "Ctrl+S"), None);
        assert_eq!(
            shortcut_conflict(&overrides, Find, "Ctrl+Alt+Shift+S"),
            Some("Save")
        );
        assert_eq!(
            shortcut_conflict(&overrides, Find, "Ctrl+Shift+S"),
            Some("Save As…")
        );
        assert_eq!(
            shortcut_conflict(&overrides, Find, "Ctrl+Shift+Alt+F"),
            None
        );
        // Clearing an override unbinds the command and frees its old chord.
        let mut freed = overrides.clone();
        freed.insert("save".to_owned(), String::new());
        assert_eq!(shortcut_conflict(&freed, Find, "Ctrl+S"), None);
        assert_eq!(effective_shortcut_label(Save, &freed), "");
        // More specific chords are sorted before less specific ones.
        let defaults = effective_shortcut_bindings(&BTreeMap::new());
        let position = |wanted: CommandId| {
            defaults
                .iter()
                .position(|(_, _, id)| *id == wanted)
                .expect("binding exists")
        };
        assert!(position(CommandPalette) < position(QuickOpen));
        assert!(position(StopTask) < position(RunDefaultTask));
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
