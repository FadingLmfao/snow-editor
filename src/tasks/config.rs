//! Task specifications and workspace task configuration.
//!
//! This module owns the [`TaskKind`] / [`TaskSpec`] types and the pure
//! resolution of built-in tasks (Cargo, current file, shell commands) and
//! configured tasks (`tasks.json`) into a concrete program, arguments and
//! working directory. Spawning and process-tree cleanup live in
//! `super::runner` / `super::process`; this module only reads files and builds
//! specifications.
//!
//! SnowEditor looks for `tasks.json` (or `.snow/tasks.json`) at the workspace
//! root. The format is a small superset of the common VS Code task shape:
//!
//! ```json
//! {
//!   "tasks": [
//!     { "label": "Build", "command": "cargo", "args": ["build"] },
//!     { "label": "Test", "command": "cargo test", "cwd": "." }
//!   ]
//! }
//! ```
//!
//! A task with `args` runs the program directly; without `args` the command is
//! run through the platform shell (`cmd /C` on Windows, `sh -c` elsewhere).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::workspace;

/// The kinds of task SnowEditor can resolve and run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    CargoCheck,
    CargoTest,
    CargoRun,
    CurrentFile,
    Console,
    Configured,
}

impl TaskKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::CargoCheck => "Cargo Check",
            Self::CargoTest => "Cargo Test",
            Self::CargoRun => "Cargo Run",
            Self::CurrentFile => "Run Current File",
            Self::Console => "Console",
            Self::Configured => "Configured Task",
        }
    }
}

/// A resolved task: the concrete program, arguments and working directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSpec {
    pub kind: TaskKind,
    /// Short human label, e.g. `cargo check` or `Run src/main.py`.
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

impl TaskSpec {
    /// Human-readable command shown above the output (`$ cargo check`).
    pub fn command_line(&self) -> String {
        if self.kind == TaskKind::Console {
            return self
                .args
                .last()
                .cloned()
                .unwrap_or_else(|| self.program.clone());
        }
        let mut command = self.program.clone();
        for argument in &self.args {
            command.push(' ');
            if argument.contains(' ') {
                command.push('"');
                command.push_str(argument);
                command.push('"');
            } else {
                command.push_str(argument);
            }
        }
        command
    }
}

