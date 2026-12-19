use super::*;
use serde_json::json;

/// Create a file that passes the platform's executable-file check.
fn make_executable(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, b"probe").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn candidates(language_id: &str) -> Vec<(&'static str, Vec<&'static str>)> {
    builtin_servers(language_id)
        .iter()
        .map(|(program, args)| (*program, args.to_vec()))
        .collect()
}

/// Compare resolved executable paths by file identity: on Windows a lookup may
/// return the candidate spelling (`snow-tool.EXE`) while the test created
/// `snow-tool.exe`; both name the same file on the case-insensitive filesystem.
fn assert_found(actual: Option<PathBuf>, expected: &Path) {
    let actual = actual.unwrap_or_else(|| panic!("expected to find {}", expected.display()));
    let actual_canonical = fs::canonicalize(&actual).unwrap_or_else(|_| actual.clone());
    let expected_canonical = fs::canonicalize(expected).unwrap_or_else(|_| expected.to_path_buf());
    assert_eq!(
        actual_canonical,
        expected_canonical,
        "found {} for expected {}",
        actual.display(),
        expected.display()
    );
}

fn override_settings(language_id: &str, command: &str, args: &[&str]) -> LspSettings {
    LspSettings {
        enabled: true,
        format_on_save: false,
        servers: BTreeMap::from([(
            language_id.to_owned(),
            LspServerConfig {
                command: command.to_owned(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            },
        )]),
    }
}

// ---------------------------------------------------------------------------
// Language detection
// ---------------------------------------------------------------------------

#[test]
fn language_ids_cover_the_contracted_extension_table() {
    let cases: &[(&str, &str)] = &[
        // rust
        ("main.rs", "rust"),
        // javascript / jsx
        ("app.js", "javascript"),
        ("app.mjs", "javascript"),
        ("app.cjs", "javascript"),
        ("app.jsx", "javascriptreact"),
        // typescript / tsx
        ("app.ts", "typescript"),
        ("app.mts", "typescript"),
        ("app.cts", "typescript"),
        ("app.tsx", "typescriptreact"),
        // python
        ("app.py", "python"),
        ("app.pyi", "python"),
        ("app.pyw", "python"),
        // go
        ("main.go", "go"),
        // c / c++
        ("main.c", "c"),
        ("main.h", "c"),
        ("main.cc", "cpp"),
        ("main.cpp", "cpp"),
        ("main.cxx", "cpp"),
        ("main.c++", "cpp"),
        ("main.hh", "cpp"),
        ("main.hpp", "cpp"),
        ("main.hxx", "cpp"),
        ("main.h++", "cpp"),
        ("main.inl", "cpp"),
        // jvm / other
        ("Main.java", "java"),
        ("Program.cs", "csharp"),
        ("Main.kt", "kotlin"),
        ("build.kts", "kotlin"),
        ("App.swift", "swift"),
        ("main.zig", "zig"),
        ("init.lua", "lua"),
        // shell
        ("run.sh", "shellscript"),
        ("run.bash", "shellscript"),
        ("run.zsh", "shellscript"),
        ("run.fish", "shellscript"),
        ("run.ksh", "shellscript"),
        ("run.dash", "shellscript"),
        ("run.ash", "shellscript"),
        // json
        ("a.json", "json"),
        ("a.jsonc", "json"),
        ("a.json5", "json"),
        ("a.geojson", "json"),
        ("a.webmanifest", "json"),
        // web
        ("a.html", "html"),
        ("a.htm", "html"),
        ("a.xhtml", "html"),
        ("a.css", "css"),
        ("a.scss", "css"),
        ("a.sass", "css"),
        ("a.less", "css"),
        // config / docs
        ("a.yaml", "yaml"),
        ("a.yml", "yaml"),
        ("a.toml", "toml"),
        ("a.md", "markdown"),
        ("a.markdown", "markdown"),
        ("a.mdx", "markdown"),
        ("a.mkd", "markdown"),
    ];
    for (file, expected) in cases {
        assert_eq!(
            language_id_for_path(Path::new(file)),
            Some(*expected),
            "file {file}"
        );
    }
}

#[test]
fn language_detection_is_extension_based_and_case_insensitive() {
    assert_eq!(language_id_for_path(Path::new("MAIN.RS")), Some("rust"));
    assert_eq!(
        language_id_for_path(Path::new("App.TSX")),
        Some("typescriptreact")
    );
    assert_eq!(
        language_id_for_path(Path::new("script.SH")),
        Some("shellscript")
    );
    assert_eq!(
        language_id_for_path(Path::new(r"C:\proj\src\lib.rs")),
        Some("rust")
    );
    assert_eq!(
        language_id_for_path(Path::new("/home/u/app.py")),
        Some("python")
    );
    // Unknown or missing extensions produce no language.
    for file in [
        "notes.txt",
        "data.csv",
        "archive.rs.bak",
        "Makefile",
        "Dockerfile",
        ".gitignore",
        "no-extension",
        "trailing.",
    ] {
        assert_eq!(language_id_for_path(Path::new(file)), None, "file {file}");
    }
}

#[test]
fn every_builtin_extension_maps_back_to_its_language_uniquely() {
    let mut seen: BTreeMap<&'static str, &'static str> = BTreeMap::new();
    for language in LANGUAGES {
        assert!(!language.label.is_empty());
        assert!(!language.extensions.is_empty(), "{}", language.id);
        for extension in language.extensions {
            let probe = format!("file.{extension}");
            assert_eq!(
                language_id_for_path(Path::new(&probe)),
                Some(language.id),
                "extension {extension}"
            );
            if let Some(previous) = seen.insert(extension, language.id) {
                panic!(
                    "extension {extension} is claimed by both {previous} and {}",
                    language.id
                );
            }
        }
    }
}

#[test]
fn labels_are_human_readable_and_unknown_ids_are_marked() {
    assert_eq!(language_label("rust"), "Rust");
    assert_eq!(language_label("cpp"), "C++");
    assert_eq!(language_label("csharp"), "C#");
    assert_eq!(language_label("javascriptreact"), "JavaScript (JSX)");
    assert_eq!(language_label("typescriptreact"), "TypeScript (TSX)");
    assert_eq!(language_label("shellscript"), "Shell Script");
    assert_eq!(language_label("markdown"), "Markdown");
    assert_eq!(language_label("elixir"), "Unknown");
    assert_eq!(builtin_label("go"), Some("Go"));
    assert_eq!(builtin_label("elixir"), None);

    // Built-in labels are unique so status rows can be told apart.
    let mut labels: Vec<&'static str> = LANGUAGES.iter().map(|language| language.label).collect();
    labels.sort_unstable();
    let count = labels.len();
    labels.dedup();
    assert_eq!(labels.len(), count, "built-in labels must be unique");
}

// ---------------------------------------------------------------------------
// Built-in candidates
// ---------------------------------------------------------------------------

#[test]
fn builtin_candidates_match_the_contracted_servers() {
    assert_eq!(candidates("rust"), vec![("rust-analyzer", vec![])]);
    for language in [
        "javascript",
        "javascriptreact",
        "typescript",
        "typescriptreact",
    ] {
        assert_eq!(
            candidates(language),
            vec![("typescript-language-server", vec!["--stdio"])],
            "{language}"
        );
    }
    assert_eq!(
        candidates("python"),
        vec![("pyright-langserver", vec!["--stdio"]), ("pylsp", vec![])]
    );
    assert_eq!(candidates("go"), vec![("gopls", vec![])]);
    assert_eq!(candidates("c"), vec![("clangd", vec![])]);
    assert_eq!(candidates("cpp"), vec![("clangd", vec![])]);
    assert_eq!(candidates("lua"), vec![("lua-language-server", vec![])]);
    assert_eq!(
        candidates("shellscript"),
        vec![("bash-language-server", vec!["start"])]
    );
    assert_eq!(
        candidates("json"),
        vec![("vscode-json-language-server", vec!["--stdio"])]
    );
    assert_eq!(
        candidates("css"),
        vec![("vscode-css-language-server", vec!["--stdio"])]
    );
    assert_eq!(
        candidates("html"),
        vec![("vscode-html-language-server", vec!["--stdio"])]
    );
    assert_eq!(
        candidates("yaml"),
        vec![("yaml-language-server", vec!["--stdio"])]
    );
    assert_eq!(candidates("toml"), vec![("taplo", vec!["lsp", "stdio"])]);
    assert_eq!(candidates("markdown"), vec![("marksman", vec!["server"])]);
    // Override-only languages have no built-in candidates.
    for language in ["java", "csharp", "kotlin", "swift", "zig"] {
        assert!(candidates(language).is_empty(), "{language}");
        assert!(
            builtin_label(language).is_some(),
            "{language} is a known language"
        );
        assert!(!language_label(language).is_empty());
    }
    assert!(candidates("unknown-language").is_empty());
    assert_eq!(
        builtin_servers("unknown-language"),
        &[] as &[(&str, &[&str])]
    );
}

// ---------------------------------------------------------------------------
// Executable resolution (pure helper)
// ---------------------------------------------------------------------------

#[cfg(windows)]
const TOOL_FILE: &str = "snow-tool.exe";
#[cfg(not(windows))]
const TOOL_FILE: &str = "snow-tool";

fn platform_extensions() -> Vec<String> {
    if cfg!(windows) {
        vec![
            ".COM".to_owned(),
            ".EXE".to_owned(),
            ".BAT".to_owned(),
            ".CMD".to_owned(),
        ]
    } else {
        Vec::new()
    }
}

#[test]
fn find_executable_in_searches_directories_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let tool = second.join(TOOL_FILE);
    make_executable(&tool);

    let extensions = platform_extensions();
    // First directory has nothing; the second holds the tool.
    assert_found(
        find_executable_in("snow-tool", &[first.clone(), second.clone()], &extensions),
        &tool,
    );

    // A tool in the first directory shadows the second.
    let shadow = first.join(TOOL_FILE);
    make_executable(&shadow);
    assert_found(
        find_executable_in("snow-tool", &[first.clone(), second.clone()], &extensions),
        &shadow,
    );

    // Missing tools, empty programs and empty directories are not matches.
    assert_eq!(
        find_executable_in(
            "snow-missing-tool",
            &[first.clone(), second.clone()],
            &extensions
        ),
        None
    );
    assert_eq!(
        find_executable_in("  ", std::slice::from_ref(&first), &extensions),
        None
    );
    assert_found(
        find_executable_in("snow-tool", &[PathBuf::new(), second.clone()], &extensions),
        &tool,
    );
    assert_eq!(find_executable_in("snow-tool", &[], &extensions), None);
}

