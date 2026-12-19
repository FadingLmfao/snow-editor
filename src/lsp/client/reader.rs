//! Reader thread and server-message routing for one language server.
//!
//! The reader owns the incoming stream: it performs the `initialize` →
//! `initialized` handshake, flushes queued document notifications, routes
//! responses to pending request senders, answers server→client requests
//! automatically, forwards diagnostics/messages to the service and, on
//! EOF/framing failure, finalizes the server as failed with an exit detail.
//! Keeping this out of `client.rs` keeps the client handle/request API
//! readable; the pieces communicate only through [`super::Core`].
//!
//! Server→client requests are answered per LSP expectations for the
//! capabilities we advertise: `workspace/configuration` returns one `null` per
//! requested item, `workspace/applyEdit` reports `applied: false`, and
//! capability registration, progress-token creation, `showMessageRequest` and
//! anything unknown get a `null` result. Notifications that the editor does
//! not use (`$/progress`, `telemetry/event`, ...) are ignored. Malformed JSON
//! bodies are recoverable and logged (bounded); malformed framing is fatal.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::lsp::jsonrpc::{self, Incoming, ReadOutcome};
use crate::lsp::lock;
use crate::lsp::protocol;
use crate::lsp::service::{MessageLevel, ServerState};
use crate::lsp::uri;

use super::wire::{did_open_message, did_save_message};
use super::{ClientUpdate, Core, INITIALIZE_REQUEST_ID, Phase, RequestFailure, write_outgoing};

/// How long the reader waits for a natural exit code after EOF before
/// terminating a server that closed its output but kept running.
const EXIT_CODE_WAIT: Duration = Duration::from_millis(750);
/// How long the reader waits for the exit code after it terminated the server.
const EXIT_CODE_WAIT_AFTER_TERMINATE: Duration = Duration::from_secs(2);
/// Bounded stderr tail shown as failure detail.
pub(super) const STDERR_TAIL_LINES: usize = 12;
const STDERR_LINE_CHARS: usize = 400;
/// Maximum number of malformed-message notes surfaced as `Log` messages.
const MAX_PROTOCOL_NOTES: usize = 3;

