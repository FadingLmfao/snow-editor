//! Process spawning, monitoring, cancellation and exit-status reporting for
//! tasks.
//!
//! Every task's direct child is placed in the shared process-tree container
//! from [`crate::process`] at spawn time, so cancellation reaches descendants
//! rather than only the shell or runner that was launched. The platform Job
//! Object / process group mechanics live there because the language-server
//! client needs the same cleanup; this module owns task-specific spawning,
//! wait polling and the direct-child fallback.
//!
//! A waiter thread polls the direct child through [`Process::wait`]; once it
//! exits, the tree is terminated so descendants that inherited the
//! stdout/stderr pipes cannot keep reader threads blocked. [`Process::stop`]
//! uses the same tree handle, so an explicit stop and a `Drop` behave
//! identically and cannot race.

use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::process::{ProcessTree, configure_background_command};

use super::config::TaskSpec;

/// How often the waiter checks whether the direct child has exited.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Exit status reported through [`TaskEvent::Finished`](super::TaskEvent::Finished).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExitStatus {
    pub(crate) code: Option<i32>,
    pub(crate) success: bool,
}

impl ExitStatus {
    fn from_std(status: std::process::ExitStatus) -> Self {
        Self {
            code: status.code(),
            success: status.success(),
        }
    }

    /// Used when the OS cannot report a status; the task is reported failed.
    fn unknown() -> Self {
        Self {
            code: None,
            success: false,
        }
    }
}

/// Piped standard output and the process handle returned by [`Process::spawn`].
pub(crate) struct Spawned {
    pub(crate) process: Process,
    pub(crate) stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
}

/// A running task process together with the platform handle that owns its tree.
pub(crate) struct Process {
    child: Mutex<Child>,
    tree: Mutex<Option<ProcessTree>>,
}

impl Process {
    /// Spawn `spec` with piped stdout/stderr and place it in a fresh process
    /// tree container. The caller owns the returned streams and the process.
    pub(crate) fn spawn(spec: &TaskSpec) -> Result<Spawned, String> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_background_command(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start `{}`: {error}", spec.program))?;
        let tree = ProcessTree::attach(&child);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        Ok(Spawned {
            process: Self {
                child: Mutex::new(child),
                tree: Mutex::new(Some(tree)),
            },
            stdout,
            stderr,
        })
    }

    /// Wait for the direct child to exit, polling every [`POLL_INTERVAL`].
    ///
    /// The child mutex is only held for each `try_wait`, so [`Process::stop`]
    /// can terminate the tree from another thread while this is waiting.
    pub(crate) fn wait(&self) -> ExitStatus {
        loop {
            let status = match self.child.lock() {
                Ok(mut child) => child.try_wait(),
                Err(_) => return ExitStatus::unknown(),
            };
            match status {
                Ok(Some(status)) => return ExitStatus::from_std(status),
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(_) => return ExitStatus::unknown(),
            }
        }
    }

    /// Terminate the task's whole process tree.
    ///
    /// Idempotent: only the first caller consumes the tree handle. Later calls
    /// — typically `Drop` after an explicit stop — do nothing, so the tree is
    /// never signalled twice.
    pub(crate) fn stop(&self) {
        let tree = self
            .tree
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        let Some(mut tree) = tree else { return };
        if !tree.terminate() {
            // No tree-level mechanism was available (see `crate::process`),
            // so fall back to terminating at least the direct child.
            self.kill_child();
        }
    }

    /// Terminate processes that outlived the direct child after it exited on
    /// its own. Descendants inherit the output pipes, so this is what lets the
    /// reader threads reach end-of-file.
    pub(crate) fn terminate_descendants(&self) {
        let tree = self
            .tree
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(mut tree) = tree {
            let _ = tree.terminate();
        }
    }

    fn kill_child(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Safety net for any owner that drops the process without stopping it.
        // Normal cancellation goes through `RunningTask::stop`; the tree handle
        // is already consumed by then, making this a no-op.
        self.stop();
    }
}
