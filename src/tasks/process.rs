//! Process spawning, monitoring, cancellation and exit-status reporting.
//!
//! Every task's direct child is placed in a platform process-tree container at
//! spawn time so cancellation reaches descendants rather than only the shell or
//! runner that was launched:
//!
//! - **Windows**: a Job Object created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
//!   The freshly spawned child is assigned to it immediately and its descendants
//!   inherit the job. Terminating the job — explicitly through
//!   `TerminateJobObject`, or implicitly by closing its last handle when the
//!   task stops or completes — kills every process left in it.
//! - **Unix**: the child becomes the leader of a new process group
//!   (`process_group(0)`), which is killed with `SIGKILL`.
//!
//! Both platforms expose the same `platform::Tree` interface. A waiter thread
//! polls the direct child through [`Process::wait`]; once it exits, the tree is
//! terminated so descendants that inherited the stdout/stderr pipes cannot keep
//! reader threads blocked. [`Process::stop`] uses the same tree handle, so an
//! explicit stop and a `Drop` behave identically and cannot race.

use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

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
    tree: Mutex<Option<platform::Tree>>,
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
        platform::configure(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start `{}`: {error}", spec.program))?;
        let tree = platform::Tree::attach(&child);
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
            // The platform tree handle was unavailable (see `platform`), so
            // fall back to terminating at least the direct child.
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

    /// `CREATE_NO_WINDOW`: never flash a console window for a background task.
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
    // accessed through `Process`'s mutex-protected tree slot.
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
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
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