#[test]
fn find_executable_in_ignores_directories_with_the_tools_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(TOOL_FILE)).unwrap();
    let extensions = platform_extensions();
    assert_eq!(
        find_executable_in("snow-tool", &[dir.path().to_path_buf()], &extensions),
        None
    );
}

#[cfg(unix)]
#[test]
fn unix_lookup_requires_an_execute_bit() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("snow-plain");
    fs::write(&plain, b"#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
    // A non-executable file on PATH is not a usable server.
    assert_eq!(
        find_executable_in("snow-plain", &[dir.path().to_path_buf()], &[]),
        None
    );
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o755)).unwrap();
    assert_found(
        find_executable_in("snow-plain", &[dir.path().to_path_buf()], &[]),
        &plain,
    );
}

#[cfg(windows)]
#[test]
fn windows_lookup_applies_pathext_extensions_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    make_executable(&dir.path().join("snow-ext.CMD"));
    make_executable(&dir.path().join("snow-ext.EXE"));

    // The bare name alone does not match: PATHEXT supplies the extension.
    assert_eq!(
        find_executable_in("snow-ext", std::slice::from_ref(&root), &[]),
        None
    );

    let prefer_exe = vec![".COM".to_owned(), ".EXE".to_owned(), ".CMD".to_owned()];
    let found = find_executable_in("snow-ext", std::slice::from_ref(&root), &prefer_exe).unwrap();
    assert_eq!(
        found
            .extension()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase(),
        "exe"
    );

    // Reordering PATHEXT changes which executable wins.
    let prefer_cmd = vec![".CMD".to_owned(), ".EXE".to_owned()];
    let found = find_executable_in("snow-ext", std::slice::from_ref(&root), &prefer_cmd).unwrap();
    assert_eq!(
        found
            .extension()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase(),
        "cmd"
    );

    // An explicit extension is used as given (no double extension).
    make_executable(&dir.path().join("explicit.exe"));
    let found =
        find_executable_in("explicit.exe", std::slice::from_ref(&root), &prefer_exe).unwrap();
    assert_eq!(
        found
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase(),
        "explicit.exe"
    );

    // Case-insensitive extension match: the command already carries PATHEXT.
    let found = find_executable_in("explicit.EXE", &[root], &prefer_exe).unwrap();
    assert_eq!(
        found
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase(),
        "explicit.exe"
    );
}

