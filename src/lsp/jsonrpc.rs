//! JSON-RPC 2.0 message framing and classification for LSP.
//!
//! LSP messages are JSON-RPC 2.0 payloads framed with a header block: one or
//! more `Name: value` lines (at least `Content-Length`), a blank line, then
//! exactly `Content-Length` bytes of UTF-8 JSON. Header names are ASCII and
//! case-insensitive; unknown headers (`Content-Type`, vendor headers) are
//! accepted and ignored. `Content-Length` counts **bytes**, not characters, so
//! multi-byte UTF-8 content is framed by its encoded length.
//!
//! Reading distinguishes three outcomes so the client reader loop can be
//! resilient without losing framing:
//!
//! - [`ReadOutcome::Message`] — a framed message that parsed as JSON;
//! - [`ReadOutcome::InvalidJson`] — a correctly framed body that was not valid
//!   JSON; the stream is still in sync and the reader may continue;
//! - [`ReadOutcome::Eof`] — the stream ended cleanly between messages.
//!
//! Header/framing failures ([`FrameError`]) are fatal to the stream: after a
//! bad length or truncated body there is no safe place to resynchronise.
//!
//! This module is transport-independent: it only reads from a [`BufRead`] and
//! writes to a [`Write`], so the same framing serves real child processes and
//! the in-memory pipes used by the tests.

use std::fmt;
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

/// Upper bound on an accepted `Content-Length`; protects against a corrupt or
/// hostile header asking for an enormous allocation. Real LSP payloads are far
/// smaller (a large completion list or workspace edit is at most a few MiB).
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// Upper bound on a single header line and on the number of header lines.
const MAX_HEADER_LINE_BYTES: usize = 4096;
const MAX_HEADER_COUNT: usize = 64;

/// What [`read_message`] found on the stream.
#[derive(Debug)]
pub(crate) enum ReadOutcome {
    /// A framed message that parsed as JSON (not necessarily a valid
    /// JSON-RPC object; [`classify`] decides that).
    Message(Value),
    /// A correctly framed body that was not valid JSON. The reader is still
    /// positioned at the start of the next frame, so the caller may continue.
    InvalidJson(String),
    /// The stream ended cleanly between messages.
    Eof,
}

/// A fatal framing or I/O failure while reading a message.
#[derive(Debug)]
pub(crate) enum FrameError {
    /// The underlying stream failed.
    Io(io::Error),
    /// The header block or body length did not follow the LSP framing rules.
    Malformed(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Malformed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A JSON-RPC error object returned by the server for a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
}

impl fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} (code {})", self.message, self.code)
    }
}

/// A classified incoming message.
#[derive(Debug)]
pub(crate) enum Incoming {
    /// A response to one of our requests. `id` is kept as raw JSON because a
    /// server may echo a string or null id; the client only matches numeric
    /// ids it issued.
    Response {
        id: Value,
        outcome: Result<Value, RpcError>,
    },
    /// A request from the server that must be answered.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// A notification from the server (no response expected).
    Notification { method: String, params: Value },
    /// A JSON object that is not a JSON-RPC message.
    Malformed(String),
}

