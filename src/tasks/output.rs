//! Task output collection: reader threads, streaming events and line formatting.
//!
//! Each output pipe gets its own reader thread so a long-running or blocked
//! stream cannot stall the other. Lines are decoded lossily as UTF-8, stripped
//! of `\r`/`\n`, and capped before being sent as [`TaskEvent::Line`] events.
//!
//! Reader threads reach end-of-file once the task's process tree is gone:
//! descendants inherit the pipe write handles, so the waiter in `runner`
//! terminates the tree before shutting the readers down. The bounded wait in
//! [`OutputReaders::shutdown`] is a last-resort guard so a descendant that
//! escaped the platform job/process group cannot wedge the waiter thread.

use std::io::{BufRead, BufReader, Read};
use std::process::{ChildStderr, ChildStdout};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Keep one absurdly long line from blowing up the UI; cargo and compilers
/// emit long lines only rarely.
const MAX_LINE_CHARS: usize = 4000;

/// How long the waiter waits for reader threads after the process tree has
/// been terminated. Pipes normally reach end-of-file immediately; this
/// deadline only bounds the pathological case of an escaped descendant.
const READER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Which standard stream a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// Events streamed from a running task to the output drawer.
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

/// Owns the reader threads draining one task's output pipes.
///
/// A sender clone lives in every reader thread, so the event channel
/// disconnects only after the waiter has sent [`TaskEvent::Finished`] *and*
/// every reader has exited.
pub(crate) struct OutputReaders {
    handles: Vec<JoinHandle<()>>,
    done: Receiver<()>,
}

impl OutputReaders {
    /// Start one reader thread per piped stream.
    pub(crate) fn spawn(
        stdout: Option<ChildStdout>,
        stderr: Option<ChildStderr>,
        sender: &Sender<TaskEvent>,
    ) -> Self {
        let (done_tx, done) = channel::<()>();
        let mut handles = Vec::with_capacity(2);
        if let Some(pipe) = stdout {
            handles.push(spawn_reader(
                pipe,
                OutputStream::Stdout,
                sender.clone(),
                done_tx.clone(),
            ));
        }
        if let Some(pipe) = stderr {
            handles.push(spawn_reader(
                pipe,
                OutputStream::Stderr,
                sender.clone(),
                done_tx.clone(),
            ));
        }
        // Only the reader threads keep completion senders now; dropping ours
        // lets `shutdown` observe `Disconnected` if a reader panics.
        drop(done_tx);
        Self { handles, done }
    }

    /// Wait for the readers to reach end-of-file and join them.
    ///
    /// Call only after the process tree has been terminated. A reader that has
    /// not finished within [`READER_SHUTDOWN_TIMEOUT`] is left detached and the
    /// waiter still reports completion: joining it would block forever on a
    /// pipe whose write end escaped the process tree.
    pub(crate) fn shutdown(self) {
        let deadline = Instant::now() + READER_SHUTDOWN_TIMEOUT;
        let mut pending = self.handles.len();
        while pending > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            match self.done.recv_timeout(remaining) {
                Ok(()) => pending -= 1,
                Err(RecvTimeoutError::Timeout) => break,
                // A reader panicked before signalling; its handle is detached.
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        if pending == 0 {
            for handle in self.handles {
                let _ = handle.join();
            }
        }
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    pipe: R,
    stream: OutputStream,
    sender: Sender<TaskEvent>,
    done: Sender<()>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        read_lines(pipe, stream, &sender);
        // Signal completion on every exit path, including send failures after
        // the receiver was dropped, so `shutdown` never waits on a dead reader.
        let _ = done.send(());
    })
}

fn read_lines<R: Read>(pipe: R, stream: OutputStream, sender: &Sender<TaskEvent>) {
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
}