#[test]
fn resolve_executable_checks_paths_containing_separators_directly() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join(TOOL_FILE);
    make_executable(&tool);
    let command = tool.to_string_lossy().into_owned();
    assert_eq!(resolve_executable(&command), Some(tool.clone()));
    // Leading/trailing whitespace around a configured command is ignored.
    assert_eq!(
        resolve_executable(&format!("  {command}  ")),
        Some(tool.clone())
    );

    // A path that does not exist is not resolved, and neither is a directory.
    let missing = dir.path().join("snow-missing-tool.exe");
    assert_eq!(resolve_executable(&missing.to_string_lossy()), None);
    assert_eq!(resolve_executable(&dir.path().to_string_lossy()), None);
    assert_eq!(resolve_executable(""), None);
    assert_eq!(resolve_executable("   "), None);
}

#[cfg(unix)]
#[test]
fn resolve_executable_rejects_non_executable_direct_paths() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain-script");
    fs::write(&plain, b"#!/bin/sh\n").unwrap();
    // No execute bit: the path exists but cannot be run.
    assert_eq!(resolve_executable(&plain.to_string_lossy()), None);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(resolve_executable(&plain.to_string_lossy()), Some(plain));
}

// ---------------------------------------------------------------------------
// Overrides and the availability catalog
// ---------------------------------------------------------------------------

