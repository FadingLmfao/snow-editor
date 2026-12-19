//! Client tests: an in-memory fake server over real pipes and real framing, so
//! no process is spawned and no installed language server is needed.
//!
//! Split by concern: `handshake`, `documents`, `requests` (typed responses,
//! timeouts and `ContentModified` retries), `events`, `failure`, `shutdown` and
//! `helpers`. Shared fixtures live here.

mod documents;
mod events;
mod failure;
mod handshake;
mod helpers;
mod requests;
mod shutdown;

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::*;
use crate::lsp::lock;
use crate::lsp::protocol::ServerCapabilities;
use crate::lsp::service::{ServerShared, ServerState, ServerStatus};
use crate::lsp::test_support::*;

const WAIT: Duration = Duration::from_secs(5);
/// Time to wait when asserting that no update arrives.
const QUIET: Duration = Duration::from_millis(150);

struct Harness {
    client: Client,
    handle: FakeHandle,
    shared: Arc<Mutex<ServerShared>>,
    updates: Receiver<ClientUpdate>,
}

fn harness(config: FakeServerConfig, root: Option<PathBuf>) -> Harness {
    harness_with_timeout(config, root, Duration::from_secs(5))
}

fn harness_with_timeout(
    config: FakeServerConfig,
    root: Option<PathBuf>,
    request_timeout: Duration,
) -> Harness {
    let (connection, handle) = fake_server(config);
    let shared = Arc::new(Mutex::new(ServerShared {
        status: ServerStatus {
            language_id: "rust".to_owned(),
            label: "Rust".to_owned(),
            command: "fake-rust-server".to_owned(),
            state: ServerState::Starting,
            detail: "starting fake-rust-server".to_owned(),
        },
        capabilities: ServerCapabilities::default(),
        exited: false,
    }));
    let (updates_tx, updates_rx) = channel();
    let client = Client::start(ClientStart {
        connection,
        shared: Arc::clone(&shared),
        updates: updates_tx,
        language_id: "rust".to_owned(),
        generation: 7,
        root,
        request_timeout,
    });
    Harness {
        client,
        handle,
        shared,
        updates: updates_rx,
    }
}

fn wait_ready(harness: &Harness) {
    assert!(
        wait_until(WAIT, || lock(&harness.shared).status.state
            == ServerState::Ready),
        "server did not become ready; methods so far: {:?}",
        harness.handle.methods()
    );
}

fn next_update(harness: &Harness) -> ClientUpdate {
    harness
        .updates
        .recv_timeout(WAIT)
        .expect("expected a client update")
}

fn request_id(handle: &FakeHandle, method: &str) -> Value {
    handle
        .requests()
        .into_iter()
        .find(|request| request.get("method").and_then(Value::as_str) == Some(method))
        .unwrap_or_else(|| panic!("no request with method `{method}` was sent"))
        .get("id")
        .cloned()
        .expect("request has an id")
}
