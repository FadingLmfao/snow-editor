//! Client server-to-client traffic: automatic replies to server requests and
//! notification routing (diagnostics, messages, ignored progress/telemetry).

use serde_json::{Value, json};

use super::*;
use crate::lsp::jsonrpc;
use crate::lsp::protocol::{self, DiagnosticSeverity, HoverContent, Position, Range};
use crate::lsp::service::MessageLevel;
use crate::lsp::uri;

#[test]
fn server_requests_receive_automatic_replies() {
    let mut harness = harness(
        FakeServerConfig::new().behavior(|ctx, message| {
            match message.get("method").and_then(Value::as_str) {
                Some("initialized") => {
                    ctx.request(
                        100,
                        "workspace/configuration",
                        json!({"items": [{"section": "snow"}, {"section": "editor"}]}),
                    );
                    ctx.request(
                        101,
                        "client/registerCapability",
                        json!({"registrations": []}),
                    );
                    ctx.request(
                        102,
                        "client/unregisterCapability",
                        json!({"unregisterations": []}),
                    );
                    ctx.request(103, "window/workDoneProgress/create", json!({"token": "t"}));
                    ctx.request(104, "workspace/applyEdit", json!({"edit": {}}));
                    ctx.request(
                        105,
                        "window/showMessageRequest",
                        json!({"type": 3, "message": "pick one"}),
                    );
                    ctx.request(106, "custom/unknownRequest", json!({}));
                    // Notifications need no reply and must not confuse the client.
                    ctx.notify("$/progress", json!({"token": "t", "value": {}}));
                    ctx.notify("telemetry/event", json!({"event": "x"}));
                }
                Some("textDocument/hover") => {
                    ctx.reply(message, json!({"contents": "still working"}))
                }
                _ => {}
            }
        }),
        None,
    );
    wait_ready(&harness);
    assert!(
        harness.handle.wait_until(WAIT, |messages| {
            messages
                .iter()
                .filter(|message| message.get("method").is_none() && message.get("id").is_some())
                .count()
                >= 7
        }),
        "client replies: {:?}",
        harness.handle.messages()
    );
    let responses: std::collections::HashMap<i64, Value> = harness
        .handle
        .client_responses()
        .into_iter()
        .filter_map(|(id, payload)| id.as_i64().map(|id| (id, payload)))
        .collect();
    assert_eq!(responses.get(&100), Some(&json!([null, null])));
    for id in [101, 102, 103, 105, 106] {
        assert_eq!(responses.get(&id), Some(&Value::Null), "id {id}");
    }
    assert_eq!(responses.get(&104), Some(&json!({"applied": false})));
    assert_eq!(
        harness.handle.client_responses().len(),
        7,
        "only the seven server requests get a reply"
    );

    // The client still handles normal requests after the auto-reply burst.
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
            text: "still working".to_owned()
        }]
    );
    harness.client.shutdown();
}

#[test]
fn notifications_surface_diagnostics_and_messages_and_ignore_progress() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}").unwrap();
    let uri = uri::path_to_uri(&file);
    let canonical = uri::canonical_path(&file);
    let uri_for_behavior = uri.clone();
    let mut harness = harness(
        FakeServerConfig::new().behavior(move |ctx, message| {
            if message.get("method").and_then(Value::as_str) != Some("initialized") {
                return;
            }
            ctx.notify(
                "textDocument/publishDiagnostics",
                json!({
                    "uri": uri_for_behavior,
                    "diagnostics": [{
                        "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}},
                        "severity": 2,
                        "source": "rustc",
                        "message": "unused variable"
                    }]
                }),
            );
            ctx.notify("window/showMessage", json!({"type": 1, "message": "error toast"}));
            ctx.notify("window/showMessage", json!({"type": 2, "message": "warn toast"}));
            ctx.notify("window/showMessage", json!({"type": 3, "message": "info toast"}));
            ctx.notify("window/logMessage", json!({"type": 4, "message": "log line"}));
            // Ignored traffic: progress, telemetry, non-file URIs and
            // unattributable diagnostics.
            ctx.notify("$/progress", json!({"token": "t"}));
            ctx.notify("telemetry/event", json!({"event": "e"}));
            ctx.notify(
                "textDocument/publishDiagnostics",
                json!({"uri": "untitled:Untitled-1", "diagnostics": []}),
            );
            ctx.notify("textDocument/publishDiagnostics", json!({"diagnostics": []}));
        }),
        None,
    );
    wait_ready(&harness);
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
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].severity, Some(DiagnosticSeverity::Warning));
            assert_eq!(diagnostics[0].source.as_deref(), Some("rustc"));
            assert_eq!(diagnostics[0].message, "unused variable");
            assert_eq!(
                diagnostics[0].range,
                Range {
                    start: Position {
                        line: 0,
                        character: 3
                    },
                    end: Position {
                        line: 0,
                        character: 7
                    }
                }
            );
        }
        other => panic!("expected diagnostics update, got {other:?}"),
    }
    let messages: Vec<(MessageLevel, String)> = (0..4)
        .map(|_| match next_update(&harness) {
            ClientUpdate::Message { level, message, .. } => (level, message),
            other => panic!("expected message update, got {other:?}"),
        })
        .collect();
    assert_eq!(
        messages,
        vec![
            (MessageLevel::Error, "error toast".to_owned()),
            (MessageLevel::Warning, "warn toast".to_owned()),
            (MessageLevel::Info, "info toast".to_owned()),
            (MessageLevel::Log, "log line".to_owned()),
        ]
    );
    assert!(
        harness.updates.recv_timeout(QUIET).is_err(),
        "progress/telemetry/non-file diagnostics must not produce updates"
    );

    // An empty publish is forwarded as an empty list so the service can clear.
    harness.handle.send_message(jsonrpc::notification(
        "textDocument/publishDiagnostics",
        json!({"uri": uri, "diagnostics": []}),
    ));
    match next_update(&harness) {
        ClientUpdate::Diagnostics {
            path, diagnostics, ..
        } => {
            assert_eq!(path, canonical);
            assert!(diagnostics.is_empty());
        }
        other => panic!("expected empty diagnostics update, got {other:?}"),
    }
    harness.client.shutdown();
}
