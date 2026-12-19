//! JSON-RPC client and process lifecycle for one language server.
//!
//! A [`Client`] owns one spawned server: its stdin/stdout pipes, stderr drain,
//! process-tree handle and the reader thread that routes incoming messages.
//! The implementation is split by responsibility:
//!
//! - `client` (this file) — the `Client` handle: startup, document
//!   notifications, typed requests with timeout and `ContentModified` retry,
//!   graceful shutdown/`Drop`, and the shared `Core` state.
//! - `client::process` — the production process transport ([`Connection`],
//!   [`ProcessControl`], [`spawn_server`]) and the test seam.
//! - `client::reader` — the reader thread: handshake, routing, automatic
//!   replies, diagnostics/message forwarding and failure finalization.
//! - `client::wire` — the `initialize` params and document notification
//!   message builders.
//!
//! Threading model (one thread per responsibility, no central event loop):
//!
//! - **Monitor thread** blocks in [`ProcessControl::wait`] and reports the
//!   exit code on a channel. When the direct child exits it tears down
//!   descendants through the process tree so inherited pipes close.
//! - **Stderr thread** drains stderr into a bounded ring buffer used for the
//!   failure detail shown to the user; the server can never block on a full
//!   stderr pipe.
//! - **Reader thread** frames messages with [`super::jsonrpc`]: responses are
//!   handed to pending request senders, server→client requests are answered
//!   automatically (`workspace/configuration`, capability registration,
//!   `workspace/applyEdit`, ...), and notifications update diagnostics /
//!   surface messages. It also performs the `initialize` → `initialized`
//!   handshake, flushes queued document notifications, and on EOF/framing
//!   failure finalizes the server as failed.
//! - **Request waiter threads** (one short-lived thread per request) wait on
//!   the raw response channel with a timeout, retry `ContentModified` errors
//!   briefly and apply the caller's mapper to produce a typed result. This
//!   keeps every public request API a plain `Receiver<Result<T, String>>` and
//!   never holds a lock across a blocking receive.
//!
//! Document notifications issued while the server is still starting are queued
//! in the phase state: a `didOpen` is held (with `didChange`/`didSave` folded
//! into it), then sent after `initialized` and before the phase flips to
//! `Ready`. A `didClose` before readiness simply removes the queued document.
//! The phase lock also gates requests, so nothing can overtake the queued
//! `didOpen` messages.
//!
//! Failure semantics: a server that exits, closes its output, violates framing
//! or rejects `initialize` fails every pending request; the shared status
//! becomes `Failed` with a detail string (exit code, protocol issue and stderr
//! tail) and the service is told to clear this server's diagnostics and emit
//! `ServerExited`. Intentional shutdown sets a closing flag first so teardown
//! never surfaces as a failure.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::jsonrpc;
use super::lock;
use super::protocol::Diagnostic;
use super::service::{MessageLevel, ServerShared, ServerState};

mod process;
mod reader;
mod wire;

#[cfg(test)]
mod tests;

pub(crate) use process::{Connection, ProcessControl, spawn_server};
use reader::{StderrTail, spawn_stderr_drain};
use wire::{
    did_change_message, did_close_message, did_open_message, did_save_message, initialize_params,
};

/// Default per-request timeout for app-facing requests. The app applies its
/// own shorter deadlines where it needs them (format-on-save); this bound only
/// stops a silent server from leaving a request thread waiting forever.
pub(crate) const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// How long `shutdown` waits for the `shutdown` response before sending `exit`
/// and terminating the tree anyway.
const SHUTDOWN_RESPONSE_TIMEOUT: Duration = Duration::from_millis(300);
/// How long `shutdown` lets the reader observe EOF before terminating the tree.
const SHUTDOWN_READER_GRACE: Duration = Duration::from_millis(800);
/// How long `shutdown` waits for the reader after terminating the tree.
const SHUTDOWN_TERMINATE_GRACE: Duration = Duration::from_millis(500);

