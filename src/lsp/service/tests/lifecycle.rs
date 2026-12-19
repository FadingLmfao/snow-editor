//! Service lifecycle: lazy start, document sync, restart/update/shutdown, drop,
//! availability rebuild and failure stickiness.

use std::fs;

use serde_json::{Value, json};

use super::*;
use crate::lsp::client::ClientUpdate;
use crate::lsp::protocol::{Diagnostic, DiagnosticSeverity};

#[test]
fn open_starts_server_lazily_and_reaches_ready() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "fn main() {}\n");
    let mut service = workspace.service("rust", &command);

    // Nothing is spawned until a document opens; the override is listed as
    // installed-but-not-started.
    assert_eq!(workspace.spawn_count("rust"), 0);
    let statuses = service.statuses();
    let rust = status_for(&statuses, "rust").expect("rust override is listed");
    assert_eq!(rust.state, ServerState::Unavailable);
    assert_eq!(rust.command, command);
    assert!(
        rust.detail.contains("starts when a Rust file is opened"),
        "{}",
        rust.detail
    );
    assert!(service.status_for_path(&file).is_some());
    assert!(!service.is_ready(&file));
    assert!(service.diagnostics_for(&file).is_none());
    assert_eq!(
        service.position_encoding_for(&file),
        PositionEncoding::Utf16
    );

    service.open_document(&file, "fn main() {}\n".to_owned(), 1);
    assert_eq!(
        workspace.spawn_count("rust"),
        1,
        "opening starts one server"
    );
    let starting = service.status_for_path(&file).expect("slot status");
    assert_eq!(starting.state, ServerState::Starting);
    assert_eq!(starting.label, "Rust");
    assert_eq!(starting.command, command);
    assert!(starting.detail.contains("starting"), "{}", starting.detail);

    let events = pump_ready(&mut service, &file);
    assert!(
        events.is_empty(),
        "a clean start emits no events: {events:?}"
    );
    let handle = workspace.handle("rust");
    assert!(handle.wait_for_method("initialized", WAIT));
    assert!(service.is_ready(&file));
    let ready = service.status_for_path(&file).unwrap();
    assert_eq!(ready.state, ServerState::Ready);
    assert_eq!(ready.command, command);
    for feature in [
        LspFeature::Completion,
        LspFeature::Hover,
        LspFeature::Definition,
        LspFeature::Formatting,
    ] {
        assert!(service.supports(&file, feature), "{feature:?}");
    }
    assert_eq!(
        service.trigger_characters(&file),
        vec![".".to_owned(), ":".to_owned(), "(".to_owned()]
    );

    // The server was launched with the workspace root; initialize carried its URI.
    let canonical_root = canonical(&workspace.root);
    assert_eq!(
        workspace.launcher.roots(),
        vec![Some(canonical_root.clone())]
    );
    assert_eq!(workspace.launcher.configs()[0].command, command);
    let initialize = handle.message_with_method("initialize").unwrap();
    assert_eq!(
        initialize["params"]["rootUri"],
        uri::path_to_uri(&canonical_root)
    );

    // Unknown extensions never start a server or produce status rows.
    let notes = workspace.write("notes.txt", "hi");
    service.open_document(&notes, "hi".to_owned(), 1);
    assert_eq!(service.status_for_path(&notes), None);
    assert!(!service.is_ready(&notes));
    assert_eq!(workspace.spawn_count("rust"), 1);
    assert_eq!(
        service.position_encoding_for(&notes),
        PositionEncoding::Utf16
    );
    assert!(service.trigger_characters(&notes).is_empty());

    // Unopened/unknown paths are refused by every request API and ignored by
    // document notifications.
    assert!(service.request_hover(&notes, position(0, 0)).is_none());
    let other = workspace.write("other.rs", "fn other() {}");
    assert!(
        service.request_hover(&other, position(0, 0)).is_none(),
        "an unopened file is not sent to the server"
    );
    service.change_document(&notes, "changed".to_owned(), 2);
    service.save_document(&notes);
    service.close_document(&notes);
    service.close_document(Path::new("/definitely/not/open.rs"));
    assert!(service.poll_events().is_empty());

    service.shutdown();
    assert!(handle.wait_for_method("exit", WAIT));
}

