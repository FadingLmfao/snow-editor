//! Client document-sync tests: queued notifications, flush ordering and full-text changes.

use serde_json::{Value, json};

use super::*;

#[test]
fn document_notifications_queue_until_initialized_and_flush_in_order() {
    let mut harness = harness(FakeServerConfig::new().silent_initialize(), None);
    assert!(harness.handle.wait_for_method("initialize", WAIT));

    let a = "file:///work/a.rs".to_owned();
    let b = "file:///work/b.rs".to_owned();
    let c = "file:///work/c.rs".to_owned();
    harness
        .client
        .did_open(a.clone(), "rust".to_owned(), "fn a() {}".to_owned(), 1)
        .unwrap();
    // A change and a save before the server is ready fold into the queued open.
    harness
        .client
        .did_change(a.clone(), "rust".to_owned(), "fn a() { 1 }".to_owned(), 2)
        .unwrap();
    harness.client.did_save(a.clone()).unwrap();
    // An open followed by a close before readiness disappears without a trace.
    harness
        .client
        .did_open(b.clone(), "rust".to_owned(), "b".to_owned(), 1)
        .unwrap();
    harness.client.did_close(b.clone()).unwrap();
    harness
        .client
        .did_open(c.clone(), "rust".to_owned(), "c".to_owned(), 1)
        .unwrap();
    harness.client.did_save(c.clone()).unwrap();

    // Not ready yet: only `initialize` has been sent and requests are refused.
    assert!(
        harness
            .client
            .request::<Value, _>("textDocument/hover", json!({}), |_| Ok(Value::Null))
            .is_none()
    );
    assert_eq!(
        harness.handle.methods(),
        vec!["initialize".to_owned()],
        "document notifications must wait for the handshake"
    );
    assert_eq!(lock(&harness.shared).status.state, ServerState::Starting);

    // Release the initialize response from the test thread.
    harness.handle.send_message(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {"capabilities": fake_capabilities()}
    }));
    wait_ready(&harness);
    assert!(
        harness
            .handle
            .wait_for_method_count("textDocument/didSave", 2, WAIT)
    );
    assert_eq!(
        harness.handle.methods(),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "textDocument/didOpen".to_owned(),
            "textDocument/didSave".to_owned(),
            "textDocument/didOpen".to_owned(),
            "textDocument/didSave".to_owned(),
        ],
        "queued opens/saves must flush after initialized, in open order"
    );
    let messages = harness.handle.messages();
    let opens: Vec<&Value> = messages
        .iter()
        .filter(|message| message["method"] == "textDocument/didOpen")
        .collect();
    assert_eq!(opens.len(), 2);
    assert_eq!(opens[0]["params"]["textDocument"]["uri"], a);
    assert_eq!(opens[0]["params"]["textDocument"]["languageId"], "rust");
    assert_eq!(opens[0]["params"]["textDocument"]["version"], 2);
    assert_eq!(
        opens[0]["params"]["textDocument"]["text"], "fn a() { 1 }",
        "the queued didOpen must carry the latest text/version"
    );
    assert_eq!(opens[1]["params"]["textDocument"]["uri"], c);
    let saves: Vec<&Value> = messages
        .iter()
        .filter(|message| message["method"] == "textDocument/didSave")
        .collect();
    assert_eq!(saves[0]["params"]["textDocument"]["uri"], a);
    assert_eq!(saves[1]["params"]["textDocument"]["uri"], c);
    assert!(
        saves[0]["params"].get("text").is_none(),
        "didSave must not send text"
    );
    assert!(
        !messages
            .iter()
            .any(|message| message.to_string().contains("b.rs")),
        "a document closed before readiness must never be opened"
    );

    // After ready, notifications go out immediately and keep their order.
    harness
        .client
        .did_change(c.clone(), "rust".to_owned(), "fn c() {}".to_owned(), 2)
        .unwrap();
    harness.client.did_save(c.clone()).unwrap();
    harness.client.did_close(c.clone()).unwrap();
    assert!(
        harness
            .handle
            .wait_for_method("textDocument/didClose", WAIT)
    );
    let messages = harness.handle.messages();
    let tail: Vec<&str> = messages
        .iter()
        .rev()
        .take(3)
        .rev()
        .map(|message| message["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        tail,
        vec![
            "textDocument/didChange",
            "textDocument/didSave",
            "textDocument/didClose"
        ]
    );
    let change = messages
        .iter()
        .rev()
        .find(|message| message["method"] == "textDocument/didChange")
        .unwrap();
    assert_eq!(change["params"]["textDocument"]["uri"], c);
    assert_eq!(change["params"]["textDocument"]["version"], 2);
    let changes = change["params"]["contentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["text"], "fn c() {}");
    assert!(
        changes[0].get("range").is_none(),
        "the client sends full-text changes without a range"
    );

    harness.client.shutdown();
    assert!(harness.handle.wait_for_method("exit", WAIT));
}

#[test]
fn reopening_an_open_document_is_treated_as_a_change() {
    let mut harness = harness(FakeServerConfig::new(), None);
    wait_ready(&harness);
    let uri = "file:///work/a.rs".to_owned();
    harness
        .client
        .did_open(uri.clone(), "rust".to_owned(), "v1".to_owned(), 1)
        .unwrap();
    harness
        .client
        .did_change(uri.clone(), "rust".to_owned(), "v2".to_owned(), 2)
        .unwrap();
    assert!(
        harness
            .handle
            .wait_for_method("textDocument/didChange", WAIT)
    );
    // A stray change for an unknown URI while ready is still delivered as a
    // full-text change (the service tracks opens; the client stays transparent).
    harness
        .client
        .did_change(
            "file:///work/other.rs".to_owned(),
            "rust".to_owned(),
            "x".to_owned(),
            1,
        )
        .unwrap();
    assert!(
        harness
            .handle
            .wait_for_method_count("textDocument/didChange", 2, WAIT)
    );
    harness.client.shutdown();
}