/// LSP error code for `ContentModified`: the server's view of the document had
/// not caught up with the client's edits yet (rust-analyzer emits it while it
/// is settling). Requests are read-only, so the client retries them briefly.
const CONTENT_MODIFIED_CODE: i64 = -32801;
/// How many times a `ContentModified` request is retried before the error is
/// returned to the caller.
const MAX_CONTENT_MODIFIED_RETRIES: usize = 2;

/// JSON-RPC id reserved for the `initialize` request; app requests start at 2.
const INITIALIZE_REQUEST_ID: i64 = 1;

/// Why a raw request failed: an RPC error (with its code, so the retry logic
/// can recognise `ContentModified`) or a client-side timeout/close.
#[derive(Clone, Debug)]
struct RequestFailure {
    code: Option<i64>,
    message: String,
}

impl RequestFailure {
    fn rpc(error: jsonrpc::RpcError) -> Self {
        Self {
            code: Some(error.code),
            message: error.to_string(),
        }
    }

    fn client(message: String) -> Self {
        Self {
            code: None,
            message,
        }
    }

    /// LSP `ContentModified` (-32801) or an equivalent message. Only this
    /// error is retried: it means "not ready yet", not "failed".
    fn is_content_modified(&self) -> bool {
        self.code == Some(CONTENT_MODIFIED_CODE)
            || self
                .message
                .to_ascii_lowercase()
                .starts_with("content modified")
    }
}

/// Backoff before retry number `attempt` (1-based): 80 ms, then 120 ms.
fn retry_delay(attempt: usize) -> Duration {
    match attempt {
        1 => Duration::from_millis(80),
        _ => Duration::from_millis(120),
    }
}

/// One message from a server thread to the service's event/diagnostic pump.
#[derive(Debug)]
pub(crate) enum ClientUpdate {
    /// Published diagnostics for one canonical path; an empty list removes the
    /// entry. `generation` ties the update to the server instance that sent it.
    Diagnostics {
        language_id: String,
        generation: u64,
        path: PathBuf,
        diagnostics: Vec<Diagnostic>,
    },
    /// A message to surface to the user (server `showMessage`/`logMessage` or
    /// a client-side send error).
    Message {
        language_id: String,
        generation: u64,
        level: MessageLevel,
        message: String,
    },
    /// The server instance failed; the service emits `ServerExited` for the
    /// matching generation.
    Exited {
        language_id: String,
        generation: u64,
        detail: String,
    },
}

/// Inputs for [`Client::start`].
pub(crate) struct ClientStart {
    pub(crate) connection: Connection,
    pub(crate) shared: Arc<Mutex<ServerShared>>,
    pub(crate) updates: Sender<ClientUpdate>,
    pub(crate) language_id: String,
    pub(crate) generation: u64,
    pub(crate) root: Option<PathBuf>,
    pub(crate) request_timeout: Duration,
}

/// A started language-server client.
pub(crate) struct Client {
    core: Core,
    request_timeout: Duration,
    /// Reader and helper threads. The reader is kept separate so `shutdown`
    /// can wait for it (bounded) without waiting on the monitor/stderr threads
    /// that finish as a consequence of process termination.
    reader: Mutex<Option<JoinHandle<()>>>,
    helpers: Mutex<Vec<JoinHandle<()>>>,
    shut_down: AtomicBool,
}

