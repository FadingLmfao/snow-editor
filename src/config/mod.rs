//! User preferences and recent workspaces.
//!
//! Settings live in a small JSON file under the platform's per-user config
//! directory. Loading is deliberately forgiving — a corrupt file falls back to
//! defaults and reports a warning instead of preventing the editor from
//! starting — while every value is validated and clamped after deserialization.

pub mod drafts;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::theme::ThemeKind;

pub const MAX_RECENT_FOLDERS: usize = 8;
pub const MAX_SESSION_FILES: usize = 24;
/// Upper bounds applied to user-supplied language-server overrides.
pub const MAX_LSP_SERVERS: usize = 32;
pub const MAX_LSP_LANGUAGE_KEY_LEN: usize = 32;
pub const MAX_LSP_COMMAND_CHARS: usize = 512;
pub const MAX_LSP_ARGS: usize = 32;
pub const MAX_LSP_ARG_CHARS: usize = 512;
pub const MIN_FONT_SIZE: f32 = 11.0;
pub const MAX_FONT_SIZE: f32 = 28.0;
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeKind,
    pub font_size: f32,
    pub tab_width: usize,
    pub insert_spaces: bool,
    /// Periodically save dirty documents that already have a path on disk.
    pub auto_save: bool,
    pub recent_folders: Vec<PathBuf>,
    /// Open documents remembered for session restore on the next launch.
    pub session_files: Vec<PathBuf>,
    /// Active document from the previous session, if it is in `session_files`.
    pub active_file: Option<PathBuf>,
    /// User shortcut overrides: command config key -> chord (e.g. `save` -> `Ctrl+S`).
    pub keybindings: BTreeMap<String, String>,
    /// Whether language-server features (diagnostics, completion, hover, format)
    /// are active. On by default so auto-detected servers work out of the box.
    pub lsp_enabled: bool,
    /// Format the active document with its language server before saving, when
    /// the server advertises formatting support.
    pub lsp_format_on_save: bool,
    /// Per-language server overrides keyed by language id (e.g. `rust`). An
    /// empty map means "only auto-detect servers on `PATH`"; an entry with an
    /// empty `command` disables that language.
    pub lsp_servers: BTreeMap<String, crate::lsp::LspServerConfig>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::GlacierNight,
            font_size: DEFAULT_FONT_SIZE,
            tab_width: 4,
            insert_spaces: true,
            auto_save: false,
            recent_folders: Vec::new(),
            session_files: Vec::new(),
            active_file: None,
            keybindings: BTreeMap::new(),
            lsp_enabled: true,
            lsp_format_on_save: true,
            lsp_servers: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Clamp untrusted values from disk or the UI into supported ranges.
    pub fn sanitize(&mut self) {
        if !self.font_size.is_finite() {
            self.font_size = DEFAULT_FONT_SIZE;
        }
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.tab_width = self.tab_width.clamp(1, 8);
        self.recent_folders.retain(|path| path.is_absolute());
        let mut unique: Vec<PathBuf> = Vec::new();
        for path in self.recent_folders.drain(..) {
            if !unique.contains(&path) {
                unique.push(path);
            }
            if unique.len() >= MAX_RECENT_FOLDERS {
                break;
            }
        }
        self.recent_folders = unique;

        self.session_files.retain(|path| path.is_absolute());
        let mut seen: Vec<PathBuf> = Vec::new();
        for path in self.session_files.drain(..) {
            if !seen.contains(&path) {
                seen.push(path);
            }
            if seen.len() >= MAX_SESSION_FILES {
                break;
            }
        }
        self.session_files = seen;
        if let Some(active) = &self.active_file
            && (!active.is_absolute() || !self.session_files.contains(active))
        {
            self.active_file = None;
        }
        self.keybindings.retain(|command, chord| {
            !command.trim().is_empty()
                && command.len() <= 48
                && chord.len() <= 40
                && !chord.chars().any(char::is_control)
        });

        // Language-server overrides come from disk or hand-edited JSON and are
        // treated as untrusted: only sane language ids and commands survive,
        // and every bound is enforced so a corrupt file cannot launch an
        // arbitrarily large command line. An empty (or whitespace-only) command
        // is the registry's explicit "disable this language" marker, so it is
        // kept with its arguments cleared; a command that is non-empty but
        // contains control characters or exceeds the bound drops the entry.
        // Invalid or over-long arguments drop just that argument. Iterating the
        // `BTreeMap` keeps the 32-entry bound deterministic: the lowest
        // language ids win and re-sanitizing is a no-op.
        let mut servers = BTreeMap::new();
        for (language, mut server) in std::mem::take(&mut self.lsp_servers) {
            if servers.len() >= MAX_LSP_SERVERS {
                break;
            }
            if !valid_lsp_language_key(&language) {
                continue;
            }
            let trimmed = server.command.trim();
            if trimmed.is_empty() {
                server.command.clear();
                server.args.clear();
                servers.insert(language, server);
                continue;
            }
            let Some(command) = sanitize_lsp_command(trimmed) else {
                continue;
            };
            let args = server
                .args
                .iter()
                .filter_map(|arg| sanitize_lsp_arg(arg))
                .take(MAX_LSP_ARGS)
                .collect();
            server.command = command;
            server.args = args;
            servers.insert(language, server);
        }
        self.lsp_servers = servers;
    }

    /// Record a folder as most-recently-used, moving it to the front.
    pub fn remember_folder(&mut self, folder: &Path) {
        let folder = folder.to_path_buf();
        self.recent_folders.retain(|existing| existing != &folder);
        self.recent_folders.insert(0, folder);
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
    }

    pub fn last_folder(&self) -> Option<&Path> {
        self.recent_folders.first().map(PathBuf::as_path)
    }

    /// Remember the current open documents and active document for session
    /// restore. Untitled buffers are naturally absent (they have no path).
    pub fn remember_session(&mut self, files: &[PathBuf], active: Option<&Path>) {
        self.session_files.clear();
        for file in files {
            if file.is_absolute()
                && !self.session_files.contains(file)
                && self.session_files.len() < MAX_SESSION_FILES
            {
                self.session_files.push(file.clone());
            }
        }
        self.active_file = active
            .filter(|path| path.is_absolute())
            .map(Path::to_path_buf)
            .filter(|path| self.session_files.contains(path));
    }

    pub fn load() -> LoadOutcome {
        let Some(path) = config_path() else {
            return LoadOutcome {
                settings: Settings::default(),
                warning: None,
            };
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> LoadOutcome {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return LoadOutcome {
                    settings: Settings::default(),
                    warning: None,
                };
            }
            Err(error) => {
                return LoadOutcome {
                    settings: Settings::default(),
                    warning: Some(format!(
                        "Could not read preferences at `{}` ({error}); using defaults.",
                        path.display()
                    )),
                };
            }
        };
        match serde_json::from_slice::<Settings>(&bytes) {
            Ok(mut settings) => {
                settings.sanitize();
                LoadOutcome {
                    settings,
                    warning: None,
                }
            }
            Err(error) => LoadOutcome {
                settings: Settings::default(),
                warning: Some(format!(
                    "Preferences at `{}` are invalid ({error}); using defaults.",
                    path.display()
                )),
            },
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = config_path() else {
            return Err("could not determine a user config directory".to_owned());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let Some(parent) = path.parent() else {
            return Err(format!("`{}` has no parent directory", path.display()));
        };
        fs::create_dir_all(parent)
            .map_err(|error| format!("create config directory `{}`: {error}", parent.display()))?;
        let mut sanitized = self.clone();
        sanitized.sanitize();
        let json = serde_json::to_vec_pretty(&sanitized)
            .map_err(|error| format!("serialize preferences: {error}"))?;
        fs::write(path, json)
            .map_err(|error| format!("write preferences `{}`: {error}", path.display()))
    }
}

/// Language ids are non-empty lowercase ASCII identifiers (`rust`, `c_sharp`).
fn valid_lsp_language_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_LSP_LANGUAGE_KEY_LEN
        && key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

/// Trim and validate a server command; `None` drops the whole entry because a
/// command containing control characters or exceeding the bound is not runnable.
fn sanitize_lsp_command(command: &str) -> Option<String> {
    let command = command.trim();
    if command.is_empty()
        || command.chars().count() > MAX_LSP_COMMAND_CHARS
        || command.chars().any(char::is_control)
    {
        return None;
    }
    Some(command.to_owned())
}

/// Validate one argument. Arguments are preserved verbatim because spaces can
/// be meaningful; control characters or over-long values drop that argument.
fn sanitize_lsp_arg(arg: &str) -> Option<String> {
    if arg.chars().count() > MAX_LSP_ARG_CHARS || arg.chars().any(char::is_control) {
        return None;
    }
    Some(arg.to_owned())
}

pub struct LoadOutcome {
    pub settings: Settings,
    pub warning: Option<String>,
}

/// `%APPDATA%\SnowEditor\settings.json` on Windows, the XDG config directory
/// elsewhere, with sensible fallbacks when environment variables are absent.
pub fn config_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
            std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData/Roaming"))
        })
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    }?;
    Some(base.join("SnowEditor").join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        // Tests run in parallel; give every caller its own directory.
        base.join(format!(
            "config-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn lsp_server(command: &str, args: &[&str]) -> crate::lsp::LspServerConfig {
        crate::lsp::LspServerConfig {
            command: command.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    #[test]
    fn defaults_are_valid() {
        let mut settings = Settings::default();
        settings.sanitize();
        assert_eq!(settings.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(settings.tab_width, 4);
        assert_eq!(settings.theme, ThemeKind::GlacierNight);
        assert!(!settings.auto_save);
        assert!(settings.lsp_enabled);
        assert!(settings.lsp_format_on_save);
        assert!(settings.lsp_servers.is_empty());
    }

    #[test]
    fn sanitize_clamps_and_deduplicates() {
        let mut settings = Settings {
            theme: ThemeKind::PaperSnow,
            font_size: 999.0,
            tab_width: 0,
            insert_spaces: false,
            recent_folders: vec![
                PathBuf::from("relative/path"),
                PathBuf::from("C:\\work\\one"),
                PathBuf::from("C:\\work\\one"),
                PathBuf::from("C:\\work\\two"),
            ],
            ..Settings::default()
        };
        settings.sanitize();
        assert_eq!(settings.font_size, MAX_FONT_SIZE);
        assert_eq!(settings.tab_width, 1);
        assert_eq!(
            settings.recent_folders,
            vec![
                PathBuf::from("C:\\work\\one"),
                PathBuf::from("C:\\work\\two")
            ]
        );
    }

    #[test]
    fn nan_font_size_falls_back_to_default() {
        let mut settings = Settings {
            font_size: f32::NAN,
            ..Settings::default()
        };
        settings.sanitize();
        assert_eq!(settings.font_size, DEFAULT_FONT_SIZE);
    }

    #[test]
    fn remember_folder_dedupes_and_caps() {
        let mut settings = Settings::default();
        for index in 0..12 {
            settings.remember_folder(Path::new(&format!("C:\\work\\{index}")));
        }
        assert_eq!(settings.recent_folders.len(), MAX_RECENT_FOLDERS);
        assert_eq!(settings.last_folder(), Some(Path::new("C:\\work\\11")));

        settings.remember_folder(Path::new("C:\\work\\5"));
        assert_eq!(settings.last_folder(), Some(Path::new("C:\\work\\5")));
        assert_eq!(
            settings
                .recent_folders
                .iter()
                .filter(|path| path.ends_with("5"))
                .count(),
            1
        );
    }

    #[test]
    fn remember_session_filters_dedupes_caps_and_validates_active() {
        let mut settings = Settings::default();
        let files: Vec<PathBuf> = (0..30)
            .map(|index| PathBuf::from(format!("C:\\work\\file{index}.rs")))
            .collect();
        settings.remember_session(&files, Some(Path::new("C:\\work\\file2.rs")));
        assert_eq!(settings.session_files.len(), MAX_SESSION_FILES);
        assert_eq!(
            settings.active_file.as_deref(),
            Some(Path::new("C:\\work\\file2.rs"))
        );
        settings.remember_session(
            &[
                PathBuf::from("relative.rs"),
                PathBuf::from("C:\\a.rs"),
                PathBuf::from("C:\\a.rs"),
            ],
            Some(Path::new("C:\\missing.rs")),
        );
        assert_eq!(settings.session_files, vec![PathBuf::from("C:\\a.rs")]);
        assert_eq!(settings.active_file, None);
    }

    #[test]
    fn save_load_round_trip() {
        let dir = scratch_dir();
        let path = dir.join("settings.json");
        let mut settings = Settings {
            theme: ThemeKind::PaperSnow,
            font_size: 16.5,
            tab_width: 2,
            insert_spaces: true,
            recent_folders: vec![PathBuf::from("C:\\work\\snow")],
            ..Settings::default()
        };
        settings.remember_folder(Path::new("C:\\work\\snow"));
        settings.save_to(&path).unwrap();

        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.settings.theme, ThemeKind::PaperSnow);
        assert_eq!(loaded.settings.font_size, 16.5);
        assert_eq!(loaded.settings.tab_width, 2);
        assert_eq!(loaded.settings.recent_folders, settings.recent_folders);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_file_uses_defaults_without_warning() {
        let dir = scratch_dir();
        let path = dir.join("does-not-exist.json");
        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.settings, Settings::default());
    }

    #[test]
    fn corrupt_file_uses_defaults_and_warns() {
        let dir = scratch_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broken.json");
        fs::write(&path, "{ this is not json").unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.as_deref().unwrap_or("").contains("invalid"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_fields_defaulted() {
        let dir = scratch_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("partial.json");
        fs::write(&path, r#"{"theme":"paper-snow","future_option":true}"#).unwrap();
        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.settings.theme, ThemeKind::PaperSnow);
        assert_eq!(loaded.settings.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(loaded.settings.tab_width, 4);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pre_lsp_settings_json_loads_with_lsp_defaults() {
        let dir = scratch_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pre-lsp.json");
        fs::write(&path, r#"{"theme":"paper-snow","auto_save":true}"#).unwrap();
        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.settings.lsp_enabled);
        assert!(loaded.settings.lsp_format_on_save);
        assert!(loaded.settings.lsp_servers.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lsp_settings_round_trip_through_disk() {
        let dir = scratch_dir();
        let path = dir.join("settings.json");
        let settings = Settings {
            lsp_enabled: false,
            lsp_format_on_save: false,
            lsp_servers: BTreeMap::from([
                ("rust".to_owned(), lsp_server("rust-analyzer", &["--stdio"])),
                (
                    "typescript".to_owned(),
                    lsp_server("typescript-language-server", &["--stdio"]),
                ),
                (
                    "python".to_owned(),
                    lsp_server("pyright-langserver", &["--stdio", "--flag value"]),
                ),
                // An empty command is an explicit per-language disable marker.
                ("go".to_owned(), lsp_server("", &[])),
            ]),
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();

        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert!(!loaded.settings.lsp_enabled);
        assert!(!loaded.settings.lsp_format_on_save);
        assert_eq!(loaded.settings.lsp_servers, settings.lsp_servers);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lsp_sanitize_drops_invalid_keys_and_commands() {
        let long_command = "c".repeat(MAX_LSP_COMMAND_CHARS + 1);
        let long_key = "k".repeat(MAX_LSP_LANGUAGE_KEY_LEN + 1);
        let mut settings = Settings {
            lsp_servers: BTreeMap::from([
                (
                    "rust".to_owned(),
                    lsp_server("  rust-analyzer  ", &["--stdio"]),
                ),
                (
                    "c_sharp-2".to_owned(),
                    lsp_server("csharp-ls", &["--stdio"]),
                ),
                (
                    "typescript".to_owned(),
                    lsp_server("typescript-language-server", &["--stdio"]),
                ),
                ("".to_owned(), lsp_server("empty-key", &[])),
                ("Rust".to_owned(), lsp_server("upper-key", &[])),
                ("bad key".to_owned(), lsp_server("space-key", &[])),
                ("bad!".to_owned(), lsp_server("symbol-key", &[])),
                (long_key, lsp_server("long-key", &[])),
                ("blank".to_owned(), lsp_server("   ", &["--ignored"])),
                ("control".to_owned(), lsp_server("server\ninject", &[])),
                ("too-long".to_owned(), lsp_server(&long_command, &[])),
            ]),
            ..Settings::default()
        };
        settings.sanitize();

        assert_eq!(
            settings.lsp_servers.keys().cloned().collect::<Vec<_>>(),
            vec![
                "blank".to_owned(),
                "c_sharp-2".to_owned(),
                "rust".to_owned(),
                "typescript".to_owned()
            ]
        );
        // Whitespace-only commands are kept as disable markers, args cleared.
        assert_eq!(settings.lsp_servers["blank"].command, "");
        assert!(settings.lsp_servers["blank"].args.is_empty());
        assert_eq!(settings.lsp_servers["rust"].command, "rust-analyzer");
        assert_eq!(
            settings.lsp_servers["rust"].args,
            vec!["--stdio".to_owned()]
        );
    }

    #[test]
    fn lsp_sanitize_keeps_empty_command_as_disable_marker() {
        let mut settings = Settings {
            lsp_servers: BTreeMap::from([
                ("go".to_owned(), lsp_server("   ", &["--stdio"])),
                ("rust".to_owned(), lsp_server("", &[])),
                ("Bad".to_owned(), lsp_server("", &[])),
                ("bad!".to_owned(), lsp_server("", &[])),
            ]),
            ..Settings::default()
        };
        settings.sanitize();

        // Invalid keys are dropped even when the command is an empty disable
        // marker; valid disable markers survive with arguments cleared.
        assert_eq!(
            settings.lsp_servers.keys().cloned().collect::<Vec<_>>(),
            vec!["go".to_owned(), "rust".to_owned()]
        );
        assert_eq!(settings.lsp_servers["go"].command, "");
        assert!(settings.lsp_servers["go"].args.is_empty());
        assert_eq!(settings.lsp_servers["rust"].command, "");
        assert!(settings.lsp_servers["rust"].args.is_empty());
    }

    #[test]
    fn empty_command_override_survives_settings_json_round_trip() {
        let dir = scratch_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("disable.json");
        fs::write(
            &path,
            r#"{"lsp_servers":{"rust":{"command":""},"go":{"command":"  "}}}"#,
        )
        .unwrap();
        let loaded = Settings::load_from(&path);
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.settings.lsp_servers.len(), 2);
        assert_eq!(loaded.settings.lsp_servers["rust"].command, "");
        assert_eq!(loaded.settings.lsp_servers["go"].command, "");

        // Re-saving must not silently re-enable a disabled language: the marker
        // survives load -> save -> load unchanged.
        loaded.settings.save_to(&path).unwrap();
        let reloaded = Settings::load_from(&path);
        assert!(reloaded.warning.is_none());
        assert_eq!(reloaded.settings.lsp_servers, loaded.settings.lsp_servers);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lsp_sanitize_bounds_and_filters_args() {
        let long_arg = "a".repeat(MAX_LSP_ARG_CHARS + 1);
        let mut args = vec![
            "--stdio".to_owned(),
            "with space".to_owned(),
            "bad\narg".to_owned(),
            "nul\0arg".to_owned(),
            long_arg,
            String::new(),
        ];
        for index in 0..40 {
            args.push(format!("--flag{index}"));
        }
        let mut settings = Settings {
            lsp_servers: BTreeMap::from([("rust".to_owned(), lsp_server("rust-analyzer", &[]))]),
            ..Settings::default()
        };
        settings.lsp_servers.get_mut("rust").unwrap().args = args;
        settings.sanitize();

        let server = &settings.lsp_servers["rust"];
        assert_eq!(server.args.len(), MAX_LSP_ARGS);
        assert_eq!(server.args[0], "--stdio");
        assert_eq!(server.args[1], "with space");
        assert_eq!(server.args[2], "");
        assert_eq!(server.args[3], "--flag0");
        assert!(
            server
                .args
                .iter()
                .all(|arg| !arg.chars().any(char::is_control))
        );
        assert!(
            server
                .args
                .iter()
                .all(|arg| arg.chars().count() <= MAX_LSP_ARG_CHARS)
        );
    }

    #[test]
    fn lsp_sanitize_caps_server_count_deterministically() {
        let mut servers = BTreeMap::new();
        for index in 0..(MAX_LSP_SERVERS + 8) {
            // Every fifth entry is an empty-command disable marker: it still
            // occupies one of the 32 slots.
            let server = if index % 5 == 0 {
                lsp_server("  ", &["--ignored"])
            } else {
                lsp_server(&format!("server-{index:02}"), &[])
            };
            servers.insert(format!("lang{index:02}"), server);
        }
        let mut settings = Settings {
            lsp_servers: servers,
            ..Settings::default()
        };
        settings.sanitize();

        assert_eq!(settings.lsp_servers.len(), MAX_LSP_SERVERS);
        assert!(settings.lsp_servers.contains_key("lang00"));
        assert!(settings.lsp_servers.contains_key("lang31"));
        assert!(!settings.lsp_servers.contains_key("lang32"));
        assert!(!settings.lsp_servers.contains_key("lang39"));
        assert_eq!(settings.lsp_servers["lang00"].command, "");
        assert!(settings.lsp_servers["lang00"].args.is_empty());
        assert_eq!(settings.lsp_servers["lang30"].command, "");
        assert_eq!(settings.lsp_servers["lang31"].command, "server-31");
        let once = settings.lsp_servers.clone();
        settings.sanitize();
        assert_eq!(settings.lsp_servers, once);
    }
}
