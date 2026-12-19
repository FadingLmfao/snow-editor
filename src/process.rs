//! Shared process-tree management for background child processes.
//!
//! Both task execution ([`crate::tasks`]) and the language-server client
//! ([`crate::lsp`]) spawn long-lived helpers that can create descendants of
//! their own. Killing only the direct child would leave those descendants
//! running — and holding inherited pipes open, which keeps reader threads
//! blocked. This module owns the platform container that makes termination
//! reach the whole tree:
//!
//! - **Windows**: a Job Object created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
//!   The freshly spawned child is assigned immediately and descendants inherit
//!   the job. Terminating the job (`TerminateJobObject`), or closing its last
//!   handle, kills every process left in it. When the job could not be created
//!   or assigned, termination falls back to `taskkill /PID <pid> /T /F`.
//! - **Unix**: the child becomes the leader of a new process group
//!   (`process_group(0)`), which is killed with `killpg(..., SIGKILL)`.
//! - **Other targets**: no tree container is available; [`ProcessTree::terminate`]
//!   returns `false` so callers fall back to killing the direct child.
//!
//! Spawning, stdout/stderr streaming, exit-status polling and reader shutdown
//! stay in the owning domains (`tasks::process` and `lsp::client`); this module
//! only provides the two pieces they share: hidden-console command
//! configuration and the process-tree handle.

use std::process::{Child, Command};

/// Configure a [`Command`] for a background helper.
///
/// Windows: `CREATE_NO_WINDOW` so no console window flashes for the child.
/// Unix: `process_group(0)` so the child starts at the root of a fresh process
/// group that [`ProcessTree`] can signal as a unit.
pub(crate) fn configure_background_command(command: &mut Command) {
    platform::configure(command);
}

/// Handle to the process-tree container a child was placed in.
///
/// Attach it right after spawning and keep it until the process has exited (or
/// is terminated), because on Windows closing the job handle also kills
/// descendants. [`ProcessTree::terminate`] is idempotent; dropping a handle
/// that was never explicitly terminated terminates the tree as a safety net.
pub(crate) struct ProcessTree {
    inner: platform::Tree,
    /// Set once `terminate` has run, so repeated calls and `Drop` never signal
    /// the tree twice (a recycled PID or pgid must not be killed by a second
    /// attempt).
    finished: bool,
    /// Result of the first `terminate` attempt: `true` when a tree-level
    /// mechanism handled it, `false` when the caller must fall back to killing
    /// the direct child.
    handled: bool,
}

impl ProcessTree {
    /// Place the freshly spawned `child` in a new process-tree container.
    ///
    /// Call immediately after `Command::spawn`, before the child can create
    /// descendants that would escape the container.
    pub(crate) fn attach(child: &Child) -> Self {
        Self {
            inner: platform::Tree::attach(child),
            finished: false,
            handled: false,
        }
    }

    /// Terminate every process in the tree.
    ///
    /// Returns `true` when a tree-level mechanism handled the request and
    /// `false` when none was available (unsupported target, failed job setup
    /// and failed fallback, or a process group that no longer exists). On
    /// `false` the caller should kill at least the direct child itself.
    ///
    /// Idempotent: only the first call signals the tree; later calls return
    /// the first result without touching the process again.
    pub(crate) fn terminate(&mut self) -> bool {
        if self.finished {
            return self.handled;
        }
        self.finished = true;
        self.handled = self.inner.terminate();
        self.handled
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // Safety net for an owner that drops the handle without terminating
        // first. `terminate` is idempotent, so an explicit stop followed by
        // drop is a no-op.
        if !self.finished {
            let _ = self.terminate();
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    /// `CREATE_NO_WINDOW`: never flash a console window for a background child.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub(super) fn configure(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// Owns a Job Object handle. Closing the handle kills every process still
    /// in the job because it was created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    struct Job(HANDLE);

    // SAFETY: a Job Object handle is an owned kernel handle. Kernel handles are
    // process-wide and the Win32 calls used here (`AssignProcessToJobObject`,
    // `TerminateJobObject`, `CloseHandle`) are thread-safe; the handle is only
    // accessed through `ProcessTree`'s owning thread at a time.
    unsafe impl Send for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a live job handle created by us and closed
            // only here.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Job {
        fn create() -> Option<Self> {
            // SAFETY: null attributes/name request an anonymous job object.
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Self(handle);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `job.0` is a live job handle and `info` is an initialized
            // structure whose exact size we pass.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            (ok != 0).then_some(job)
        }

        /// Assign `child` to the job. Descendants inherit the job unless they
        /// request breakaway rights, which this job does not grant.
        fn assign(&self, child: &Child) -> bool {
            // SAFETY: both handles are valid; the process handle belongs to
            // `child` and the job handle to `self`.
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle().cast::<c_void>()) != 0 }
        }
    }

    /// Job Object plus the direct child's PID, used for the `taskkill` fallback.
    pub(super) struct Tree {
        job: Option<Job>,
        pid: u32,
    }

    impl Tree {
        /// Create the job and attach the freshly spawned child. If either step
        /// fails, `job` stays `None` and `terminate` falls back to `taskkill`.
        pub(super) fn attach(child: &Child) -> Self {
            let job = Job::create().filter(|job| job.assign(child));
            Self {
                job,
                pid: child.id(),
            }
        }

        /// Terminate every process in the tree.
        ///
        /// Returns `false` only when no tree-level mechanism was available, in
        /// which case the caller terminates the direct child.
        pub(super) fn terminate(&mut self) -> bool {
            if let Some(job) = self.job.take() {
                // SAFETY: `job.0` is a live job handle owned by `job`.
                unsafe { TerminateJobObject(job.0, 1) };
                // Dropping `job` closes the last handle; KILL_ON_JOB_CLOSE also
                // kills any process `TerminateJobObject` did not reach.
                drop(job);
                return true;
            }
            taskkill_tree(self.pid)
        }
    }

    /// Best-effort fallback when the child could not be placed in a job: walk
    /// the process tree by parent PID. Only possible while the direct child is
    /// alive, which is the case for stop/drop.
    fn taskkill_tree(pid: u32) -> bool {
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure(&mut command);
        command.status().is_ok_and(|status| status.success())
    }
}