#[test]
fn override_wins_over_builtin_and_preserves_args() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("custom-rust-server");
    make_executable(&tool);
    let settings = override_settings("rust", &tool.to_string_lossy(), &["--stdio", "--flag"]);

    let config = available_server("rust", &settings).expect("override resolves");
    assert_eq!(config.command, tool.to_string_lossy());
    assert_eq!(config.args, vec!["--stdio", "--flag"]);
    assert_eq!(
        command_line(&config),
        format!("{} --stdio --flag", tool.to_string_lossy())
    );

    let catalog = build_catalog(&settings);
    match catalog.get("rust") {
        Some(Availability::Available(server)) => {
            assert_eq!(server.program, tool);
            assert_eq!(server.config.args, vec!["--stdio", "--flag"]);
        }
        other => panic!("expected resolved override, got {other:?}"),
    }
}

#[test]
fn empty_override_command_disables_the_language() {
    let settings = override_settings("rust", "   ", &["--stdio"]);
    assert_eq!(available_server("rust", &settings), None);
    let catalog = build_catalog(&settings);
    match catalog.get("rust") {
        Some(Availability::OverrideDisabled { config }) => {
            assert_eq!(config.command, "");
            assert_eq!(config.args, vec!["--stdio"]);
        }
        other => panic!("expected disabled override, got {other:?}"),
    }
}

#[test]
fn missing_override_reports_override_missing_rather_than_missing_builtin() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("snow-missing-override-server");
    // Use a language that *has* a built-in candidate to prove the override is
    // not silently skipped in favour of it.
    let settings = override_settings("rust", &missing.to_string_lossy(), &[]);
    assert_eq!(available_server("rust", &settings), None);
    let catalog = build_catalog(&settings);
    match catalog.get("rust") {
        Some(Availability::OverrideMissing { config }) => {
            assert_eq!(config.command, missing.to_string_lossy());
        }
        other => panic!("expected missing override, got {other:?}"),
    }
}

#[test]
fn disabled_settings_have_no_available_server_or_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("custom-server");
    make_executable(&tool);
    let mut settings = override_settings("rust", &tool.to_string_lossy(), &[]);
    settings.enabled = false;
    assert_eq!(available_server("rust", &settings), None);
    assert!(build_catalog(&settings).is_empty());
    // The derived default is disabled.
    assert_eq!(available_server("rust", &LspSettings::default()), None);
    assert!(build_catalog(&LspSettings::default()).is_empty());
}