/// Find the nearest directory containing a `Cargo.toml`, starting from the
/// active file's directory and walking up to the workspace root, then falling
/// back to the workspace root itself.
pub fn find_cargo_dir(
    workspace_root: Option<&Path>,
    active_file: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(file) = active_file {
        let mut current = file.parent();
        while let Some(directory) = current {
            if directory.join("Cargo.toml").is_file() {
                return Some(directory.to_path_buf());
            }
            if workspace_root.is_some_and(|root| directory == root) {
                break;
            }
            current = directory.parent();
        }
    }
    workspace_root
        .filter(|root| root.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Resolve a built-in task to a concrete program, arguments and working
/// directory. Configured tasks come from [`resolve`] instead.
pub fn resolve_task(
    kind: TaskKind,
    workspace_root: Option<&Path>,
    active_file: Option<&Path>,
) -> Result<TaskSpec, String> {
    match kind {
        TaskKind::CargoCheck | TaskKind::CargoTest | TaskKind::CargoRun => {
            let cargo_dir = find_cargo_dir(workspace_root, active_file).ok_or_else(|| {
                "No Cargo.toml found in the workspace or above the active file.".to_owned()
            })?;
            let (arg, label) = match kind {
                TaskKind::CargoCheck => ("check", "cargo check"),
                TaskKind::CargoTest => ("test", "cargo test"),
                TaskKind::CargoRun => ("run", "cargo run"),
                TaskKind::CurrentFile | TaskKind::Console | TaskKind::Configured => unreachable!(),
            };
            Ok(TaskSpec {
                kind,
                label: label.to_owned(),
                program: "cargo".to_owned(),
                args: vec![arg.to_owned()],
                cwd: cargo_dir,
            })
        }
        TaskKind::CurrentFile => {
            let file = active_file.ok_or_else(|| "Open a file to run it.".to_owned())?;
            if !file.is_file() {
                return Err(format!(
                    "`{}` is not a file on disk yet. Save it before running.",
                    file.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.display().to_string())
                ));
            }
            let extension = file
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|extension| extension.to_ascii_lowercase())
                .unwrap_or_default();
            let (program, runtime) = match extension.as_str() {
                "py" => ("python", "Python"),
                "js" | "mjs" | "cjs" => ("node", "Node"),
                "sh" | "bash" => ("bash", "Bash"),
                "rb" => ("ruby", "Ruby"),
                _ => {
                    let shown = if extension.is_empty() {
                        "this file".to_owned()
                    } else {
                        format!(".{extension}")
                    };
                    return Err(format!(
                        "No runner is configured for {shown}. Supported: .py, .js, .sh, .rb — or use Cargo Check / Test / Run for Rust projects."
                    ));
                }
            };
            let file_name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.display().to_string());
            let cwd = workspace_root
                .filter(|root| file.starts_with(root))
                .map(Path::to_path_buf)
                .or_else(|| file.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."));
            Ok(TaskSpec {
                kind,
                label: format!("Run {file_name} ({runtime})"),
                program: program.to_owned(),
                args: vec![file.to_string_lossy().into_owned()],
                cwd,
            })
        }
        TaskKind::Console => Err("Console commands are built by shell_spec.".to_owned()),
        TaskKind::Configured => Err("Configured tasks are built from tasks.json.".to_owned()),
    }
}

/// Build a task that runs a free-form shell command in `cwd`.
///
/// On Windows the command goes through `cmd /C`; elsewhere through `sh -c`.
pub fn shell_spec(command: &str, cwd: PathBuf) -> Result<TaskSpec, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("Enter a command to run.".to_owned());
    }
    #[cfg(windows)]
    let (program, args) = ("cmd".to_owned(), vec!["/C".to_owned(), command.to_owned()]);
    #[cfg(not(windows))]
    let (program, args) = ("sh".to_owned(), vec!["-c".to_owned(), command.to_owned()]);
    let label = command
        .lines()
        .next()
        .unwrap_or(command)
        .chars()
        .take(120)
        .collect::<String>();
    Ok(TaskSpec {
        kind: TaskKind::Console,
        label,
        program,
        args,
        cwd,
    })
}

/// The default task for the play button: `cargo check` in a Cargo project,
/// otherwise run the active file.
pub fn default_task(
    workspace_root: Option<&Path>,
    active_file: Option<&Path>,
) -> Result<TaskSpec, String> {
    if find_cargo_dir(workspace_root, active_file).is_some() {
        resolve_task(TaskKind::CargoCheck, workspace_root, active_file)
    } else {
        resolve_task(TaskKind::CurrentFile, workspace_root, active_file)
    }
}

