//! Client request tests: typed responses, RPC/mapping errors, timeouts and
//! `ContentModified` retries.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::lsp::protocol::{self, CompletionTextEdit, HoverContent, Position, Range, TextEdit};

#[test]
fn typed_requests_parse_results_errors_and_mapping_failures() {
    let hover_range = json!({
        "start": {"line": 1, "character": 2},
        "end": {"line": 1, "character": 5}
    });
    let mut harness = harness(
        FakeServerConfig::new().behavior(move |ctx, message| {
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                return;
            };
            match method {
                "textDocument/hover" => match message["params"]["position"]["line"].as_u64() {
                    Some(8) => ctx.reply_error(message, -32601, "hover unavailable"),
                    // A result of the wrong JSON kind: the mapper must reject it.
                    Some(9) => ctx.reply(message, json!("nonsense")),
                    _ => ctx.reply(
                        message,
                        json!({
                            "contents": [
                                {"language": "rust", "value": "fn f()"},
                                "prose"
                            ],
                            "range": hover_range
                        }),
                    ),
                },
                "textDocument/completion" => ctx.reply(
                    message,
                    json!({
                        "isIncomplete": false,
                        "items": [{
                            "label": "alpha",
                            "kind": 3,
                            "textEdit": {
                                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                                "newText": "alpha"
                            }
                        }]
                    }),
                ),
                "textDocument/definition" => ctx.reply(
                    message,
                    json!([{
                        "uri": "file:///work/a.rs",
                        "range": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 4}}
                    }]),
                ),
                "textDocument/formatting" => ctx.reply(
                    message,
                    json!([{
                        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
                        "newText": "fmt\n"
                    }]),
                ),
                _ => ctx.reply_error(message, -32601, "unexpected method"),
            }
        }),
        None,
    );
    wait_ready(&harness);

    // Hover: MarkedString + string flatten into ordered HoverContent blocks.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({"position": {"line": 1, "character": 2}}),
            protocol::parse_hover_response,
        )
        .expect("ready client accepts requests");
    let hover = receiver
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap()
        .expect("hover result");
    assert_eq!(
        hover.contents,
        vec![
            HoverContent {
                language: Some("rust".to_owned()),
                text: "fn f()".to_owned()
            },
            HoverContent {
                language: None,
                text: "prose".to_owned()
            }
        ]
    );
    assert_eq!(
        hover.range,
        Some(Range {
            start: Position {
                line: 1,
                character: 2
            },
            end: Position {
                line: 1,
                character: 5
            }
        })
    );

    // Server error response becomes a descriptive request error.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({"position": {"line": 8, "character": 0}}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("hover unavailable"), "{error}");
    assert!(error.contains("-32601"), "{error}");

    // A result of the wrong shape becomes a mapping error, not a panic.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({"position": {"line": 9, "character": 0}}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("hover result"), "{error}");

    // Completion parses both the item and its TextEdit.
    let receiver = harness
        .client
        .request(
            "textDocument/completion",
            json!({"position": {"line": 0, "character": 0}}),
            protocol::parse_completion_response,
        )
        .unwrap();
    let items = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "alpha");
    assert_eq!(items[0].kind, Some(3));
    assert_eq!(
        items[0].text_edit,
        Some(CompletionTextEdit::TextEdit(TextEdit {
            range: Range {
                start: Position {
                    line: 0,
                    character: 0
                },
                end: Position {
                    line: 0,
                    character: 1
                }
            },
            new_text: "alpha".to_owned()
        }))
    );

    // Definition: Location normalises into a LocationLink with both ranges.
    let receiver = harness
        .client
        .request(
            "textDocument/definition",
            json!({"position": {"line": 0, "character": 0}}),
            protocol::parse_definition_response,
        )
        .unwrap();
    let links = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target_uri, "file:///work/a.rs");
    assert_eq!(
        links[0].target_range,
        Range {
            start: Position {
                line: 3,
                character: 0
            },
            end: Position {
                line: 3,
                character: 4
            }
        }
    );
    assert_eq!(links[0].target_selection_range, links[0].target_range);

    // Formatting.
    let receiver = harness
        .client
        .request(
            "textDocument/formatting",
            json!({"options": {"tabSize": 4, "insertSpaces": true}}),
            protocol::parse_formatting_response,
        )
        .unwrap();
    let edits = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(
        edits,
        vec![TextEdit {
            range: Range::default(),
            new_text: "fmt\n".to_owned()
        }]
    );

    // The request params reached the server unchanged.
    let completion = harness
        .handle
        .message_with_method("textDocument/completion")
        .unwrap();
    assert_eq!(completion["params"]["position"]["line"], 0);
    let formatting = harness
        .handle
        .message_with_method("textDocument/formatting")
        .unwrap();
    assert_eq!(formatting["params"]["options"]["tabSize"], 4);
    assert_eq!(formatting["params"]["options"]["insertSpaces"], true);

    harness.client.shutdown();
}