#[test]
fn server_root_falls_back_to_the_file_parent_without_a_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let command = fake_command(dir.path(), "rust");
    let root = dir.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("main.rs");
    fs::write(&file, "x").unwrap();
    let launcher = FakeLauncher::new();
    launcher.route(&command, "rust", FakeServerConfig::new);
    let settings = settings_with_servers([("rust", server_config(&command, &[]))]);
    let mut service = LspService::with_test_launcher(settings, None, launcher.launcher());

    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);

    let expected_root = canonical(&file).parent().unwrap().to_path_buf();
    assert_eq!(launcher.roots(), vec![Some(expected_root.clone())]);
    let handle = launcher.last_handle("rust").unwrap();
    let initialize = handle.message_with_method("initialize").unwrap();
    assert_eq!(
        initialize["params"]["rootUri"],
        uri::path_to_uri(&expected_root)
    );
    assert_eq!(
        initialize["params"]["rootPath"],
        uri::strip_verbatim_path(&expected_root)
            .to_string_lossy()
            .into_owned()
    );
    service.shutdown();
}

#[test]
fn document_sync_is_mirrored_with_a_queued_open_while_starting() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", || {
        FakeServerConfig::new().silent_initialize()
    });
    let file = workspace.write("main.rs", "fn main() {}\n");
    let mut service = workspace.service("rust", &command);

    service.open_document(&file, "fn main() {}\n".to_owned(), 1);
    let handle = workspace.handle("rust");
    assert!(handle.wait_for_method("initialize", WAIT));
    assert!(!service.is_ready(&file));
    assert!(
        service.request_hover(&file, position(0, 3)).is_none(),
        "requests are refused while starting"
    );
    // Edits and saves before readiness fold into the queued didOpen.
    service.change_document(&file, "fn main() { 1 }\n".to_owned(), 2);
    service.save_document(&file);
    assert_eq!(handle.methods(), vec!["initialize".to_owned()]);

    // Release the initialize response from the test thread.
    handle.send_message(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {"capabilities": fake_capabilities()}
    }));
    pump_ready(&mut service, &file);
    assert!(handle.wait_for_method("textDocument/didOpen", WAIT));
    assert!(handle.wait_for_method("textDocument/didSave", WAIT));
    assert_eq!(
        handle.methods(),
        vec![
            "initialize".to_owned(),
            "initialized".to_owned(),
            "textDocument/didOpen".to_owned(),
            "textDocument/didSave".to_owned(),
        ]
    );
    let expected_uri = uri::path_to_uri(&canonical(&file));
    let opened = handle.message_with_method("textDocument/didOpen").unwrap();
    assert_eq!(opened["params"]["textDocument"]["uri"], expected_uri);
    assert_eq!(opened["params"]["textDocument"]["languageId"], "rust");
    assert_eq!(opened["params"]["textDocument"]["version"], 2);
    assert_eq!(
        opened["params"]["textDocument"]["text"],
        "fn main() { 1 }\n"
    );
    assert!(
        handle.message_with_method("textDocument/didSave").unwrap()["params"]
            .get("text")
            .is_none(),
        "didSave must not send text"
    );

    // After ready: change -> didChange (full text, no range), save -> didSave,
    // reopening an open document is a change rather than a second didOpen.
    service.change_document(&file, "fn main() { 2 }\n".to_owned(), 3);
    service.save_document(&file);
    service.open_document(&file, "fn main() { 3 }\n".to_owned(), 4);
    assert!(handle.wait_for_method_count("textDocument/didChange", 2, WAIT));
    let methods = handle.methods();
    assert_eq!(
        methods
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![
            "textDocument/didChange",
            "textDocument/didSave",
            "textDocument/didChange"
        ]
    );
    let changes: Vec<Value> = handle
        .messages()
        .into_iter()
        .filter(|message| message["method"] == "textDocument/didChange")
        .collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["params"]["textDocument"]["version"], 3);
    assert_eq!(
        changes[0]["params"]["contentChanges"][0]["text"],
        "fn main() { 2 }\n"
    );
    assert!(
        changes[0]["params"]["contentChanges"][0]
            .get("range")
            .is_none(),
        "the client sends full-text changes without a range"
    );
    assert_eq!(changes[1]["params"]["textDocument"]["version"], 4);
    assert_eq!(
        changes[1]["params"]["contentChanges"][0]["text"],
        "fn main() { 3 }\n"
    );
    assert_eq!(
        handle.count_method("textDocument/didOpen"),
        1,
        "reopening an open document is a change, not a second didOpen"
    );

    // Close sends didClose and stops tracking.
    service.close_document(&file);
    assert!(handle.wait_for_method("textDocument/didClose", WAIT));
    assert_eq!(
        handle.message_with_method("textDocument/didClose").unwrap()["params"]["textDocument"]["uri"],
        expected_uri
    );
    assert!(
        service.request_hover(&file, position(0, 0)).is_none(),
        "closed documents have no server requests"
    );
    service.change_document(&file, "ignored".to_owned(), 5);
    service.save_document(&file);
    assert_eq!(handle.count_method("textDocument/didChange"), 2);
    assert_eq!(handle.count_method("textDocument/didSave"), 2);

    service.shutdown();
    assert!(handle.wait_for_method("exit", WAIT));
}

