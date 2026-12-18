//! Task execution coordination and lifecycle.
//!
//! [`spawn`] creates the process through `super::process`, wires stdout/stderr
//! reader threads from `super::output`, and starts a waiter thread that owns the
//! task lifecycle: it waits for the direct child, tears down any descendants
//! still holding the inherited output pipes, joins the reader threads, and only
//! then emits [`TaskEvent::Finished`]. All output lines are therefore queued
//! before `Finished`, and the event channel disconnects immediately afterwards.
//!
//! A [`RunningTask`] is the caller's handle to the running task. Calling
//! [`RunningTask::stop`] or dropping it terminates the whole process tree; the
//! waiter still reports `Finished` once the direct child has been reaped and the
//! output has been drained.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use super::config::TaskSpec;
use super::output::{OutputReaders, TaskEvent};
use super::process::{ExitStatus, Process};

/// A spawned task whose output streams through `events`.
pub struct RunningTask {
    pub spec: TaskSpec,
    process: Arc<Process>,
    pub events: Receiver<TaskEvent>,
}

impl RunningTask {
    /// Terminate the task's whole process tree — descendants included.
    ///
    /// The waiter thread reports [`TaskEvent::Finished`] once the direct child
    /// has been reaped and the reader threads have drained the output pipes.
    pub fn stop(&self) {
        self.process.stop();
    }
}

