//! Service tests: a real [`LspService`] wired to in-process fake servers via
//! the injectable launcher, over placeholder override commands in temporary
//! directories. No installed language server and no real process is used; the
//! platform process path is covered by `crate::process` and `crate::tasks`
//! tests.

mod diagnostics;
mod features;
mod lifecycle;
mod statuses;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::lsp::jsonrpc;
use crate::lsp::protocol::Range;
use crate::lsp::test_support::*;
use crate::lsp::uri;

const WAIT: Duration = Duration::from_secs(5);

/// Temporary workspace directory plus a fake launcher and helper builders.
struct Workspace {
    dir: tempfile::TempDir,
    root: PathBuf,
    launcher: FakeLauncher,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        fs::create_dir_all(&root).unwrap();
        Self {
            dir,
            root,
            launcher: FakeLauncher::new(),
        }
    }

    /// Create the placeholder executable for `language_id` and return its path.
    fn command(&self, language_id: &str) -> String {
        fake_command(self.dir.path(), language_id)
    }

    fn route<F>(&self, command: &str, tag: &str, factory: F)
    where
        F: Fn() -> FakeServerConfig + Send + 'static,
    {
        self.launcher.route(command, tag, factory);
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Create a workspace file and return its path.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.file(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn settings_for(&self, language_id: &'static str, command: &str) -> LspSettings {
        settings_with_servers([(language_id, server_config(command, &[]))])
    }

    /// Service for one override language with the workspace root set.
    fn service(&self, language_id: &'static str, command: &str) -> LspService {
        LspService::with_test_launcher(
            self.settings_for(language_id, command),
            Some(self.root.clone()),
            self.launcher.launcher(),
        )
    }

    /// Most recently launched fake server under `tag`.
    fn handle(&self, tag: &str) -> FakeHandle {
        self.launcher
            .last_handle(tag)
            .unwrap_or_else(|| panic!("no fake server launched for tag `{tag}`"))
    }

    fn spawn_count(&self, tag: &str) -> usize {
        self.launcher.spawn_count(tag)
    }
}

/// Canonical document key for `path` (matches the service's identity).
fn canonical(path: &Path) -> PathBuf {
    uri::canonical_path(path)
}

/// One request position.
fn position(line: u32, character: u32) -> Position {
    Position { line, character }
}

fn status_for<'a>(statuses: &'a [ServerStatus], language_id: &str) -> Option<&'a ServerStatus> {
    statuses
        .iter()
        .find(|status| status.language_id == language_id)
}

/// Poll the service, collecting events, until `predicate` holds.
fn pump_events_until(
    service: &mut LspService,
    mut predicate: impl FnMut(&mut LspService, &[ServiceEvent]) -> bool,
) -> Vec<ServiceEvent> {
    let mut events = Vec::new();
    let reached = wait_until(WAIT, || {
        events.extend(service.poll_events());
        predicate(service, &events)
    });
    assert!(
        reached,
        "condition not reached; events: {events:?}; statuses: {:?}",
        service.statuses()
    );
    events.extend(service.poll_events());
    events
}

/// Poll the service, collecting events, until `predicate` holds.
fn pump_until(
    service: &mut LspService,
    mut predicate: impl FnMut(&mut LspService) -> bool,
) -> Vec<ServiceEvent> {
    pump_events_until(service, |service, _| predicate(service))
}

/// Poll until the server for `path` is ready.
fn pump_ready(service: &mut LspService, path: &Path) -> Vec<ServiceEvent> {
    pump_until(service, |service| service.is_ready(path))
}

/// Send a `textDocument/publishDiagnostics` notification from the test side of
/// the fake server.
fn publish(handle: &FakeHandle, path: &Path, diagnostics: Value) {
    handle.send_message(jsonrpc::notification(
        "textDocument/publishDiagnostics",
        json!({"uri": uri::path_to_uri(&canonical(path)), "diagnostics": diagnostics}),
    ));
}

/// Publish a single diagnostic with the standard range for `path`.
fn publish_one(handle: &FakeHandle, path: &Path, message: &str, severity: u32) {
    publish(
        handle,
        path,
        json!([{
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
            "severity": severity,
            "source": "test-ls",
            "message": message
        }]),
    );
}

/// A JSON `Range` with the standard one-character span used in tests.
fn standard_range() -> Range {
    Range {
        start: position(0, 0),
        end: position(0, 1),
    }
}