#[test]
fn restart_shuts_down_clears_state_and_reopens_nothing() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");

    // Publish diagnostics so there is state to clear.
    publish_one(&handle, &file, "first", 1);
    let events = pump_until(&mut service, |service| {
        service.diagnostics_for(&file).is_some()
    });
    assert_eq!(
        events,
        vec![ServiceEvent::Diagnostics {
            path: canonical(&file)
        }]
    );
    assert_eq!(service.diagnostics_for(&file).unwrap().len(), 1);

    service.restart();
    assert!(
        handle.wait_for_method("exit", WAIT),
        "restart shuts the old server down gracefully"
    );
    assert_eq!(handle.count_method("shutdown"), 1);
    assert!(!service.is_ready(&file));
    assert!(service.diagnostics_for(&file).is_none());
    assert!(
        service.poll_events().is_empty(),
        "restart clears pending events"
    );
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    assert!(!service.is_ready(&file));
    assert_eq!(
        workspace.spawn_count("rust"),
        1,
        "restart reopens nothing by itself"
    );
    let statuses = service.statuses();
    let rust = status_for(&statuses, "rust").expect("catalog entry remains");
    assert_eq!(rust.state, ServerState::Unavailable);
    assert!(
        rust.detail.contains("starts when a Rust file is opened"),
        "{}",
        rust.detail
    );
    assert!(
        statuses.iter().all(|status| !matches!(
            status.state,
            ServerState::Failed | ServerState::Ready | ServerState::Starting
        )),
        "intentional teardown must not leave a Failed/active slot: {statuses:?}"
    );

    // The next open starts a fresh server (new generation).
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(workspace.spawn_count("rust"), 2);
    pump_ready(&mut service, &file);
    let second = workspace.handle("rust");
    assert!(second.wait_for_method("initialized", WAIT));
    assert!(service.is_ready(&file));

    // Updates queued for the previous generation are ignored.
    service
        .updates_tx
        .send(ClientUpdate::Diagnostics {
            language_id: "rust".to_owned(),
            generation: 0,
            path: canonical(&file),
            diagnostics: vec![Diagnostic {
                range: standard_range(),
                severity: Some(DiagnosticSeverity::Error),
                message: "stale".to_owned(),
                ..Diagnostic::default()
            }],
        })
        .unwrap();
    assert!(
        service.poll_events().is_empty(),
        "stale generation is ignored"
    );
    assert!(service.diagnostics_for(&file).is_none());
    // The new generation still publishes normally.
    publish_one(&second, &file, "fresh", 2);
    let events = pump_until(&mut service, |service| {
        service.diagnostics_for(&file).is_some()
    });
    assert_eq!(
        events,
        vec![ServiceEvent::Diagnostics {
            path: canonical(&file)
        }]
    );
    assert_eq!(service.diagnostics_for(&file).unwrap()[0].message, "fresh");

    service.shutdown();
    assert!(second.wait_for_method("exit", WAIT));
}