impl Client {
    /// Spawn the client threads and send the `initialize` request.
    ///
    /// `initialize` is written before this returns so the server starts its
    /// handshake immediately; the reader thread completes the handshake and
    /// transitions the phase to `Ready`.
    pub(crate) fn start(config: ClientStart) -> Self {
        let ClientStart {
            connection,
            shared,
            updates,
            language_id,
            generation,
            root,
            request_timeout,
        } = config;
        let Connection {
            outgoing,
            incoming,
            stderr,
            process,
        } = connection;
        let (exit_tx, exit_rx) = channel::<Option<i32>>();
        let stderr_tail = Arc::new(Mutex::new(StderrTail::default()));
        let mut helpers = Vec::new();
        let mut stderr_done: Option<Receiver<()>> = None;
        if let Some(pipe) = stderr {
            let (handle, done) = spawn_stderr_drain(pipe, Arc::clone(&stderr_tail));
            helpers.push(handle);
            stderr_done = Some(done);
        }
        let monitor_process = Arc::clone(&process);
        helpers.push(thread::spawn(move || {
            let code = monitor_process.wait();
            let _ = exit_tx.send(code);
        }));
        let core = Core {
            shared: Arc::clone(&shared),
            updates,
            language_id,
            generation,
            next_id: Arc::new(AtomicI64::new(INITIALIZE_REQUEST_ID + 1)),
            outgoing: Arc::new(Mutex::new(Some(outgoing))),
            pending: Arc::new(Mutex::new(HashMap::new())),
            phase: Arc::new(Mutex::new(Phase::Initializing {
                queued_docs: Vec::new(),
            })),
            closing: Arc::new(AtomicBool::new(false)),
            process,
            stderr_tail,
        };
        let initialize = jsonrpc::request(
            INITIALIZE_REQUEST_ID,
            "initialize",
            initialize_params(root.as_deref()),
        );
        // A write failure here means the pipe is already gone; the reader will
        // observe EOF and report the failure with the exit detail.
        let _ = write_outgoing(&core.outgoing, &initialize);
        let reader_core = core.clone();
        let reader_handle =
            thread::spawn(move || reader::reader_loop(reader_core, incoming, exit_rx, stderr_done));
        Self {
            core,
            request_timeout,
            reader: Mutex::new(Some(reader_handle)),
            helpers: Mutex::new(helpers),
            shut_down: AtomicBool::new(false),
        }
    }

    /// Queue or send `textDocument/didOpen`.
    ///
    /// While the server is still starting the open is queued (a second open for
    /// the same URI replaces the queued text/version); once ready it is sent
    /// immediately. A closed connection ignores the call.
    pub(crate) fn did_open(
        &self,
        uri: String,
        language_id: String,
        text: String,
        version: i64,
    ) -> Result<(), String> {
        if self.core.closing.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut phase = lock(&self.core.phase);
        match &mut *phase {
            Phase::Initializing { queued_docs } => {
                if let Some(existing) = queued_docs.iter_mut().find(|doc| doc.uri == uri) {
                    existing.language_id = language_id;
                    existing.text = text;
                    existing.version = version;
                } else {
                    queued_docs.push(QueuedDoc {
                        uri,
                        language_id,
                        text,
                        version,
                        saved: false,
                    });
                }
                Ok(())
            }
            Phase::Ready => {
                drop(phase);
                write_outgoing(
                    &self.core.outgoing,
                    &did_open_message(&uri, &language_id, &text, version),
                )
                .map_err(|error| format!("could not send didOpen: {error}"))
            }
            Phase::Closed => Ok(()),
        }
    }

    /// Queue or send a full-text `textDocument/didChange`.
    pub(crate) fn did_change(
        &self,
        uri: String,
        language_id: String,
        text: String,
        version: i64,
    ) -> Result<(), String> {
        if self.core.closing.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut phase = lock(&self.core.phase);
        match &mut *phase {
            Phase::Initializing { queued_docs } => {
                if let Some(existing) = queued_docs.iter_mut().find(|doc| doc.uri == uri) {
                    existing.text = text;
                    existing.version = version;
                } else {
                    // The open was not queued (for example the service missed
                    // it); queue the document with the current text so the
                    // change is not lost.
                    queued_docs.push(QueuedDoc {
                        uri,
                        language_id,
                        text,
                        version,
                        saved: false,
                    });
                }
                Ok(())
            }
            Phase::Ready => {
                drop(phase);
                write_outgoing(
                    &self.core.outgoing,
                    &did_change_message(&uri, &text, version),
                )
                .map_err(|error| format!("could not send didChange: {error}"))
            }
            Phase::Closed => Ok(()),
        }
    }

