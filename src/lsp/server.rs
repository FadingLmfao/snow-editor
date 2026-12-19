//! Language-server registry: language detection, built-in candidates, user
//! overrides and executable resolution.
//!
//! Snow Editor maps a file to an LSP language id purely by extension so that
//! languages the syntax highlighter does not know (Go, C#, Java, Lua, ...) can
//! still get a server. For each language the settings may override the server
//! (`lsp_servers[language_id]`): a non-empty command wins over the built-in
//! candidates, and an empty command disables the language. Without an override
//! the first built-in candidate whose executable is found on `PATH` is used.
//!
//! Executable resolution is a plain path lookup — no `where`/`which` process is
//! spawned. It is split into a pure helper ([`find_executable_in`]) that tests
//! drive with temporary directories and the environment-backed wrapper
//! ([`resolve_executable`]); the lookup rules are: a command containing a path
//! separator is checked as a path, anything else is searched in `PATH`
//! directories, and on Windows `PATHEXT` extensions are appended. On Unix a
//! candidate must carry an execute bit; on Windows file existence is enough
//! because the OS resolves executable types.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// One user-configured language server, stored under `lsp_servers` in
/// `settings.json` keyed by language id. An empty `command` disables the
/// language.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LspServerConfig {
    pub command: String,
    pub args: Vec<String>,
}

/// Settings that drive the LSP service. Mirrored from `config::Settings` by
/// the app; kept separate so the `lsp` domain stays independent of config.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LspSettings {
    pub enabled: bool,
    pub format_on_save: bool,
    pub servers: BTreeMap<String, LspServerConfig>,
}

/// One built-in language: id, human label, file extensions and candidate
/// servers in preference order.
struct LanguageSpec {
    id: &'static str,
    label: &'static str,
    extensions: &'static [&'static str],
    servers: &'static [(&'static str, &'static [&'static str])],
}