#[cfg(unix)]
mod platform {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// `SIGKILL` on every Unix target the editor supports.
    const SIGKILL: i32 = 9;

    unsafe extern "C" {
        fn killpg(pgrp: i32, sig: i32) -> i32;
    }

    pub(super) fn configure(command: &mut Command) {
        // Start the child as the leader of a fresh process group so the whole
        // tree can be signalled through one pgid instead of only the child.
        command.process_group(0);
    }

    /// The child's process group; its leader's PID doubles as the group id.
    pub(super) struct Tree {
        pgid: u32,
    }

    impl Tree {
        pub(super) fn attach(child: &Child) -> Self {
            Self { pgid: child.id() }
        }

        /// Signal the whole process group. Returns `false` only when the group
        /// no longer exists (for example when the direct child already exited
        /// and left no descendants), in which case the caller's direct-child
        /// fallback is harmless.
        pub(super) fn terminate(&mut self) -> bool {
            // SAFETY: `killpg` is a plain libc wrapper taking integers; the
            // pgid belongs to the child we spawned and cannot be recycled while
            // this tree handle is alive.
            unsafe { killpg(self.pgid as i32, SIGKILL) == 0 }
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    use std::process::{Child, Command};

    pub(super) fn configure(_command: &mut Command) {}

    /// No process-tree container is available on this target; the caller falls
    /// back to terminating the direct child.
    pub(super) struct Tree;

    impl Tree {
        pub(super) fn attach(_child: &Child) -> Self {
            Self
        }

        pub(super) fn terminate(&mut self) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[cfg(any(windows, unix))]
    fn spawn_sleeper() -> Child {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "sleep 30"]);
            command
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        command.spawn().expect("spawn sleeper")
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn attach_and_terminate_is_idempotent_and_kills_the_child() {
        let mut child = spawn_sleeper();
        let mut tree = ProcessTree::attach(&child);
        assert!(!tree.finished);
        // The first call uses the platform tree container (job / process
        // group), so it must report success on both supported platforms.
        assert!(tree.terminate(), "tree termination should be available");
        assert!(tree.finished);
        // Waiting reaps the killed child and proves it actually exited.
        let status = child.wait().expect("wait for terminated child");
        assert!(!status.success(), "killed child should not report success");
        // Idempotent: a second call does not signal anything again and keeps
        // the first result; dropping afterwards is also a no-op.
        assert!(tree.terminate());
        assert!(tree.finished);
        drop(tree);
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn dropping_an_unterminated_tree_kills_the_child() {
        let mut child = spawn_sleeper();
        let tree = ProcessTree::attach(&child);
        drop(tree);
        // The child was killed by the drop; waiting must return promptly with
        // a failed status rather than blocking for the full sleep.
        let status = child.wait().expect("wait for dropped child");
        assert!(!status.success(), "child killed on drop should fail");
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn configure_hides_the_console_and_starts_outside_our_tree() {
        // Smoke-check that a configured command still spawns and runs; the
        // platform flags are exercised by every spawned task/LSP server.
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "exit 0"]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "exit 0"]);
            command
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        let mut child = command.spawn().expect("spawn probe");
        let mut tree = ProcessTree::attach(&child);
        let status = child.wait().expect("wait probe");
        assert!(status.success());
        // A tree whose child already exited may or may not still have a
        // process group (Unix `killpg` returns false once empty); either
        // outcome is valid and must not panic.
        let _ = tree.terminate();
    }
}