#[test]
fn update_settings_restarts_only_when_it_has_to() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    let root = workspace.root.clone();
    let base = service.settings.clone();

    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");

    // format_on_save alone: stored, nothing restarts.
    let mut settings = base.clone();
    settings.format_on_save = !base.format_on_save;
    service.update_settings(settings.clone(), Some(root.clone()));
    assert!(service.is_ready(&file), "format_on_save must not restart");
    assert_eq!(service.settings.format_on_save, settings.format_on_save);
    assert_eq!(workspace.spawn_count("rust"), 1);
    assert_eq!(handle.count_method("shutdown"), 0);
    // Identical settings: no restart either.
    service.update_settings(settings.clone(), Some(root.clone()));
    assert!(service.is_ready(&file));
    assert_eq!(workspace.spawn_count("rust"), 1);
    assert_eq!(handle.count_method("shutdown"), 0);

    // Changing the server config restarts and clears documents.
    let mut changed = settings.clone();
    changed
        .servers
        .insert("rust".to_owned(), server_config(&command, &["--changed"]));
    service.update_settings(changed.clone(), Some(root.clone()));
    assert!(
        handle.wait_for_method("exit", WAIT),
        "a server map change restarts the server"
    );
    assert!(!service.is_ready(&file));
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    assert_eq!(workspace.spawn_count("rust"), 1);
    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);
    assert_eq!(workspace.spawn_count("rust"), 2);
    assert_eq!(
        workspace.launcher.configs()[1].args,
        vec!["--changed".to_owned()]
    );

    // Changing the workspace root restarts and launches with the new root.
    let new_root = workspace.dir.path().join("workspace2");
    fs::create_dir_all(&new_root).unwrap();
    let moved = new_root.join("main.rs");
    fs::write(&moved, "x").unwrap();
    let second = workspace.handle("rust");
    service.update_settings(changed.clone(), Some(new_root.clone()));
    assert!(
        second.wait_for_method("exit", WAIT),
        "a workspace root change restarts the server"
    );
    service.open_document(&moved, "x".to_owned(), 1);
    pump_ready(&mut service, &moved);
    assert_eq!(workspace.spawn_count("rust"), 3);
    assert_eq!(
        workspace.launcher.roots().last(),
        Some(&Some(canonical(&new_root)))
    );

    // Disabling tears everything down, reports no statuses and starts nothing;
    // enabling again lets the next open start a fresh server.
    let third = workspace.handle("rust");
    let mut disabled = changed.clone();
    disabled.enabled = false;
    service.update_settings(disabled, Some(workspace.root.clone()));
    assert!(third.wait_for_method("exit", WAIT));
    assert!(
        service.statuses().is_empty(),
        "disabled LSP has no status rows"
    );
    assert!(service.request_hover(&moved, position(0, 0)).is_none());
    service.open_document(&moved, "x".to_owned(), 1);
    assert_eq!(
        workspace.spawn_count("rust"),
        3,
        "a disabled service starts nothing"
    );
    let mut enabled = changed;
    enabled.enabled = true;
    service.update_settings(enabled, Some(workspace.root.clone()));
    service.open_document(&moved, "x".to_owned(), 1);
    pump_ready(&mut service, &moved);
    assert_eq!(workspace.spawn_count("rust"), 4);
    service.shutdown();
    assert!(workspace.handle("rust").wait_for_method("exit", WAIT));
}