/// Built-in language table. This is the single source of truth for extension
/// mapping, labels and candidate servers so the three can never drift apart.
const LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        id: "rust",
        label: "Rust",
        extensions: &["rs"],
        servers: &[("rust-analyzer", &[])],
    },
    LanguageSpec {
        id: "javascript",
        label: "JavaScript",
        extensions: &["js", "mjs", "cjs"],
        servers: &[("typescript-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "javascriptreact",
        label: "JavaScript (JSX)",
        extensions: &["jsx"],
        servers: &[("typescript-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "typescript",
        label: "TypeScript",
        extensions: &["ts", "mts", "cts"],
        servers: &[("typescript-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "typescriptreact",
        label: "TypeScript (TSX)",
        extensions: &["tsx"],
        servers: &[("typescript-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "python",
        label: "Python",
        extensions: &["py", "pyi", "pyw"],
        servers: &[("pyright-langserver", &["--stdio"]), ("pylsp", &[])],
    },
    LanguageSpec {
        id: "go",
        label: "Go",
        extensions: &["go"],
        servers: &[("gopls", &[])],
    },
    LanguageSpec {
        id: "c",
        label: "C",
        extensions: &["c", "h"],
        servers: &[("clangd", &[])],
    },
    LanguageSpec {
        id: "cpp",
        label: "C++",
        extensions: &["cc", "cpp", "cxx", "c++", "hh", "hpp", "hxx", "h++", "inl"],
        servers: &[("clangd", &[])],
    },
    LanguageSpec {
        id: "java",
        label: "Java",
        extensions: &["java"],
        servers: &[],
    },
    LanguageSpec {
        id: "csharp",
        label: "C#",
        extensions: &["cs"],
        servers: &[],
    },
    LanguageSpec {
        id: "kotlin",
        label: "Kotlin",
        extensions: &["kt", "kts"],
        servers: &[],
    },
    LanguageSpec {
        id: "swift",
        label: "Swift",
        extensions: &["swift"],
        servers: &[],
    },
    LanguageSpec {
        id: "zig",
        label: "Zig",
        extensions: &["zig"],
        servers: &[],
    },
    LanguageSpec {
        id: "lua",
        label: "Lua",
        extensions: &["lua"],
        servers: &[("lua-language-server", &[])],
    },
    LanguageSpec {
        id: "shellscript",
        label: "Shell Script",
        extensions: &["sh", "bash", "zsh", "fish", "ksh", "dash", "ash"],
        servers: &[("bash-language-server", &["start"])],
    },
    LanguageSpec {
        id: "json",
        label: "JSON",
        extensions: &["json", "jsonc", "json5", "geojson", "webmanifest"],
        servers: &[("vscode-json-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "html",
        label: "HTML",
        extensions: &["html", "htm", "xhtml"],
        servers: &[("vscode-html-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "css",
        label: "CSS",
        extensions: &["css", "scss", "sass", "less"],
        servers: &[("vscode-css-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "yaml",
        label: "YAML",
        extensions: &["yaml", "yml"],
        servers: &[("yaml-language-server", &["--stdio"])],
    },
    LanguageSpec {
        id: "toml",
        label: "TOML",
        extensions: &["toml"],
        servers: &[("taplo", &["lsp", "stdio"])],
    },
    LanguageSpec {
        id: "markdown",
        label: "Markdown",
        extensions: &["md", "markdown", "mdx", "mkd"],
        servers: &[("marksman", &["server"])],
    },
];

/// LSP language id for `path`, determined by file extension (case-insensitive).
/// Returns `None` for unknown extensions and extensionless files.
pub fn language_id_for_path(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|language| {
            language
                .extensions
                .iter()
                .any(|candidate| *candidate == extension)
        })
        .map(|language| language.id)
}

/// Human-readable label for a language id. Built-in ids map to e.g. `"Rust"`,
/// `"C++"`; unknown ids (custom `lsp_servers` keys) return `"Unknown"` —
/// [`crate::lsp::LspService`] uses the raw id for those instead.
pub fn language_label(language_id: &str) -> &'static str {
    builtin_label(language_id).unwrap_or("Unknown")
}

/// Built-in label, or `None` when `language_id` is not a built-in language.
pub(crate) fn builtin_label(language_id: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|language| language.id == language_id)
        .map(|language| language.label)
}

/// Built-in candidate servers for `language_id`, in preference order. Each
/// entry is `(program, args)`; empty for languages that only work with an
/// explicit `lsp_servers` override, and for unknown ids.
pub fn builtin_servers(language_id: &str) -> &'static [(&'static str, &'static [&'static str])] {
    LANGUAGES
        .iter()
        .find(|language| language.id == language_id)
        .map(|language| language.servers)
        .unwrap_or(&[])
}

/// The server that would be started for `language_id` under `settings`, if one
/// is enabled and resolvable.
///
/// An override in `settings.servers` wins; an override with an empty command
/// disables the language; without an override the first built-in candidate
/// found on `PATH` is returned. Returns `None` when LSP is disabled, the
/// language has no runnable server, or the configured command was not found.
/// The returned config's `command` is the configured/candidate name (not the
/// resolved absolute path), which is what status rows display.
pub fn available_server(language_id: &str, settings: &LspSettings) -> Option<LspServerConfig> {
    if !settings.enabled {
        return None;
    }
    match resolve_availability(language_id, settings) {
        Availability::Available(server) => Some(server.config),
        _ => None,
    }
}

/// What the registry knows about one language under the current settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Availability {
    /// A runnable server: the configured/candidate display config plus the
    /// resolved absolute executable path to spawn.
    Available(ResolvedServer),
    /// An override with an empty command deliberately disables the language.
    OverrideDisabled { config: LspServerConfig },
    /// An override whose configured command was not found.
    OverrideMissing { config: LspServerConfig },
    /// No override and no built-in candidate executable was found.
    MissingBuiltin { tried: Vec<String> },
    /// No override and no built-in server exists for this language id.
    NoBuiltin,
    /// An `lsp_servers` key that no file extension maps to.
    UnknownLanguage { config: LspServerConfig },
}

/// A runnable server: display config plus the resolved executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedServer {
    pub(crate) config: LspServerConfig,
    pub(crate) program: PathBuf,
}

/// Build the availability catalog for every built-in language plus every
/// `lsp_servers` override key. Empty when LSP is disabled.
///
/// The catalog is built once when the service is created or its settings/root
/// change, so per-frame status queries do not repeat `PATH` lookups.
pub(crate) fn build_catalog(settings: &LspSettings) -> BTreeMap<String, Availability> {
    let mut catalog = BTreeMap::new();
    if !settings.enabled {
        return catalog;
    }
    for language in LANGUAGES {
        let availability = match settings.servers.get(language.id) {
            Some(config) => resolve_override(config),
            None => resolve_builtin(language.id),
        };
        catalog.insert(language.id.to_owned(), availability);
    }
    for (language_id, config) in &settings.servers {
        if catalog.contains_key(language_id) {
            continue;
        }
        catalog.insert(
            language_id.clone(),
            Availability::UnknownLanguage {
                config: normalized_config(config),
            },
        );
    }
    catalog
}

/// Resolve one language id against settings without building the whole
/// catalog. Used by [`available_server`].
pub(crate) fn resolve_availability(language_id: &str, settings: &LspSettings) -> Availability {
    if !LANGUAGES.iter().any(|language| language.id == language_id) {
        // Overrides for language ids no file maps to are reported, never
        // selected: a typo or a future language id must not silently start a
        // server for the wrong files.
        return match settings.servers.get(language_id) {
            Some(config) => Availability::UnknownLanguage {
                config: normalized_config(config),
            },
            None => Availability::NoBuiltin,
        };
    }
    if let Some(config) = settings.servers.get(language_id) {
        return resolve_override(config);
    }
    resolve_builtin(language_id)
}

/// Display form of a configured/candidate server, e.g. `rust-analyzer` or
/// `typescript-language-server --stdio`.
pub(crate) fn command_line(config: &LspServerConfig) -> String {
    if config.args.is_empty() {
        config.command.clone()
    } else {
        format!("{} {}", config.command, config.args.join(" "))
    }
}

fn normalized_config(config: &LspServerConfig) -> LspServerConfig {
    LspServerConfig {
        command: config.command.trim().to_owned(),
        args: config.args.clone(),
    }
}

fn resolve_override(config: &LspServerConfig) -> Availability {
    let config = normalized_config(config);
    if config.command.is_empty() {
        return Availability::OverrideDisabled { config };
    }
    match resolve_executable(&config.command) {
        Some(program) => Availability::Available(ResolvedServer { config, program }),
        None => Availability::OverrideMissing { config },
    }
}

fn resolve_builtin(language_id: &str) -> Availability {
    let candidates = builtin_servers(language_id);
    if candidates.is_empty() {
        return Availability::NoBuiltin;
    }
    let mut tried = Vec::with_capacity(candidates.len());
    for (program, args) in candidates {
        tried.push((*program).to_owned());
        if let Some(path) = resolve_executable(program) {
            return Availability::Available(ResolvedServer {
                config: LspServerConfig {
                    command: (*program).to_owned(),
                    args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                },
                program: path,
            });
        }
    }
    Availability::MissingBuiltin { tried }
}

/// Resolve a command to an executable path using the current process
/// environment (`PATH`, and `PATHEXT` on Windows).
///
/// A command containing a path separator is checked directly (relative paths
/// resolve against the current directory); otherwise each `PATH` directory is
/// searched. Returns `None` when nothing executable is found.
pub(crate) fn resolve_executable(program: &str) -> Option<PathBuf> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    let extensions = executable_extensions();
    if has_path_separator(program) {
        let base = Path::new(program);
        return candidate_paths(base, &extensions)
            .into_iter()
            .find(|candidate| is_executable_file(candidate));
    }
    let directories = executable_search_directories();
    find_executable_in(program, &directories, &extensions)
}

/// Pure executable lookup: search `program` (a bare file name) in each
/// directory of `directories`, trying the bare name and each `extensions` entry
/// (the `PATHEXT` list on Windows; empty on Unix).
///
/// Kept free of environment access so tests can pass temporary directories and
/// an explicit extension list without mutating process-global variables.
fn find_executable_in(
    program: &str,
    directories: &[PathBuf],
    extensions: &[String],
) -> Option<PathBuf> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    for directory in directories {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let base = directory.join(program);
        if let Some(found) = candidate_paths(&base, extensions)
            .into_iter()
            .find(|candidate| is_executable_file(candidate))
        {
            return Some(found);
        }
    }
    None
}

/// Candidate file names for `base`: the exact name plus, on Windows, the same
/// name with each `PATHEXT` extension appended (skipping extensions the name
/// already carries).
fn candidate_paths(base: &Path, extensions: &[String]) -> Vec<PathBuf> {
    let mut candidates = vec![base.to_path_buf()];
    let Some(name) = base.file_name().and_then(|name| name.to_str()) else {
        return candidates;
    };
    let lower_name = name.to_ascii_lowercase();
    for extension in extensions {
        let extension = extension.trim();
        if extension.is_empty() {
            continue;
        }
        let extension = if extension.starts_with('.') {
            extension.to_owned()
        } else {
            format!(".{extension}")
        };
        if lower_name.ends_with(&extension.to_ascii_lowercase()) {
            continue;
        }
        let mut candidate = base.to_path_buf();
        candidate.set_file_name(format!("{name}{extension}"));
        candidates.push(candidate);
    }
    candidates
}

/// `PATHEXT` entries on Windows (`[".COM", ".EXE", ".BAT", ".CMD"]` when the
/// variable is absent or empty); always empty elsewhere.
fn executable_extensions() -> Vec<String> {
    #[cfg(windows)]
    {
        const DEFAULT_EXTENSIONS: &[&str] = &[".COM", ".EXE", ".BAT", ".CMD"];
        let parsed: Vec<String> = std::env::var_os("PATHEXT")
            .map(|value| {
                value
                    .to_string_lossy()
                    .split(';')
                    .map(str::trim)
                    .filter(|extension| !extension.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if parsed.is_empty() {
            DEFAULT_EXTENSIONS
                .iter()
                .map(|ext| (*ext).to_owned())
                .collect()
        } else {
            parsed
        }
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// `PATH` directories from the process environment (platform path separator,
/// empty entries skipped).
fn executable_search_directories() -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .filter(|directory| !directory.as_os_str().is_empty())
        .collect()
}

#[cfg(windows)]
fn has_path_separator(program: &str) -> bool {
    program.contains('/') || program.contains('\\')
}

#[cfg(not(windows))]
fn has_path_separator(program: &str) -> bool {
    program.contains('/')
}

/// Whether `path` is a file the OS would try to execute.
#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// On Windows, file existence is the check: executable types come from
/// `PATHEXT` and the OS resolves them at spawn time.
#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests;
