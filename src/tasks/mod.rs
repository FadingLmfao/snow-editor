//! Developer tasks: resolve Cargo / script commands and run them with
//! streamed stdout/stderr for the output drawer.
//!
//! Resolution is pure and unit-tested; spawning is a thin `std::process`
//! wrapper. Processes run without a console window on Windows and are killed
//! when stopped or when their [`RunningTask`] is dropped.

pub mod config;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub enum TaskEvent {
    Line {
        stream: OutputStream,
        text: String,
    },
    Finished {
        exit_code: Option<i32>,
        success: bool,
    },
}

/// A spawned task whose output streams through `events`.
pub struct RunningTask {
    pub spec: TaskSpec,
    child: Arc<Mutex<Child>>,
    pub events: Receiver<TaskEvent>,
}

impl RunningTask {
    /// Ask the process to terminate. The waiter thread reports `Finished` as
    /// soon as the OS reaps it.
    pub fn stop(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl Drop for RunningTask {
    fn drop(&mut self) {
        self.stop();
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

/// Resolve a task to a concrete program, arguments and working directory.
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

/// Spawn a task and stream its output. Returns immediately.
pub fn spawn(spec: &TaskSpec) -> Result<RunningTask, String> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: never flash a console window for a background task.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start `{}`: {error}", spec.program))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (sender, events) = channel::<TaskEvent>();
    if let Some(pipe) = stdout {
        spawn_reader(pipe, OutputStream::Stdout, sender.clone());
    }
    if let Some(pipe) = stderr {
        spawn_reader(pipe, OutputStream::Stderr, sender.clone());
    }
    let child = Arc::new(Mutex::new(child));
    let waiter_child = Arc::clone(&child);
    let waiter_sender = sender;
    thread::spawn(move || {
        loop {
            let status = match waiter_child.lock() {
                Ok(mut child) => child.try_wait(),
                Err(_) => {
                    let _ = waiter_sender.send(TaskEvent::Finished {
                        exit_code: None,
                        success: false,
                    });
                    return;
                }
            };
            match status {
                Ok(Some(status)) => {
                    let _ = waiter_sender.send(TaskEvent::Finished {
                        exit_code: status.code(),
                        success: status.success(),
                    });
                    return;
                }
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(_) => {
                    let _ = waiter_sender.send(TaskEvent::Finished {
                        exit_code: None,
                        success: false,
                    });
                    return;
                }
            }
        }
    });
    Ok(RunningTask {
        spec: spec.clone(),
        child,
        events,
    })
}

fn spawn_reader<R: std::io::Read + Send + 'static>(
    pipe: R,
    stream: OutputStream,
    sender: Sender<TaskEvent>,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) => break,
                Ok(_) => {
                    while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                        buffer.pop();
                    }
                    let mut text = String::from_utf8_lossy(&buffer).into_owned();
                    // Keep one absurdly long line from blowing up the UI; cargo
                    // and compilers emit long lines only rarely.
                    const MAX_LINE_CHARS: usize = 4000;
                    if text.chars().count() > MAX_LINE_CHARS {
                        text = text.chars().take(MAX_LINE_CHARS).collect::<String>() + "…";
                    }
                    if sender.send(TaskEvent::Line { stream, text }).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch_dir(name: &str) -> PathBuf {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!("task-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cargo_tasks_resolve_from_workspace_or_nested_manifest() {
        let root = scratch_dir("root");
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

        let no_manifest = scratch_dir("no-manifest");
        let err = resolve_task(TaskKind::CargoCheck, Some(&no_manifest), None).unwrap_err();
        assert!(err.contains("No Cargo.toml"));
    }

    #[test]
    fn current_file_runs_supported_scripts_from_the_workspace() {
        let root = scratch_dir("scripts");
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
    }

    #[test]
    fn default_task_prefers_cargo_then_falls_back_to_current_file() {
        let root = scratch_dir("default");
        let script = root.join("tool.js");
        fs::write(&script, "").unwrap();
        let fallback = default_task(Some(&root), Some(&script)).unwrap();
        assert_eq!(fallback.kind, TaskKind::CurrentFile);

        fs::write(root.join("Cargo.toml"), "[workspace]\nmembers=[]\n").unwrap();
        let cargo = default_task(Some(&root), Some(&script)).unwrap();
        assert_eq!(cargo.kind, TaskKind::CargoCheck);
        assert_eq!(cargo.program, "cargo");
    }

    #[test]
    fn shell_spec_wraps_commands_and_runs_through_the_shell() {
        let cwd = scratch_dir("shell");
        assert!(shell_spec("   ", cwd.clone()).is_err());
        let spec = shell_spec("echo shell-probe", cwd.clone()).unwrap();
        assert_eq!(spec.kind, TaskKind::Console);
        assert_eq!(spec.label, "echo shell-probe");
        assert_eq!(spec.cwd, cwd);
        assert_eq!(spec.command_line(), "echo shell-probe");
        #[cfg(windows)]
        {
            assert_eq!(spec.program, "cmd");
            assert_eq!(spec.args[0], "/C");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(spec.program, "sh");
            assert_eq!(spec.args[0], "-c");
        }
        #[cfg(not(any(windows, unix)))]
        return;
        #[cfg(any(windows, unix))]
        {
            let running = spawn(&spec).unwrap();
            let mut output = Vec::new();
            let mut finished = None;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            loop {
                let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                else {
                    break;
                };
                match running
                    .events
                    .recv_timeout(remaining.min(Duration::from_millis(250)))
                {
                    Ok(TaskEvent::Line { text, .. }) => output.push(text),
                    Ok(TaskEvent::Finished { exit_code, success }) => {
                        finished = Some((exit_code, success));
                        break;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            assert!(
                output.iter().any(|line| line.contains("shell-probe")),
                "output was {output:?}"
            );
            assert_eq!(finished, Some((Some(0), true)));
        }
    }

    #[test]
    fn spawned_task_streams_stdout_stderr_and_exit_status() {
        #[cfg(not(any(windows, unix)))]
        return;
        #[cfg(windows)]
        let (program, args) = (
            "cmd",
            vec![
                "/C".to_owned(),
                "echo hello-out & echo hello-err 1>&2 & exit 3".to_owned(),
            ],
        );
        #[cfg(not(windows))]
        let (program, args) = (
            "sh",
            vec![
                "-c".to_owned(),
                "echo hello-out; echo hello-err 1>&2; exit 3".to_owned(),
            ],
        );
        let cwd = scratch_dir("spawn");
        let running = spawn(&TaskSpec {
            kind: TaskKind::CargoCheck,
            label: "probe".to_owned(),
            program: program.to_owned(),
            args,
            cwd,
        })
        .unwrap();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut finished = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            match running
                .events
                .recv_timeout((deadline - now).min(Duration::from_millis(250)))
            {
                Ok(TaskEvent::Line { stream, text }) => match stream {
                    OutputStream::Stdout => stdout.push(text),
                    OutputStream::Stderr => stderr.push(text),
                },
                Ok(TaskEvent::Finished { exit_code, success }) => {
                    finished = Some((exit_code, success))
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            stdout.iter().any(|line| line.contains("hello-out")),
            "stdout was {stdout:?}"
        );
        assert!(
            stderr.iter().any(|line| line.contains("hello-err")),
            "stderr was {stderr:?}"
        );
        assert_eq!(finished, Some((Some(3), false)));
    }
}