pub const MAX_TASKS: usize = 64;
const MAX_CONFIG_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct TaskOptions {
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TaskDefinition {
    #[serde(default)]
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub options: Option<TaskOptions>,
}

impl TaskDefinition {
    /// Effective working directory relative to the workspace root, if set.
    pub fn working_dir(&self) -> Option<&str> {
        self.cwd
            .as_deref()
            .or_else(|| {
                self.options
                    .as_ref()
                    .and_then(|options| options.cwd.as_deref())
            })
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
    }

    /// Command line shown in the task picker and above output.
    pub fn command_line(&self) -> String {
        if self.args.is_empty() {
            return self.command.clone();
        }
        let mut line = self.command.clone();
        for argument in &self.args {
            line.push(' ');
            if argument.contains(' ') {
                line.push('"');
                line.push_str(argument);
                line.push('"');
            } else {
                line.push_str(argument);
            }
        }
        line
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskConfig {
    /// Path of the loaded config file, when one exists.
    pub source: Option<PathBuf>,
    pub tasks: Vec<TaskDefinition>,
    /// Human-readable parse/validation error, if loading failed.
    pub error: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TaskFile {
    Object {
        #[serde(default)]
        tasks: Vec<TaskDefinition>,
    },
    List(Vec<TaskDefinition>),
}

/// Find the active configuration file for a workspace.
pub fn find_config(workspace_root: &Path) -> Option<PathBuf> {
    for candidate in ["tasks.json", ".snow/tasks.json"] {
        let path = workspace_root.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Load and sanitize workspace tasks. Missing files yield an empty config;
/// corrupt files set [`TaskConfig::error`] so the UI can explain the problem.
pub fn load(workspace_root: &Path) -> TaskConfig {
    let Some(path) = find_config(workspace_root) else {
        return TaskConfig::default();
    };
    let mut config = TaskConfig {
        source: Some(path.clone()),
        tasks: Vec::new(),
        error: None,
    };
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            config.error = Some(format!("Could not read tasks.json: {error}"));
            return config;
        }
    };
    if metadata.len() > MAX_CONFIG_BYTES {
        config.error = Some(format!(
            "tasks.json is larger than {} KiB.",
            MAX_CONFIG_BYTES / 1024
        ));
        return config;
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            config.error = Some(format!("Could not read tasks.json: {error}"));
            return config;
        }
    };
    let parsed: TaskFile = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(error) => {
            config.error = Some(format!("Invalid tasks.json: {error}"));
            return config;
        }
    };
    let definitions = match parsed {
        TaskFile::Object { tasks } => tasks,
        TaskFile::List(tasks) => tasks,
    };
    config.tasks = sanitize(definitions);
    config
}

fn sanitize(definitions: Vec<TaskDefinition>) -> Vec<TaskDefinition> {
    let mut tasks = Vec::new();
    for mut definition in definitions {
        definition.label = definition.label.trim().to_owned();
        definition.command = definition.command.trim().to_owned();
        if definition.command.is_empty() {
            continue;
        }
        if definition.label.is_empty() {
            definition.label = definition
                .command
                .lines()
                .next()
                .unwrap_or(&definition.command)
                .chars()
                .take(80)
                .collect();
        } else {
            definition.label = definition.label.chars().take(80).collect();
        }
        definition.args.truncate(64);
        for argument in &mut definition.args {
            *argument = argument.chars().take(1000).collect();
        }
        tasks.push(definition);
        if tasks.len() >= MAX_TASKS {
            break;
        }
    }
    tasks
}

/// Resolve a configured task to a concrete [`TaskSpec`] within the workspace.
pub fn resolve(definition: &TaskDefinition, workspace_root: &Path) -> Result<TaskSpec, String> {
    let root = fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let cwd = match definition.working_dir() {
        Some(relative) => {
            let joined = workspace::safe_join(&root, Path::new(relative)).map_err(|error| {
                format!("Task `{}` has an invalid cwd: {error}", definition.label)
            })?;
            let canonical = fs::canonicalize(&joined).map_err(|_| {
                format!(
                    "Task `{}` cwd `{relative}` does not exist.",
                    definition.label
                )
            })?;
            if !canonical.starts_with(&root) {
                return Err(format!(
                    "Task `{}` cwd `{relative}` resolves outside the workspace.",
                    definition.label
                ));
            }
            if !canonical.is_dir() {
                return Err(format!(
                    "Task `{}` cwd `{relative}` is not a directory.",
                    definition.label
                ));
            }
            canonical
        }
        None => root,
    };
    if definition.args.is_empty() {
        let mut spec = shell_spec(&definition.command, cwd)?;
        spec.label = definition.label.clone();
        Ok(spec)
    } else {
        Ok(TaskSpec {
            kind: TaskKind::Configured,
            label: definition.label.clone(),
            program: definition.command.clone(),
            args: definition.args.clone(),
            cwd,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!(
            "tasks-config-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_tasks_from_tasks_json_and_handles_labels_args_and_cwd() {
        let dir = scratch_dir();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(
            dir.join("tasks.json"),
            r#"{
                "version": "2.0.0",
                "tasks": [
                    { "label": "Build", "command": "cargo", "args": ["build", "--release"] },
                    { "command": "cargo test" },
                    { "label": "  Run  ", "command": "cargo run", "cwd": "sub" },
                    { "label": "With options", "command": "python", "args": ["a.py"], "options": { "cwd": "sub" } },
                    { "label": "Ignored empty command", "command": "   " }
                ]
            }"#,
        )
        .unwrap();
        let config = load(&dir);
        assert!(config.error.is_none(), "{:?}", config.error);
        assert_eq!(config.tasks.len(), 4);
        assert_eq!(config.tasks[0].label, "Build");
        assert_eq!(config.tasks[0].command_line(), "cargo build --release");
        assert_eq!(config.tasks[1].label, "cargo test");
        assert_eq!(config.tasks[2].label, "Run");
        assert_eq!(config.tasks[2].working_dir(), Some("sub"));
        assert_eq!(config.tasks[3].working_dir(), Some("sub"));

        let root = fs::canonicalize(&dir).unwrap();
        let direct = resolve(&config.tasks[0], &dir).unwrap();
        assert_eq!(direct.kind, TaskKind::Configured);
        assert_eq!(direct.label, "Build");
        assert_eq!(direct.program, "cargo");
        assert_eq!(direct.args, vec!["build", "--release"]);
        assert_eq!(direct.cwd, root);
        assert_eq!(direct.command_line(), "cargo build --release");

        let shell = resolve(&config.tasks[1], &dir).unwrap();
        assert_eq!(shell.kind, TaskKind::Console);
        assert_eq!(shell.label, "cargo test");
        assert_eq!(shell.command_line(), "cargo test");

        let scoped = resolve(&config.tasks[2], &dir).unwrap();
        assert_eq!(scoped.cwd, root.join("sub"));

        // A top-level JSON array is accepted too.
        fs::write(
            dir.join("tasks.json"),
            r#"[{"label":"Echo","command":"echo hi"}]"#,
        )
        .unwrap();
        let list = load(&dir);
        assert_eq!(list.tasks.len(), 1);
        assert_eq!(list.tasks[0].label, "Echo");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_corrupt_and_oversized_configs_are_reported_safely() {
        let dir = scratch_dir();
        let missing = load(&dir);
        assert!(missing.source.is_none());
        assert!(missing.error.is_none());
        assert!(missing.tasks.is_empty());

        fs::write(dir.join("tasks.json"), "{ not json").unwrap();
        let broken = load(&dir);
        assert!(broken.source.is_some());
        assert!(
            broken
                .error
                .as_deref()
                .unwrap_or("")
                .contains("Invalid tasks.json")
        );
        assert!(broken.tasks.is_empty());

        let many: String = (0..70)
            .map(|i| format!(r#"{{"label":"Task {i}","command":"echo"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        fs::write(dir.join("tasks.json"), format!(r#"{{"tasks":[{many}]}}"#)).unwrap();
        let capped = load(&dir);
        assert_eq!(capped.tasks.len(), MAX_TASKS);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_rejects_cwd_outside_workspace_and_missing_directories() {
        let dir = scratch_dir();
        let root = fs::canonicalize(&dir).unwrap();
        let outside = TaskDefinition {
            label: "Escape".to_owned(),
            command: "echo hi".to_owned(),
            args: Vec::new(),
            cwd: Some("../outside".to_owned()),
            options: None,
        };
        let err = resolve(&outside, &dir).unwrap_err();
        assert!(err.contains("invalid cwd"), "{err}");

        let missing = TaskDefinition {
            label: "Missing".to_owned(),
            command: "echo hi".to_owned(),
            args: Vec::new(),
            cwd: Some("nope".to_owned()),
            options: None,
        };
        let err = resolve(&missing, &dir).unwrap_err();
        assert!(err.contains("does not exist"), "{err}");

        let ok = TaskDefinition {
            label: "Here".to_owned(),
            command: "echo hi".to_owned(),
            args: Vec::new(),
            cwd: Some(".".to_owned()),
            options: None,
        };
        assert_eq!(resolve(&ok, &dir).unwrap().cwd, root);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cargo_tasks_resolve_from_workspace_or_nested_manifest() {
        let root = scratch_dir();
        fs::write(root.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
        let nested = root.join("crates/member/src");
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            root.join("crates/member/Cargo.toml"),
            "[package]\nname=\"m\"\n",
        )
        .unwrap();
        let nested_file = nested.join("lib.rs");
        fs::write(&nested_file, "").unwrap();

        let top = resolve_task(TaskKind::CargoCheck, Some(&root), None).unwrap();
        assert_eq!(top.program, "cargo");
        assert_eq!(top.args, vec!["check"]);
        assert_eq!(top.cwd, root);

        let nested_spec =
            resolve_task(TaskKind::CargoTest, Some(&root), Some(&nested_file)).unwrap();
        assert_eq!(nested_spec.args, vec!["test"]);
        assert_eq!(nested_spec.cwd, root.join("crates/member"));

        let run = resolve_task(TaskKind::CargoRun, None, Some(&nested_file)).unwrap();
        assert_eq!(run.args, vec!["run"]);
        assert_eq!(run.cwd, root.join("crates/member"));

        let no_manifest = scratch_dir();
        let err = resolve_task(TaskKind::CargoCheck, Some(&no_manifest), None).unwrap_err();
        assert!(err.contains("No Cargo.toml"));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&no_manifest);
    }

    #[test]
    fn current_file_runs_supported_scripts_from_the_workspace() {
        let root = scratch_dir();
        let src = root.join("scripts");
        fs::create_dir_all(&src).unwrap();
        let script = src.join("hello.py");
        fs::write(&script, "print('hi')\n").unwrap();

        let py = resolve_task(TaskKind::CurrentFile, Some(&root), Some(&script)).unwrap();
        assert_eq!(py.program, "python");
        assert_eq!(py.args, vec![script.to_string_lossy().into_owned()]);
        assert_eq!(py.cwd, root);
        assert_eq!(py.label, "Run hello.py (Python)");

        let js = src.join("app.mjs");
        fs::write(&js, "").unwrap();
        let node = resolve_task(TaskKind::CurrentFile, None, Some(&js)).unwrap();
        assert_eq!(node.program, "node");
        assert_eq!(node.cwd, src);

        let unknown = src.join("notes.md");
        fs::write(&unknown, "").unwrap();
        let err = resolve_task(TaskKind::CurrentFile, Some(&root), Some(&unknown)).unwrap_err();
        assert!(err.contains("No runner is configured for .md"));

        let err = resolve_task(TaskKind::CurrentFile, Some(&root), None).unwrap_err();
        assert!(err.contains("Open a file"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn default_task_prefers_cargo_then_falls_back_to_current_file() {
        let root = scratch_dir();
        let script = root.join("tool.js");
        fs::write(&script, "").unwrap();
        let fallback = default_task(Some(&root), Some(&script)).unwrap();
        assert_eq!(fallback.kind, TaskKind::CurrentFile);

        fs::write(root.join("Cargo.toml"), "[workspace]\nmembers=[]\n").unwrap();
        let cargo = default_task(Some(&root), Some(&script)).unwrap();
        assert_eq!(cargo.kind, TaskKind::CargoCheck);
        assert_eq!(cargo.program, "cargo");
        let _ = fs::remove_dir_all(&root);
    }
}