    /// Queue or send `textDocument/didSave` (without text).
    pub(crate) fn did_save(&self, uri: String) -> Result<(), String> {
        if self.core.closing.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut phase = lock(&self.core.phase);
        match &mut *phase {
            Phase::Initializing { queued_docs } => {
                if let Some(existing) = queued_docs.iter_mut().find(|doc| doc.uri == uri) {
                    existing.saved = true;
                }
                Ok(())
            }
            Phase::Ready => {
                drop(phase);
                write_outgoing(&self.core.outgoing, &did_save_message(&uri))
                    .map_err(|error| format!("could not send didSave: {error}"))
            }
            Phase::Closed => Ok(()),
        }
    }

    /// Queue-remove or send `textDocument/didClose`.
    pub(crate) fn did_close(&self, uri: String) -> Result<(), String> {
        if self.core.closing.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut phase = lock(&self.core.phase);
        match &mut *phase {
            Phase::Initializing { queued_docs } => {
                queued_docs.retain(|doc| doc.uri != uri);
                Ok(())
            }
            Phase::Ready => {
                drop(phase);
                write_outgoing(&self.core.outgoing, &did_close_message(&uri))
                    .map_err(|error| format!("could not send didClose: {error}"))
            }
            Phase::Closed => Ok(()),
        }
    }

    /// Send a typed request. Returns `None` when the server is not ready (or
    /// the connection is closing); otherwise a receiver that yields the mapped
    /// result, an RPC error or a timeout error.
    ///
    /// A request that fails with LSP `ContentModified` (-32801) is retried up
    /// to [`MAX_CONTENT_MODIFIED_RETRIES`] times with a short backoff (80 ms,
    /// 120 ms): servers such as rust-analyzer return it while their view of
    /// the document is still catching up, and an immediate retry usually
    /// succeeds. Other RPC errors, timeouts and a closing connection are never
    /// retried. Retries stop as soon as shutdown/close begins.
    ///
    /// `map` runs on the per-request waiter thread and converts the raw JSON
    /// `result` into the caller's type. The lock order is phase → pending →
    /// outgoing; no lock is held while the receiver blocks.
    pub(crate) fn request<T, F>(
        &self,
        method: &str,
        params: Value,
        map: F,
    ) -> Option<Receiver<Result<T, String>>>
    where
        T: Send + 'static,
        F: FnOnce(&Value) -> Result<T, String> + Send + 'static,
    {
        let (typed_tx, typed_rx) = channel::<Result<T, String>>();
        let phase = lock(&self.core.phase);
        if !matches!(*phase, Phase::Ready) || self.core.closing.load(Ordering::SeqCst) {
            return None;
        }
        let id = self.core.next_id.fetch_add(1, Ordering::Relaxed);
        let (raw_tx, raw_rx) = channel::<Result<Value, RequestFailure>>();
        lock(&self.core.pending).insert(id, raw_tx);
        let message = jsonrpc::request(id, method, params.clone());
        if let Err(error) = write_outgoing(&self.core.outgoing, &message) {
            lock(&self.core.pending).remove(&id);
            drop(phase);
            let _ = typed_tx.send(Err(format!("could not send `{method}`: {error}")));
            return Some(typed_rx);
        }
        drop(phase);
        let core = self.core.clone();
        let timeout = self.request_timeout;
        let method = method.to_owned();
        thread::spawn(move || {
            let outcome = match wait_for_response(&core, &method, params, id, raw_rx, timeout) {
                Ok(value) => map(&value),
                Err(error) => Err(error),
            };
            let _ = typed_tx.send(outcome);
        });
        Some(typed_rx)
    }

