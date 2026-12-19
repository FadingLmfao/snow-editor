//! Shortcut parsing/formatting, default key bindings, user overrides and
//! conflict detection for the command catalogue.

use std::collections::BTreeMap;

use eframe::egui::{Key, Modifiers};

use super::{COMMANDS, CommandId, command_label};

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
    if modifiers.shift {
        parts.push("Shift".to_owned());
    }
    if modifiers.alt {
        parts.push("Alt".to_owned());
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
        (Modifiers::NONE, Key::F12, GoToDefinition),
        (command | shift, Key::I, ShowHover),
        (command, Key::Space, TriggerCompletion),
        (shift | alt, Key::F, FormatDocument),
        (Modifiers::NONE, Key::F8, NextDiagnostic),
        (shift, Key::F8, PreviousDiagnostic),
    ]
}

/// Format a shortcut chord for display on the current platform.
pub fn encode_shortcut(shortcut: &str) -> String {
    if cfg!(target_os = "macos") {
        shortcut.replace("Ctrl+", "⌘").replace("Alt+", "⌥")
    } else {
        shortcut.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CommandId::*;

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
            "Ctrl+Shift+Alt+S"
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
    fn unbinding_survives_settings_round_trip_and_removes_alternate_chords() {
        let mut overrides = BTreeMap::new();
        overrides.insert(CommandPalette.config_key().to_owned(), String::new());
        let json = serde_json::to_string(&overrides).unwrap();
        let restored = serde_json::from_str(&json).unwrap();
        assert_eq!(effective_shortcut_label(CommandPalette, &restored), "");
        assert!(
            effective_shortcut_bindings(&restored)
                .iter()
                .all(|(_, _, command)| *command != CommandPalette)
        );
        assert_eq!(shortcut_conflict(&restored, Find, "F1"), None);
        assert_eq!(shortcut_conflict(&restored, Find, "Ctrl+Shift+P"), None);
        assert_eq!(effective_shortcut_label(QuickOpen, &restored), "Ctrl+P");
        overrides.clear();
        assert!(
            effective_shortcut_bindings(&overrides)
                .iter()
                .filter(|(_, _, command)| *command == CommandPalette)
                .count()
                == 2
        );
    }

    #[test]
    fn shortcut_labels_are_platform_appropriate() {
        let label = encode_shortcut("Ctrl+Shift+P");
        if cfg!(target_os = "macos") {
            assert_eq!(label, "⌘Shift+P");
        } else {
            assert_eq!(label, "Ctrl+Shift+P");
        }
    }
}