/// Serialise `message` and write one framed LSP message, then flush.
///
/// Flushing every message keeps interactive requests prompt when the writer is
/// a pipe; the client's writer is never buffered across messages.
pub(crate) fn write_message<W: Write + ?Sized>(writer: &mut W, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message).map_err(io::Error::other)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Build a JSON-RPC request message.
pub(crate) fn request(id: i64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// Build a JSON-RPC notification message.
pub(crate) fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Build a successful JSON-RPC response (used for server→client requests).
pub(crate) fn response_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Build an error JSON-RPC response.
///
/// The client declines unknown server→client requests with a null result, so
/// error responses are only produced by the test fake server; the builder lives
/// here to keep the JSON-RPC shapes in one place.
#[cfg(test)]
pub(crate) fn response_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Read one framed message from `reader`.
///
/// Returns [`ReadOutcome::Eof`] when the stream ends between messages, an
/// error for malformed headers or a truncated body, and `InvalidJson` for a
/// framed body that does not parse (keeping the stream usable).
pub(crate) fn read_message<R: BufRead + ?Sized>(reader: &mut R) -> Result<ReadOutcome, FrameError> {
    let mut content_length: Option<usize> = None;
    let mut header_count = 0usize;
    loop {
        let Some(line) = read_header_line(reader)? else {
            // Clean EOF before any header bytes of this message.
            if header_count == 0 {
                return Ok(ReadOutcome::Eof);
            }
            return Err(FrameError::Malformed(
                "stream ended inside the header block".to_owned(),
            ));
        };
        let line = trim_line_ending(&line);
        if line.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_COUNT {
            return Err(FrameError::Malformed(format!(
                "more than {MAX_HEADER_COUNT} header lines in one message"
            )));
        }
        let Ok(line) = std::str::from_utf8(line) else {
            return Err(FrameError::Malformed(
                "header line is not valid UTF-8".to_owned(),
            ));
        };
        let Some((name, value)) = line.split_once(':') else {
            return Err(FrameError::Malformed(format!(
                "header line without a ':' separator: {:?}",
                line
            )));
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let length: usize = value.parse().map_err(|_| {
                FrameError::Malformed(format!("invalid Content-Length value {value:?}"))
            })?;
            if length > MAX_MESSAGE_BYTES {
                return Err(FrameError::Malformed(format!(
                    "Content-Length {length} exceeds the {MAX_MESSAGE_BYTES}-byte message limit"
                )));
            }
            if content_length.replace(length).is_some() {
                return Err(FrameError::Malformed(
                    "duplicate Content-Length header".to_owned(),
                ));
            }
        }
        // Any other header (Content-Type, vendor headers) is accepted and
        // ignored: the LSP framing only relies on Content-Length.
    }
    let Some(length) = content_length else {
        return Err(FrameError::Malformed(
            "header block is missing Content-Length".to_owned(),
        ));
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            FrameError::Malformed(format!("stream ended inside a {length}-byte message body"))
        } else {
            FrameError::Io(error)
        }
    })?;
    match serde_json::from_slice::<Value>(&body) {
        Ok(value) => Ok(ReadOutcome::Message(value)),
        Err(error) => Ok(ReadOutcome::InvalidJson(format!(
            "message body is not valid JSON: {error}"
        ))),
    }
}

/// Read one `\n`-terminated header line, bounded by
/// [`MAX_HEADER_LINE_BYTES`]. Returns `None` at EOF with no bytes read; a
/// partial final line without a newline is returned so the caller can report
/// the truncated header block.
fn read_header_line<R: BufRead + ?Sized>(reader: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut line = Vec::new();
    loop {
        let (found, consumed) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return if line.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(line))
                };
            }
            match available.iter().position(|&byte| byte == b'\n') {
                Some(index) => {
                    line.extend_from_slice(&available[..=index]);
                    (true, index + 1)
                }
                None => {
                    line.extend_from_slice(available);
                    (false, available.len())
                }
            }
        };
        reader.consume(consumed);
        if line.len() > MAX_HEADER_LINE_BYTES {
            return Err(FrameError::Malformed(format!(
                "header line exceeds {MAX_HEADER_LINE_BYTES} bytes"
            )));
        }
        if found {
            return Ok(Some(line));
        }
    }
}

/// Strip the trailing `\n` and optional `\r` from a header line.
fn trim_line_ending(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Classify a parsed JSON value as a JSON-RPC request, notification, response
/// or malformed message.
///
/// A message with a string `method` is a request when it carries a non-null
/// `id` and a notification otherwise (a null/absent id). A message without a
/// method must carry an `id` and exactly one of `result`/`error` (an `error`
/// of `null` is treated as absent, and a `result` of `null` is a valid result).
pub(crate) fn classify(message: &Value) -> Incoming {
    let Some(object) = message.as_object() else {
        return Incoming::Malformed("JSON-RPC message is not a JSON object".to_owned());
    };
    let id = object.get("id").cloned().filter(|id| !id.is_null());
    if let Some(method) = object.get("method").and_then(Value::as_str) {
        let params = object.get("params").cloned().unwrap_or(Value::Null);
        return match id {
            Some(id) => Incoming::Request {
                id,
                method: method.to_owned(),
                params,
            },
            None => Incoming::Notification {
                method: method.to_owned(),
                params,
            },
        };
    }
    let Some(id) = id else {
        return Incoming::Malformed(
            "JSON-RPC message has neither a method nor a non-null id".to_owned(),
        );
    };
    let result = object.get("result");
    let error = object.get("error").filter(|error| !error.is_null());
    match (result, error) {
        (Some(result), None) => Incoming::Response {
            id,
            outcome: Ok(result.clone()),
        },
        (None, Some(error)) => {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string());
            Incoming::Response {
                id,
                outcome: Err(RpcError { code, message }),
            }
        }
        (Some(_), Some(_)) => {
            Incoming::Malformed("JSON-RPC response carries both result and error".to_owned())
        }
        (None, None) => {
            Incoming::Malformed("JSON-RPC response carries neither result nor error".to_owned())
        }
    }
}

#[cfg(test)]
mod tests;
