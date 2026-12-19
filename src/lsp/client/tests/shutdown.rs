//! Client shutdown and drop tests: graceful handshake, forced termination and
//! cleanup ordering.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::lsp::protocol;

#[test]
fn shutdown_sends_shutdown_then_exit_and_fails_outstanding_requests() {
    let mut harness = harness(FakeServerConfig::new(), None);
    wait_ready(&harness);
    // A request the server never answers must be failed by shutdown.
    let receiver = harness
        .client
        .request(
            "textDocument/hover",
            json!({}),
            protocol::parse_hover_response,
        )
        .unwrap();
    assert!(harness.handle.wait_for_method("textDocument/hover", WAIT));

    let started = Instant::now();
    harness.client.shutdown();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "shutdown took {elapsed:?}"
    );

    let methods = harness.handle.methods();
    let shutdown_index = methods
        .iter()
        .position(|method| method == "shutdown")
        .expect("shutdown request sent");
    let exit_index = methods
        .iter()
        .position(|method| method == "exit")
        .expect("exit notification sent");
    assert!(shutdown_index < exit_index, "{methods:?}");
    let shutdown = harness.handle.message_with_method("shutdown").unwrap();
    assert!(shutdown["id"].is_i64(), "{shutdown}");
    assert!(
        harness
            .handle
            .wait_until(WAIT, |_| harness.handle.is_exited()),
        "fake server exits after `exit`"
    );
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(
        error.contains("connection closed") || error.contains("shutting down"),
        "{error}"
    );
    // After shutdown requests are refused and shutdown is idempotent.
    assert!(
        harness
            .client
            .request::<Value, _>("textDocument/hover", json!({}), |_| Ok(Value::Null))
            .is_none()
    );
    harness.client.shutdown();
}

#[test]
fn shutdown_while_starting_does_not_hang_or_send_shutdown() {
    let mut harness = harness(FakeServerConfig::new().silent_initialize(), None);
    assert!(harness.handle.wait_for_method("initialize", WAIT));
    harness
        .client
        .did_open(
            "file:///a.rs".to_owned(),
            "rust".to_owned(),
            "x".to_owned(),
            1,
        )
        .unwrap();

    let started = Instant::now();
    harness.client.shutdown();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "shutdown while starting took {elapsed:?}"
    );
    assert_eq!(
        harness.handle.methods(),
        vec!["initialize".to_owned()],
        "no shutdown handshake is attempted before initialize completed"
    );
    assert!(
        harness
            .client
            .request::<Value, _>("textDocument/hover", json!({}), |_| Ok(Value::Null))
            .is_none()
    );
}

#[test]
fn shutdown_terminates_a_server_that_ignores_shutdown() {
    let mut harness = harness(
        FakeServerConfig::new().manual_shutdown().linger_on_close(),
        None,
    );
    wait_ready(&harness);
    let started = Instant::now();
    harness.client.shutdown();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(700),
        "shutdown should give the server its grace period first: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "shutdown must be bounded: {elapsed:?}"
    );
    let methods = harness.handle.methods();
    assert!(methods.contains(&"shutdown".to_owned()), "{methods:?}");
    assert!(methods.contains(&"exit".to_owned()), "{methods:?}");
    assert!(
        harness.handle.wait_terminated(Duration::from_secs(2)),
        "the client must terminate a server that ignores shutdown"
    );
    assert!(
        harness
            .client
            .request::<Value, _>("textDocument/hover", json!({}), |_| Ok(Value::Null))
            .is_none()
    );
}

#[test]
fn dropping_the_client_without_shutdown_terminates_the_process() {
    let harness = harness(FakeServerConfig::new().linger_on_close(), None);
    wait_ready(&harness);
    drop(harness.client);
    assert!(
        harness.handle.wait_terminated(WAIT),
        "drop must terminate the server process tree"
    );
    // The fake server lingers holding its output pipe; dropping the handle
    // closes it so the detached reader can finish.
    drop(harness.handle);
}