/// The reader thread body: handshake, then route messages until EOF/framing
/// error, then finalize.
pub(super) fn reader_loop(
    core: Core,
    incoming: Box<dyn Read + Send>,
    exit_rx: Receiver<Option<i32>>,
    stderr_done: Option<Receiver<()>>,
) {
    let mut reader = BufReader::new(incoming);
    let mut handshake_pending = true;
    let mut published: HashSet<PathBuf> = HashSet::new();
    let mut protocol_issue: Option<String> = None;
    let mut malformed_notes = 0usize;
    let mut eof = false;

    loop {
        match jsonrpc::read_message(&mut reader) {
            Ok(ReadOutcome::Eof) => {
                eof = true;
                break;
            }
            Ok(ReadOutcome::InvalidJson(error)) => {
                // Framing stayed in sync, so keep reading; record the issue and
                // surface it as a log message (bounded).
                protocol_issue = Some(format!("invalid JSON from server: {error}"));
                if malformed_notes < MAX_PROTOCOL_NOTES {
                    malformed_notes += 1;
                    core.send_update_message(
                        MessageLevel::Log,
                        format!(
                            "ignored an invalid JSON message from the language server: {error}"
                        ),
                    );
                }
            }
            Err(error) => {
                protocol_issue = Some(format!("protocol error from server: {error}"));
                break;
            }
            Ok(ReadOutcome::Message(message)) => match jsonrpc::classify(&message) {
                Incoming::Response { id, outcome } => {
                    if handshake_pending && id.as_i64() == Some(INITIALIZE_REQUEST_ID) {
                        handshake_pending = false;
                        match outcome {
                            Ok(result) => {
                                if !complete_handshake(&core, &result, &mut published) {
                                    // The handshake itself could not be sent;
                                    // failure was already finalized.
                                    core.process.terminate();
                                    return;
                                }
                            }
                            Err(error) => {
                                let detail =
                                    format!("language server rejected initialize: {error}");
                                core.finalize_failure(detail, &published);
                                core.process.terminate();
                                return;
                            }
                        }
                    } else if let Some(id) = id.as_i64() {
                        let sender = lock(&core.pending).remove(&id);
                        if let Some(sender) = sender {
                            let _ = sender.send(outcome.map_err(RequestFailure::rpc));
                        }
                    }
                }
                Incoming::Request { id, method, params } => {
                    reply_to_server_request(&core, id, &method, &params);
                }
                Incoming::Notification { method, params } => {
                    handle_notification(&core, &method, &params, &mut published);
                }
                Incoming::Malformed(reason) => {
                    protocol_issue = Some(format!("ignored malformed message: {reason}"));
                    if malformed_notes < MAX_PROTOCOL_NOTES {
                        malformed_notes += 1;
                        core.send_update_message(
                            MessageLevel::Log,
                            format!(
                                "ignored a malformed message from the language server: {reason}"
                            ),
                        );
                    }
                }
            },
        }
    }

    // The stream ended (clean EOF, framing error, or a write failure during the
    // handshake already returned). Determine the exit code: a server that
    // exited on its own reports it within a poll interval; one that closed its
    // output but kept running is terminated.
    let closing = core.closing.load(std::sync::atomic::Ordering::SeqCst);
    let mut exit_code = match exit_rx.recv_timeout(EXIT_CODE_WAIT) {
        Ok(code) => code,
        Err(_) => {
            core.process.terminate();
            exit_rx
                .recv_timeout(EXIT_CODE_WAIT_AFTER_TERMINATE)
                .unwrap_or(None)
        }
    };
    if closing {
        core.mark_closed();
        return;
    }
    if exit_code.is_none() && eof {
        // The process may have exited between the first wait and termination;
        // an unknown code with a clean EOF is reported as "closed its output".
        exit_code = exit_rx.try_recv().unwrap_or(None);
    }
    // Give the stderr drain a brief moment to reach EOF so the failure detail
    // can include the last lines the server wrote before dying.
    if let Some(done) = &stderr_done {
        let _ = done.recv_timeout(Duration::from_millis(100));
    }
    let stderr_tail = lock(&core.stderr_tail).summary();
    let detail = build_exit_detail(exit_code, &stderr_tail, protocol_issue.as_deref(), eof);
    core.finalize_failure(detail, &published);
}

/// Send `initialized`, flush queued document notifications and flip the phase
/// to `Ready`. Returns `false` when a write failed and the server was finalized
/// as failed.
fn complete_handshake(core: &Core, result: &Value, published: &mut HashSet<PathBuf>) -> bool {
    let capabilities = protocol::parse_server_capabilities(result);
    // Hold the phase lock across `initialized` + the flush + the transition so
    // no document notification or request can interleave before the queued
    // `didOpen` messages.
    let mut phase = lock(&core.phase);
    let mut write_error: Option<String> = None;
    let initialized = jsonrpc::notification("initialized", json!({}));
    if let Err(error) = write_outgoing(&core.outgoing, &initialized) {
        write_error = Some(format!("could not send `initialized`: {error}"));
    }
    if write_error.is_none()
        && let Phase::Initializing { queued_docs } = &mut *phase
    {
        for doc in queued_docs.drain(..) {
            if let Err(error) = write_outgoing(
                &core.outgoing,
                &did_open_message(&doc.uri, &doc.language_id, &doc.text, doc.version),
            ) {
                write_error = Some(format!("could not send didOpen: {error}"));
                break;
            }
            if doc.saved
                && let Err(error) = write_outgoing(&core.outgoing, &did_save_message(&doc.uri))
            {
                write_error = Some(format!("could not send didSave: {error}"));
                break;
            }
        }
        let _ = published;
    }
    if let Some(error) = write_error {
        drop(phase);
        core.finalize_failure(error, published);
        return false;
    }
    *phase = Phase::Ready;
    drop(phase);
    {
        let mut shared = lock(&core.shared);
        shared.capabilities = capabilities;
        shared.status.state = ServerState::Ready;
        shared.status.detail = "ready".to_owned();
    }
    true
}

