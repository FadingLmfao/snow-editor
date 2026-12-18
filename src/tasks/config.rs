//! Workspace task configuration loaded from `tasks.json`.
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

use crate::tasks::{self, TaskKind, TaskSpec};
use crate::workspace;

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
        let mut spec = tasks::shell_spec(&definition.command, cwd)?;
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
}