#[test]
fn request_times_out_cleans_up_pending_and_the_server_keeps_working() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_behavior = Arc::clone(&calls);
    let mut harness = harness_with_timeout(
        FakeServerConfig::new().behavior(move |ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                let index = calls_for_behavior.fetch_add(1, Ordering::SeqCst);
                // The first request is never answered; the second is.
                if index > 0 {
                    ctx.reply(message, json!({"contents": "second"}));
                }
            }
        }),
        None,
        Duration::from_millis(80),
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
    assert!(harness.handle.wait_for_method("textDocument/hover", WAIT));
    let error = receiver
        .recv_timeout(Duration::from_secs(2))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("timed out after 80 ms"), "{error}");
    assert!(error.contains("textDocument/hover"), "{error}");
    assert!(
        lock(&harness.client.core.pending).is_empty(),
        "the timed-out request must be removed from the pending map"
    );

    // A late response for the abandoned id is ignored.
    let abandoned = request_id(&harness.handle, "textDocument/hover");
    harness.handle.send_message(json!({
        "jsonrpc": "2.0",
        "id": abandoned,
        "result": {"contents": "late"}
    }));

    // A later request is answered normally.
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
            text: "second".to_owned()
        }]
    );
    assert_eq!(harness.handle.count_method("textDocument/hover"), 2);
    harness.client.shutdown();
}

#[test]
fn content_modified_is_retried_until_success() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_behavior = Arc::clone(&calls);
    let mut harness = harness(
        FakeServerConfig::new().behavior(move |ctx, message| {
            if message.get("method").and_then(Value::as_str) != Some("textDocument/hover") {
                return;
            }
            let index = calls_for_behavior.fetch_add(1, Ordering::SeqCst);
            // The first two attempts observe a stale document view, the third
            // (after the backoff) succeeds.
            if index < 2 {
                ctx.reply_error(message, -32801, "content modified");
            } else {
                ctx.reply(message, json!({"contents": "settled"}));
            }
        }),
        None,
    );
    wait_ready(&harness);
    let started = Instant::now();
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({"position": {"line": 0, "character": 0}}),
            protocol::parse_hover_response,
        )
        .unwrap();
    let hover = receiver.recv_timeout(WAIT).unwrap().unwrap().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(
        hover.contents,
        vec![HoverContent {
            language: None,
            text: "settled".to_owned()
        }]
    );
    assert_eq!(
        harness.handle.count_method("textDocument/hover"),
        3,
        "the initial attempt plus two retries"
    );
    assert!(
        elapsed >= Duration::from_millis(80 + 120),
        "the retries should back off before resending: {elapsed:?}"
    );
    // Each retry is a fresh JSON-RPC request with a new id and the same params.
    let attempts: Vec<Value> = harness
        .handle
        .messages()
        .into_iter()
        .filter(|message| message["method"] == "textDocument/hover")
        .collect();
    assert_eq!(attempts.len(), 3);
    assert!(
        attempts[0]["id"] != attempts[1]["id"] && attempts[1]["id"] != attempts[2]["id"],
        "retries must use fresh ids: {:?}",
        attempts.iter().map(|a| a["id"].clone()).collect::<Vec<_>>()
    );
    for attempt in &attempts {
        assert_eq!(
            attempt["params"]["position"],
            json!({"line": 0, "character": 0})
        );
    }
    harness.client.shutdown();
}

#[test]
fn content_modified_stops_after_two_retries() {
    let mut harness = harness(
        FakeServerConfig::new().behavior(|ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                ctx.reply_error(message, -32801, "content modified");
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
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("content modified"), "{error}");
    assert!(error.contains("-32801"), "{error}");
    assert_eq!(
        harness.handle.count_method("textDocument/hover"),
        3,
        "initial attempt plus exactly two retries"
    );
    harness.client.shutdown();
}

#[test]
fn errors_other_than_content_modified_are_not_retried() {
    let mut harness = harness(
        FakeServerConfig::new().behavior(|ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                ctx.reply_error(message, -32601, "method not found");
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
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("method not found"), "{error}");
    assert_eq!(
        harness.handle.count_method("textDocument/hover"),
        1,
        "an ordinary RPC error is returned immediately"
    );
    harness.client.shutdown();
}

#[test]
fn content_modified_retry_stops_when_shutdown_begins() {
    let mut harness = harness(
        FakeServerConfig::new().behavior(|ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                ctx.reply_error(message, -32801, "content modified");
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
    assert!(harness.handle.wait_for_method("textDocument/hover", WAIT));
    // Shut down while the retry backoff is sleeping: the retry must not be sent.
    harness.client.shutdown();
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("connection closed"), "{error}");
    assert_eq!(
        harness.handle.count_method("textDocument/hover"),
        1,
        "no retry is sent after shutdown began"
    );
}