impl Drop for RunningTask {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Spawn a task and stream its output. Returns immediately.
pub fn spawn(spec: &TaskSpec) -> Result<RunningTask, String> {
    let spawned = Process::spawn(spec)?;
    let process = Arc::new(spawned.process);
    let (sender, events) = channel::<TaskEvent>();
    let readers = OutputReaders::spawn(spawned.stdout, spawned.stderr, &sender);
    let waiter_process = Arc::clone(&process);
    thread::spawn(move || {
        let status = waiter_process.wait();
        // The direct child is gone, but descendants may still hold the
        // inherited output pipes open. Tear them down before joining the
        // readers so `Finished` is queued only after all output, and the
        // channel can disconnect as soon as `Finished` is delivered.
        waiter_process.terminate_descendants();
        readers.shutdown();
        let _ = sender.send(finished_event(status));
    });
    Ok(RunningTask {
        spec: spec.clone(),
        process,
        events,
    })
}

fn finished_event(status: ExitStatus) -> TaskEvent {
    TaskEvent::Finished {
        exit_code: status.code,
        success: status.success,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{OutputStream, TaskKind, shell_spec};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    fn scratch_dir(name: &str) -> PathBuf {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(format!("task-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Events drained until the channel disconnects or `timeout` elapses.
    struct Collected {
        lines: Vec<(OutputStream, String)>,
        finished: Option<(Option<i32>, bool)>,
        /// True when every sender — the waiter and each reader thread — has
        /// been dropped, proving that no reader thread is still blocked.
        disconnected: bool,
    }

    fn collect_events(running: &RunningTask, timeout: Duration) -> Collected {
        let deadline = Instant::now() + timeout;
        let mut collected = Collected {
            lines: Vec::new(),
            finished: None,
            disconnected: false,
        };
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            match running.events.recv_timeout(remaining) {
                Ok(TaskEvent::Line { stream, text }) => collected.lines.push((stream, text)),
                Ok(TaskEvent::Finished { exit_code, success }) => {
                    collected.finished = Some((exit_code, success));
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    collected.disconnected = true;
                    break;
                }
            }
        }
        collected
    }

    fn wait_until(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if check() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Read output until the probe reports its descendant's PID.
    fn wait_for_child_pid(running: &RunningTask, timeout: Duration) -> u32 {
        let deadline = Instant::now() + timeout;
        let mut seen = Vec::new();
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                panic!("timed out waiting for child pid; output was {seen:?}");
            };
            match running.events.recv_timeout(remaining) {
                Ok(TaskEvent::Line { text, .. }) => {
                    if let Some(pid) = text
                        .trim()
                        .strip_prefix("child-pid=")
                        .and_then(|pid| pid.trim().parse::<u32>().ok())
                    {
                        return pid;
                    }
                    seen.push(text);
                }
                Ok(TaskEvent::Finished { exit_code, success }) => {
                    panic!(
                        "task finished before reporting a child pid ({exit_code:?}, {success}); output was {seen:?}"
                    );
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for child pid; output was {seen:?}");
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("output closed before a child pid was reported; output was {seen:?}");
                }
            }
        }
    }

    /// Ask the OS whether `pid` is still running. Used to verify descendant
    /// cleanup without relying on timing of file writes.
    #[cfg(windows)]
    fn process_is_alive(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: query-only handle; closed before returning.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut exit_code = 0u32;
        // SAFETY: `handle` is a valid process handle and `exit_code` is a valid
        // out-pointer.
        let queried = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        // SAFETY: `handle` was opened above and is not used afterwards.
        unsafe { CloseHandle(handle) };
        queried != 0 && exit_code == STILL_ACTIVE as u32
    }

    #[cfg(unix)]
    unsafe extern "C" {
        #[link_name = "kill"]
        fn probe_kill(pid: i32, sig: i32) -> i32;
    }

    #[cfg(unix)]
    fn process_is_alive(pid: u32) -> bool {
        // SAFETY: signal 0 only checks whether the process exists.
        unsafe { probe_kill(pid as i32, 0) == 0 }
    }

    /// A command whose direct child starts one long-lived descendant, prints
    /// its PID as `child-pid=<pid>`, and either waits for it (`wait_for_child`)
    /// or exits immediately, leaving the descendant behind.
    #[cfg(windows)]
    fn tree_spec(cwd: PathBuf, wait_for_child: bool) -> TaskSpec {
        let wait = if wait_for_child {
            "; Wait-Process -Id $p.Id"
        } else {
            ""
        };
        // The descendant is a hidden `cmd /C ping` sleeping for about a minute;
        // `Start-Process -PassThru` reports its PID before it runs.
        let script = format!(
            "$p = Start-Process -FilePath $env:ComSpec -ArgumentList '/C','ping -n 60 127.0.0.1 >nul' -PassThru -WindowStyle Hidden; [Console]::WriteLine(\"child-pid=$($p.Id)\"){wait}"
        );
        TaskSpec {
            kind: TaskKind::Configured,
            label: "tree probe".to_owned(),
            program: "powershell".to_owned(),
            args: vec![
                "-NoProfile".to_owned(),
                "-NonInteractive".to_owned(),
                "-Command".to_owned(),
                script,
            ],
            cwd,
        }
    }

    #[cfg(unix)]
    fn tree_spec(cwd: PathBuf, wait_for_child: bool) -> TaskSpec {
        let tail = if wait_for_child { "wait" } else { "exit 0" };
        TaskSpec {
            kind: TaskKind::Configured,
            label: "tree probe".to_owned(),
            program: "sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                format!("sleep 60 & echo child-pid=$!; {tail}"),
            ],
            cwd,
        }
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
            // `Finished` is queued after the readers finish, so the receiver
            // must already be disconnected (no reader sender left behind).
            assert!(
                matches!(
                    running.events.recv_timeout(Duration::from_secs(2)),
                    Err(RecvTimeoutError::Disconnected)
                ),
                "reader threads should be shut down once the task finishes"
            );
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
        let mut disconnected = false;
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
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    break;
                }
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
        assert!(
            disconnected,
            "reader threads should finish and the event channel should disconnect after exit"
        );
    }

    #[test]
    fn spawning_a_missing_program_reports_the_program_name() {
        let cwd = scratch_dir("missing");
        let error = spawn(&TaskSpec {
            kind: TaskKind::Configured,
            label: "missing".to_owned(),
            program: "snow-editor-definitely-missing-program".to_owned(),
            args: Vec::new(),
            cwd,
        })
        .err()
        .expect("spawning a missing program should fail");
        assert!(error.contains("Could not start"), "{error}");
        assert!(
            error.contains("snow-editor-definitely-missing-program"),
            "{error}"
        );
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn stopping_task_terminates_descendants_and_reader_threads() {
        let running = spawn(&tree_spec(scratch_dir("stop-tree"), true)).unwrap();
        let child_pid = wait_for_child_pid(&running, Duration::from_secs(30));
        assert!(
            wait_until(Duration::from_secs(10), || process_is_alive(child_pid)),
            "descendant {child_pid} should be running before stop"
        );

        running.stop();

        let collected = collect_events(&running, Duration::from_secs(20));
        assert!(
            matches!(collected.finished, Some((_, false))),
            "a stopped task should report a failed exit status, got {:?}",
            collected.finished
        );
        assert!(
            collected.disconnected,
            "reader threads should finish after stop; output was {:?}",
            collected.lines
        );
        assert!(
            wait_until(Duration::from_secs(10), || !process_is_alive(child_pid)),
            "stopping the task should kill its descendant {child_pid}"
        );
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn dropping_task_terminates_descendants() {
        let running = spawn(&tree_spec(scratch_dir("drop-tree"), true)).unwrap();
        let child_pid = wait_for_child_pid(&running, Duration::from_secs(30));
        assert!(
            wait_until(Duration::from_secs(10), || process_is_alive(child_pid)),
            "descendant {child_pid} should be running before drop"
        );

        drop(running);

        assert!(
            wait_until(Duration::from_secs(10), || !process_is_alive(child_pid)),
            "dropping the task should kill its descendant {child_pid}"
        );
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn natural_completion_terminates_lingering_descendants_and_closes_readers() {
        let running = spawn(&tree_spec(scratch_dir("natural-tree"), false)).unwrap();
        let child_pid = wait_for_child_pid(&running, Duration::from_secs(30));

        let collected = collect_events(&running, Duration::from_secs(20));
        assert_eq!(
            collected.finished,
            Some((Some(0), true)),
            "output was {:?}",
            collected.lines
        );
        assert!(
            collected.disconnected,
            "reader threads should finish when the task completes; output was {:?}",
            collected.lines
        );
        assert!(
            wait_until(Duration::from_secs(10), || !process_is_alive(child_pid)),
            "descendant {child_pid} should be terminated when the task completes"
        );
    }
}