    /// Gracefully stop the server: `shutdown` request (short timeout), `exit`
    /// notification, close stdin, wait briefly for the reader, then terminate
    /// the process tree. Bounded and idempotent; never leaves descendants
    /// running.
    pub(crate) fn shutdown(&mut self) {
        if self.shut_down.swap(true, Ordering::SeqCst) {
            return;
        }
        self.core.closing.store(true, Ordering::SeqCst);
        let ready = {
            let shared = lock(&self.core.shared);
            shared.status.state == ServerState::Ready && !shared.exited
        };
        if ready {
            let id = self.core.next_id.fetch_add(1, Ordering::Relaxed);
            let (raw_tx, raw_rx) = channel::<Result<Value, RequestFailure>>();
            lock(&self.core.pending).insert(id, raw_tx);
            let shutdown = jsonrpc::request(id, "shutdown", Value::Null);
            if write_outgoing(&self.core.outgoing, &shutdown).is_ok() {
                let _ = raw_rx.recv_timeout(SHUTDOWN_RESPONSE_TIMEOUT);
            }
            lock(&self.core.pending).remove(&id);
            let exit = jsonrpc::notification("exit", Value::Null);
            let _ = write_outgoing(&self.core.outgoing, &exit);
        }
        // Closing stdin tells the server to exit; taking the writer drops the
        // pipe handle.
        let writer = lock(&self.core.outgoing).take();
        drop(writer);
        self.wait_for_reader(SHUTDOWN_READER_GRACE);
        self.core.process.terminate();
        self.wait_for_reader(SHUTDOWN_TERMINATE_GRACE);
        self.core.mark_closed();
        self.join_finished();
    }