#[test]
fn shutdown_and_drop_stop_servers_without_reporting_a_failure() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");

    let mut events = service.poll_events();
    service.shutdown();
    events.extend(service.poll_events());
    assert!(handle.wait_for_method("shutdown", WAIT));
    assert!(handle.wait_for_method("exit", WAIT));
    assert_eq!(handle.count_method("shutdown"), 1);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, ServiceEvent::ServerExited { .. })),
        "intentional shutdown must not emit ServerExited: {events:?}"
    );
    assert!(service.poll_events().is_empty());
    assert!(!service.is_ready(&file));
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    assert!(
        service
            .statuses()
            .iter()
            .all(|status| status.state != ServerState::Failed),
        "shutdown must not leave a Failed status"
    );
    // Idempotent.
    service.shutdown();
    service.shutdown();

    // The service is reusable after shutdown: a later open starts a new server.
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(workspace.spawn_count("rust"), 2);
    pump_ready(&mut service, &file);
    let second = workspace.handle("rust");
    assert!(second.wait_for_method("initialized", WAIT));

    // Drop shuts the live server down gracefully.
    drop(service);
    assert!(second.wait_for_method("shutdown", WAIT));
    assert!(second.wait_for_method("exit", WAIT));
}

#[test]
fn restart_rebuilds_availability_after_a_server_is_installed() {
    let workspace = Workspace::new();
    let missing = workspace.dir.path().join("fake-rust-server");
    assert!(!missing.exists());
    let file = workspace.write("main.rs", "x");
    let missing_text = missing.to_string_lossy().into_owned();
    workspace.route(&missing_text, "rust", FakeServerConfig::new);
    let settings = workspace.settings_for("rust", &missing_text);
    let mut service = LspService::with_test_launcher(
        settings,
        Some(workspace.root.clone()),
        workspace.launcher.launcher(),
    );

    // The override command does not exist yet: opening records the document
    // and explains the missing server; nothing is launched.
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(workspace.spawn_count("rust"), 0);
    let statuses = service.statuses();
    let rust = status_for(&statuses, "rust").unwrap();
    assert_eq!(rust.state, ServerState::Unavailable);
    assert!(rust.detail.contains("was not found"), "{}", rust.detail);
    assert!(rust.detail.contains(&missing_text), "{}", rust.detail);
    assert!(service.request_hover(&file, position(0, 0)).is_none());

    // "Install" the server, then restart: the catalog is rebuilt and the next
    // open starts it.
    let command = workspace.command("rust");
    assert_eq!(command, missing_text);
    service.restart();
    assert!(service.diagnostics_for(&file).is_none());
    assert!(service.status_for_path(&file).is_some());
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(
        workspace.spawn_count("rust"),
        1,
        "restart re-resolves server executables"
    );
    pump_ready(&mut service, &file);
    assert!(service.is_ready(&file));
    service.close_document(&file);
    service.shutdown();
}

#[test]
fn statuses_name_tried_candidates_for_open_documents_without_a_server() {
    let workspace = Workspace::new();
    let file = workspace.write("notes.md", "# hi");
    let command = workspace.command("rust");
    let mut service = workspace.service("rust", &command);
    // Deterministically simulate a built-in language whose candidates are not
    // installed (the real lookup depends on this machine's PATH).
    service.availability.insert(
        "markdown".to_owned(),
        Availability::MissingBuiltin {
            tried: vec!["marksman".to_owned(), "markdown-ls".to_owned()],
        },
    );

    // With no open document the missing built-in is not listed at all.
    let before = service.statuses();
    assert!(status_for(&before, "markdown").is_none());

    service.open_document(&file, "# hi".to_owned(), 1);
    let status = service.status_for_path(&file).expect("Markdown status row");
    assert_eq!(status.label, "Markdown");
    assert_eq!(status.state, ServerState::Unavailable);
    assert_eq!(status.command, "marksman markdown-ls");
    assert_eq!(
        status.detail,
        "No language server for Markdown was found on PATH (tried marksman, markdown-ls); install one or configure lsp_servers.markdown in settings.json"
    );
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    assert_eq!(workspace.spawn_count("rust"), 0);
    assert_eq!(
        service.format_blocking(
            &file,
            FormattingOptions::default(),
            Duration::from_millis(50)
        ),
        Err(status.detail.clone())
    );
    service.shutdown();
}
