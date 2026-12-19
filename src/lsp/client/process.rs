//! Process transport for one language server: real child spawning and the
//! process-control abstraction the client talks to.
//!
//! [`spawn_server`] is the production launcher the service passes to
//! [`super::Client`]: piped stdio, a hidden console on Windows and the shared
//! process-tree container from [`crate::process`] so shutdown/drop reaches
//! descendants. [`Connection`] and [`ProcessControl`] are the seam the tests
//! use to run an in-process fake server instead of a real process.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::lsp::lock;
use crate::lsp::server::ResolvedServer;
use crate::process::{ProcessTree, configure_background_command};

/// How often the monitor thread polls the direct child.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A launched server connection: streams plus process control.
pub(crate) struct Connection {
    /// Client → server stream (the child's stdin).
    pub(crate) outgoing: Box<dyn Write + Send>,
    /// Server → client stream (the child's stdout).
    pub(crate) incoming: Box<dyn Read + Send>,
    /// Optional stderr pipe drained into the failure-detail tail.
    pub(crate) stderr: Option<Box<dyn Read + Send>>,
    pub(crate) process: Arc<dyn ProcessControl>,
}

/// Process lifecycle operations the client needs, abstracted so tests can run
/// an in-process fake server without spawning a real process.
pub(crate) trait ProcessControl: Send + Sync {
    /// Block until the process exits (or [`ProcessControl::terminate`] ends
    /// it), returning its exit code when the OS reports one.
    fn wait(&self) -> Option<i32>;
    /// Terminate the whole process tree. Idempotent, and safe to call from
    /// another thread while [`ProcessControl::wait`] is blocked.
    fn terminate(&self);
}

/// Launch a real language-server process for `server`.
///
/// The child runs without a console window, in its own process tree, with
/// piped stdio. `root` (the workspace root or the file's parent) becomes the
/// working directory when it is a directory. The returned error is the raw OS
/// failure; the service adds the command context.
pub(crate) fn spawn_server(
    server: &ResolvedServer,
    root: Option<&Path>,
) -> Result<Connection, String> {
    let mut command = Command::new(&server.program);
    command
        .args(&server.config.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(root) = root
        && root.is_dir()
    {
        command.current_dir(root);
    }
    configure_background_command(&mut command);
    let mut child = command.spawn().map_err(|error| format!("{error}"))?;
    let tree = ProcessTree::attach(&child);
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        // Piped stdio was requested, so a missing pipe is an OS-level failure.
        // Clean the child up rather than leaking it.
        let mut tree = tree;
        if !tree.terminate() {
            let _ = child.kill();
        }
        let _ = child.wait();
        return Err("the operating system did not provide stdin/stdout pipes".to_owned());
    };
    let stderr = child.stderr.take();
    let process = Arc::new(RealProcess {
        child: Mutex::new(child),
        tree: Mutex::new(Some(tree)),
    });
    Ok(Connection {
        outgoing: Box::new(stdin),
        incoming: Box::new(stdout),
        stderr: stderr.map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        process,
    })
}

/// Real child process: direct-child polling plus the shared process tree.
struct RealProcess {
    child: Mutex<Child>,
    tree: Mutex<Option<ProcessTree>>,
}

impl RealProcess {
    /// Terminate the tree if its handle is still held. Returns whether a
    /// tree-level mechanism handled it.
    fn terminate_tree(&self) -> bool {
        let tree = lock(&self.tree).take();
        match tree {
            Some(mut tree) => tree.terminate(),
            None => false,
        }
    }

    fn kill_child(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl ProcessControl for RealProcess {
    fn wait(&self) -> Option<i32> {
        loop {
            let status = match self.child.lock() {
                Ok(mut child) => child.try_wait(),
                Err(_) => return None,
            };
            match status {
                Ok(Some(status)) => {
                    // The direct child is gone; kill descendants that may still
                    // hold the inherited output pipes open so the reader can
                    // reach EOF.
                    let _ = self.terminate_tree();
                    return status.code();
                }
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(_) => return None,
            }
        }
    }

    fn terminate(&self) {
        if !self.terminate_tree() {
            // No tree-level mechanism was available (see `crate::process`), so
            // at least terminate the direct child.
            self.kill_child();
        }
    }
}