/// Reply to a server→client request. The client advertises no workspace
/// configuration or apply-edit support, so most requests are declined with a
/// null result; `workspace/configuration` must return one entry per requested
/// item and `workspace/applyEdit` reports `applied: false`.
fn reply_to_server_request(core: &Core, id: Value, method: &str, params: &Value) {
    let reply = match method {
        "workspace/configuration" => {
            let count = params
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            jsonrpc::response_result(id, Value::Array(vec![Value::Null; count]))
        }
        "workspace/applyEdit" => jsonrpc::response_result(id, json!({"applied": false})),
        // client/registerCapability, client/unregisterCapability,
        // window/workDoneProgress/create, window/showMessageRequest and any
        // unknown request: acknowledge with a null result.
        _ => jsonrpc::response_result(id, Value::Null),
    };
    let _ = write_outgoing(&core.outgoing, &reply);
}

/// Route a server notification. Diagnostics and messages are forwarded to the
/// service; progress/telemetry and other notifications are ignored.
fn handle_notification(
    core: &Core,
    method: &str,
    params: &Value,
    published: &mut HashSet<PathBuf>,
) {
    match method {
        "textDocument/publishDiagnostics" => {
            let Some(parsed) = protocol::parse_publish_diagnostics(params) else {
                return;
            };
            let Some(path) = uri::uri_to_path(&parsed.uri) else {
                // Non-file URIs (untitled/virtual documents) are not part of
                // the editor's file-backed diagnostics.
                return;
            };
            let key = uri::canonical_path(&path);
            published.insert(key.clone());
            let _ = core.updates.send(ClientUpdate::Diagnostics {
                language_id: core.language_id.clone(),
                generation: core.generation,
                path: key,
                diagnostics: parsed.diagnostics,
            });
        }
        "window/showMessage" | "window/logMessage" => {
            let Some(message) = params.get("message").and_then(Value::as_str) else {
                return;
            };
            let level = if method == "window/logMessage" {
                MessageLevel::Log
            } else {
                match params.get("type").and_then(Value::as_u64) {
                    Some(1) => MessageLevel::Error,
                    Some(2) => MessageLevel::Warning,
                    Some(3) => MessageLevel::Info,
                    _ => MessageLevel::Log,
                }
            };
            core.send_update_message(level, message.to_owned());
        }
        // `$/progress`, `telemetry/event` and any other notification have no
        // editor-visible effect.
        _ => {}
    }
}

/// Build the failure detail shown in status rows/toasts: exit code or output
/// closure, protocol issue if framing was at fault, and the stderr tail.
pub(super) fn build_exit_detail(
    exit_code: Option<i32>,
    stderr_tail: &str,
    protocol_issue: Option<&str>,
    eof: bool,
) -> String {
    let mut detail = match exit_code {
        Some(code) => format!("language server exited with code {code}"),
        None if eof => "language server closed its output".to_owned(),
        None => "language server exited unexpectedly".to_owned(),
    };
    if let Some(issue) = protocol_issue {
        detail.push_str("; ");
        detail.push_str(issue);
    }
    if !stderr_tail.is_empty() {
        detail.push_str(": ");
        detail.push_str(stderr_tail);
    }
    detail
}

/// Bounded ring buffer of stderr lines for failure detail.
#[derive(Default)]
pub(super) struct StderrTail {
    lines: VecDeque<String>,
}

impl StderrTail {
    pub(super) fn push(&mut self, line: String) {
        if line.is_empty() {
            return;
        }
        while self.lines.len() >= STDERR_TAIL_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Last stderr lines joined for one-line display.
    pub(super) fn summary(&self) -> String {
        self.lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

/// Drain a stderr pipe into the bounded tail so the child never blocks writing
/// diagnostics to stderr. The returned receiver signals when the pipe reached
/// EOF, so the reader can wait briefly for the tail before reporting a crash.
pub(super) fn spawn_stderr_drain(
    pipe: Box<dyn Read + Send>,
    tail: Arc<Mutex<StderrTail>>,
) -> (JoinHandle<()>, Receiver<()>) {
    let (done_tx, done_rx) = channel::<()>();
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while matches!(buffer.last(), Some(b'\n' | b'\r')) {
                        buffer.pop();
                    }
                    let mut line = String::from_utf8_lossy(&buffer).into_owned();
                    if line.chars().count() > STDERR_LINE_CHARS {
                        line = line.chars().take(STDERR_LINE_CHARS).collect::<String>() + "…";
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    lock(&tail).push(trimmed.to_owned());
                }
            }
        }
        let _ = done_tx.send(());
    });
    (handle, done_rx)
}
