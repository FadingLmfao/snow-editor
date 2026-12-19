//! Client failure paths: server crash, closed output and malformed messages.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;
use crate::lsp::protocol::{self, HoverContent};
use crate::lsp::service::MessageLevel;
use crate::lsp::uri;

#[test]
fn server_exit_fails_pending_clears_diagnostics_and_reports_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}").unwrap();
    let uri = uri::path_to_uri(&file);
    let canonical = uri::canonical_path(&file);
    let uri_for_behavior = uri.clone();
    let harness = harness(
        FakeServerConfig::new().with_stderr().behavior(move |ctx, message| {
            match message.get("method").and_then(Value::as_str) {
                Some("initialized") => {
                    ctx.notify(
                        "textDocument/publishDiagnostics",
                        json!({
                            "uri": uri_for_behavior,
                            "diagnostics": [{
                                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                                "message": "oops"
                            }]
                        }),
                    );
                }
                Some("textDocument/hover") => {
                    ctx.write_stderr("fatal: exploded in server\n");
                    ctx.exit(Some(7));
                }
                _ => {}
            }
        }),
        None,
    );
    wait_ready(&harness);
    // First update: the published diagnostics.
    match next_update(&harness) {
        ClientUpdate::Diagnostics { diagnostics, .. } => assert_eq!(diagnostics.len(), 1),
        other => panic!("expected diagnostics update, got {other:?}"),
    }
    // Start a request the server abandons by exiting.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({}),
            protocol::parse_hover_response,
        )
        .unwrap();
    // The server's published diagnostics are cleared before the exit update.
    match next_update(&harness) {
        ClientUpdate::Diagnostics {
            language_id,
            generation,
            path,
            diagnostics,
        } => {
            assert_eq!(language_id, "rust");
            assert_eq!(generation, 7);
            assert_eq!(path, canonical);
            assert!(diagnostics.is_empty());
        }
        other => panic!("expected cleared diagnostics, got {other:?}"),
    }
    let detail = match next_update(&harness) {
        ClientUpdate::Exited {
            language_id,
            generation,
            detail,
        } => {
            assert_eq!(language_id, "rust");
            assert_eq!(generation, 7);
            detail
        }
        other => panic!("expected exit update, got {other:?}"),
    };
    assert!(detail.contains("exited with code 7"), "{detail}");
    assert!(detail.contains("fatal: exploded in server"), "{detail}");
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("exited with code 7"), "{error}");
    assert!(error.contains("fatal: exploded in server"), "{error}");
    {
        let shared = lock(&harness.shared);
        assert_eq!(shared.status.state, ServerState::Failed);
        assert_eq!(shared.status.detail, detail);
        assert!(shared.exited);
    }
    assert!(harness.handle.is_exited());
    assert!(
        harness.updates.recv_timeout(QUIET).is_err(),
        "finalization must emit exactly one clear per path and one exit"
    );
    // No auto-restart: the failed client refuses new requests.
    assert!(
        harness
            .client
            .request::<Value, _>("textDocument/hover", json!({}), |_| Ok(Value::Null))
            .is_none()
    );
}

#[test]
fn server_that_closes_output_without_exiting_is_terminated() {
    let harness = harness(
        FakeServerConfig::new().behavior(|ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                // No reply and no exit: just close stdout.
                ctx.close_output();
            }
        }),
        None,
    );
    wait_ready(&harness);
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let detail = match next_update(&harness) {
        ClientUpdate::Exited { detail, .. } => detail,
        other => panic!("expected exit update, got {other:?}"),
    };
    assert!(detail.contains("closed its output"), "{detail}");
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("closed its output"), "{error}");
    assert!(
        harness.handle.wait_terminated(WAIT),
        "a server that closes its output but keeps running must be terminated"
    );
    assert_eq!(lock(&harness.shared).status.state, ServerState::Failed);
}

#[test]
fn malformed_json_and_unexpected_messages_are_ignored_while_framing_stays_usable() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_behavior = Arc::clone(&calls);
    let harness = harness(
        FakeServerConfig::new().behavior(move |ctx, message| {
            if message.get("method").and_then(Value::as_str) != Some("textDocument/hover") {
                return;
            }
            let index = calls_for_behavior.fetch_add(1, Ordering::SeqCst);
            match index {
                0 => {
                    // Correct framing with an invalid JSON body is recoverable.
                    let body = "{this is not json}";
                    ctx.send_raw(
                        format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes(),
                    );
                    // Valid JSON that is not a JSON-RPC message: ignored.
                    ctx.send(json!("not a json-rpc message"));
                    ctx.send(json!({"jsonrpc": "2.0"}));
                    // The server keeps working and answers the request.
                    ctx.reply(message, json!({"contents": "ok"}));
                }
                1 => {
                    // Malformed framing is fatal to the stream.
                    ctx.send_raw(b"Content-Length: banana\r\n\r\n");
                }
                _ => {}
            }
        }),
        None,
    );
    wait_ready(&harness);
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let hover = receiver.recv_timeout(WAIT).unwrap().unwrap().unwrap();
    assert_eq!(
        hover.contents,
        vec![HoverContent {
            language: None,
            text: "ok".to_owned()
        }],
        "a recoverable invalid body must not lose the following response"
    );
    let mut logs = Vec::new();
    while logs.len() < 3 {
        match next_update(&harness) {
            ClientUpdate::Message { level, message, .. } => {
                assert_eq!(level, MessageLevel::Log);
                logs.push(message);
            }
            other => panic!("expected log update, got {other:?}"),
        }
    }
    assert!(logs[0].contains("invalid JSON"), "{logs:?}");
    assert!(logs[1].contains("malformed"), "{logs:?}");
    assert!(logs[2].contains("malformed"), "{logs:?}");

    // A framing error fails the in-flight request with a protocol detail.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let detail = match next_update(&harness) {
        ClientUpdate::Exited { detail, .. } => detail,
        other => panic!("expected exit update, got {other:?}"),
    };
    assert!(detail.contains("protocol error"), "{detail}");
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("protocol error"), "{error}");
    assert!(harness.handle.wait_terminated(WAIT));
}