    /// Wait (bounded) until the reader thread has finished.
    fn wait_for_reader(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let finished = lock(&self.reader)
                .as_ref()
                .is_none_or(JoinHandle::is_finished);
            if finished || Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Join reader/helper threads that have finished; leave still-blocked ones
    /// detached rather than waiting forever on a pipe that escaped the tree.
    fn join_finished(&self) {
        if let Some(handle) = lock(&self.reader).take()
            && handle.is_finished()
        {
            let _ = handle.join();
        }
        let helpers = std::mem::take(&mut *lock(&self.helpers));
        for handle in helpers {
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if !self.shut_down.swap(true, Ordering::SeqCst) {
            // Dropped without an explicit `shutdown`: fail pending requests,
            // close the pipes and terminate the tree so no server survives its
            // owner. The reader/monitor threads observe the closed pipes and
            // end on their own.
            self.core.closing.store(true, Ordering::SeqCst);
            self.core.mark_closed();
            let writer = lock(&self.core.outgoing).take();
            drop(writer);
            self.core.process.terminate();
        }
    }
}

/// Wait for the raw response to a request, retrying briefly on
/// `ContentModified`.
///
/// Runs on the per-request waiter thread; returns the raw JSON result or the
/// error message for the caller's receiver. A retry re-sends the same method
/// and params under a fresh JSON-RPC id (the old id was already completed by
/// the error response), and stops as soon as the connection starts closing.
/// Timeouts are per attempt and are never retried.
fn wait_for_response(
    core: &Core,
    method: &str,
    params: Value,
    first_id: i64,
    first_rx: Receiver<Result<Value, RequestFailure>>,
    timeout: Duration,
) -> Result<Value, String> {
    let mut id = first_id;
    let mut rx = first_rx;
    let mut attempt = 0usize;
    loop {
        match rx.recv_timeout(timeout) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(failure)) => {
                if failure.is_content_modified() && attempt < MAX_CONTENT_MODIFIED_RETRIES {
                    attempt += 1;
                    thread::sleep(retry_delay(attempt));
                    // Do not retry into a closing or closed connection: report
                    // the closure so a request racing shutdown fails promptly.
                    if core.closing.load(Ordering::SeqCst)
                        || !matches!(*lock(&core.phase), Phase::Ready)
                    {
                        return Err(format!(
                            "`{method}` failed: the language server connection closed"
                        ));
                    }
                    let next_id = core.next_id.fetch_add(1, Ordering::Relaxed);
                    let (tx, next_rx) = channel::<Result<Value, RequestFailure>>();
                    lock(&core.pending).insert(next_id, tx);
                    let resent = jsonrpc::request(next_id, method, params.clone());
                    if let Err(error) = write_outgoing(&core.outgoing, &resent) {
                        lock(&core.pending).remove(&next_id);
                        return Err(format!("could not send `{method}`: {error}"));
                    }
                    id = next_id;
                    rx = next_rx;
                    continue;
                }
                return Err(failure.message);
            }
            Err(RecvTimeoutError::Timeout) => {
                lock(&core.pending).remove(&id);
                return Err(format!(
                    "`{method}` timed out after {} ms",
                    timeout.as_millis()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!(
                    "`{method}` failed: the language server connection closed"
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Shared client state
// ---------------------------------------------------------------------------

/// A document queued while the server is starting.
struct QueuedDoc {
    uri: String,
    language_id: String,
    text: String,
    version: i64,
    /// A `didSave` arrived before the server became ready; it is sent right
    /// after the queued `didOpen`.
    saved: bool,
}

/// Connection phase; the lock also serialises message sending against the
/// handshake flush so no notification can overtake a queued `didOpen`.
enum Phase {
    Initializing { queued_docs: Vec<QueuedDoc> },
    Ready,
    Closed,
}

/// Raw response channel for one in-flight request.
type PendingSender = Sender<Result<Value, RequestFailure>>;
/// In-flight requests awaiting a response, keyed by JSON-RPC id.
type PendingMap = HashMap<i64, PendingSender>;

/// State shared by the `Client` handle and its threads.
#[derive(Clone)]
struct Core {
    shared: Arc<Mutex<ServerShared>>,
    updates: Sender<ClientUpdate>,
    language_id: String,
    generation: u64,
    next_id: Arc<AtomicI64>,
    outgoing: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pending: Arc<Mutex<PendingMap>>,
    phase: Arc<Mutex<Phase>>,
    closing: Arc<AtomicBool>,
    process: Arc<dyn ProcessControl>,
    stderr_tail: Arc<Mutex<StderrTail>>,
}

impl Core {
    /// Fail and drain every pending request with `error`.
    fn fail_pending(&self, error: &str) {
        let senders: Vec<PendingSender> = {
            let mut pending = lock(&self.pending);
            pending.drain().map(|(_, sender)| sender).collect()
        };
        for sender in senders {
            let _ = sender.send(Err(RequestFailure::client(error.to_owned())));
        }
    }

    /// Move to the closed phase and fail pending requests without emitting
    /// failure events (used by intentional shutdown and `Drop`).
    fn mark_closed(&self) {
        *lock(&self.phase) = Phase::Closed;
        let mut shared = lock(&self.shared);
        shared.exited = true;
        drop(shared);
        self.fail_pending("the language server connection closed");
    }

    /// Mark the server failed, fail pending requests, clear its diagnostics
    /// and notify the service. Idempotent.
    fn finalize_failure(&self, detail: String, published: &HashSet<PathBuf>) {
        {
            let mut phase = lock(&self.phase);
            *phase = Phase::Closed;
        }
        self.fail_pending(&detail);
        let (already_exited, language_id) = {
            let mut shared = lock(&self.shared);
            let already_exited = shared.exited;
            shared.exited = true;
            shared.status.state = ServerState::Failed;
            shared.status.detail = detail.clone();
            (already_exited, shared.status.language_id.clone())
        };
        if already_exited {
            return;
        }
        // Clear diagnostics this server published, then report the exit. The
        // service applies these in order during `poll_events`.
        for path in published {
            let _ = self.updates.send(ClientUpdate::Diagnostics {
                language_id: language_id.clone(),
                generation: self.generation,
                path: path.clone(),
                diagnostics: Vec::new(),
            });
        }
        let _ = self.updates.send(ClientUpdate::Exited {
            language_id,
            generation: self.generation,
            detail,
        });
    }

    fn send_update_message(&self, level: MessageLevel, message: String) {
        let _ = self.updates.send(ClientUpdate::Message {
            language_id: self.language_id.clone(),
            generation: self.generation,
            level,
            message,
        });
    }
}

// ---------------------------------------------------------------------------
// Streams, stderr and small helpers
// ---------------------------------------------------------------------------

/// Write one framed message to the outgoing stream. A missing writer means the
/// connection was closed during shutdown.
fn write_outgoing(
    outgoing: &Mutex<Option<Box<dyn Write + Send>>>,
    message: &Value,
) -> Result<(), String> {
    let mut guard = lock(outgoing);
    let Some(writer) = guard.as_mut() else {
        return Err("the connection is closed".to_owned());
    };
    jsonrpc::write_message(writer, message).map_err(|error| error.to_string())
}