#[test]
fn unknown_override_language_ids_are_reported_and_never_selected() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("elixir-server");
    make_executable(&tool);
    let mut settings = override_settings("rust", &tool.to_string_lossy(), &[]);
    settings.servers.insert(
        "elixir".to_owned(),
        LspServerConfig {
            command: tool.to_string_lossy().into_owned(),
            args: vec![],
        },
    );
    assert_eq!(available_server("elixir", &settings), None);
    let catalog = build_catalog(&settings);
    match catalog.get("elixir") {
        Some(Availability::UnknownLanguage { config }) => {
            assert_eq!(config.command, tool.to_string_lossy());
        }
        other => panic!("expected unknown-language override, got {other:?}"),
    }
    // The known override still resolves alongside it.
    assert!(matches!(
        catalog.get("rust"),
        Some(Availability::Available(_))
    ));
}

#[test]
fn catalog_covers_every_builtin_language_and_override_key() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("custom-go-server");
    make_executable(&tool);
    let settings = override_settings("go", &tool.to_string_lossy(), &[]);
    let catalog = build_catalog(&settings);
    for language in LANGUAGES {
        assert!(
            catalog.contains_key(language.id),
            "catalog is missing {}",
            language.id
        );
    }
    assert!(catalog.contains_key("go"));
    // Languages without any built-in candidate are deterministically NoBuiltin.
    for language in ["java", "csharp", "kotlin", "swift", "zig"] {
        assert_eq!(
            catalog.get(language),
            Some(&Availability::NoBuiltin),
            "{language}"
        );
        assert_eq!(available_server(language, &settings), None, "{language}");
    }
    // Built-in candidates without an override are either found on PATH or
    // reported missing; tests never assume an installed server either way.
    for language in ["rust", "python", "markdown"] {
        match catalog.get(language) {
            Some(Availability::Available(server)) => {
                assert!(
                    server.program.is_absolute(),
                    "{language}: {:?}",
                    server.program
                );
                assert!(!server.config.command.is_empty());
            }
            Some(Availability::MissingBuiltin { tried }) => {
                assert_eq!(
                    tried,
                    &builtin_servers(language)
                        .iter()
                        .map(|(program, _)| (*program).to_owned())
                        .collect::<Vec<_>>(),
                    "{language}"
                );
            }
            other => panic!("unexpected availability for {language}: {other:?}"),
        }
    }
}

#[test]
fn builtin_missing_availability_lists_every_tried_candidate() {
    // Python has two built-in candidates; a missing-builtin entry names both.
    let availability = resolve_builtin("python");
    match availability {
        Availability::Available(server) => {
            assert!(
                ["pyright-langserver", "pylsp"].contains(&server.config.command.as_str()),
                "unexpected python server: {}",
                server.config.command
            );
        }
        Availability::MissingBuiltin { tried } => {
            assert_eq!(
                tried,
                vec!["pyright-langserver".to_owned(), "pylsp".to_owned()]
            );
        }
        other => panic!("unexpected python availability: {other:?}"),
    }
}

#[test]
fn command_line_joins_program_and_args() {
    let bare = LspServerConfig {
        command: "gopls".to_owned(),
        args: Vec::new(),
    };
    assert_eq!(command_line(&bare), "gopls");
    let with_args = LspServerConfig {
        command: "taplo".to_owned(),
        args: vec!["lsp".to_owned(), "stdio".to_owned()],
    };
    assert_eq!(command_line(&with_args), "taplo lsp stdio");
}

// ---------------------------------------------------------------------------
// Config serde
// ---------------------------------------------------------------------------

#[test]
fn server_config_serde_defaults_missing_fields_and_ignores_extras() {
    let minimal: LspServerConfig =
        serde_json::from_value(json!({"command": "rust-analyzer"})).unwrap();
    assert_eq!(
        minimal,
        LspServerConfig {
            command: "rust-analyzer".to_owned(),
            args: Vec::new(),
        }
    );
    let empty: LspServerConfig = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty, LspServerConfig::default());
    let with_extras: LspServerConfig = serde_json::from_value(json!({
        "command": "clangd",
        "args": ["--background-index"],
        "futureField": {"ignored": true}
    }))
    .unwrap();
    assert_eq!(with_extras.args, vec!["--background-index"]);
    assert_eq!(
        serde_json::to_value(&with_extras).unwrap(),
        json!({"command": "clangd", "args": ["--background-index"]})
    );
}
