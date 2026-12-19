//! Service failure and status tests: crash handling, availability rows and
//! the disabled state.

use std::time::Duration;

use serde_json::{Value, json};

use super::*;

#[test]
fn crash_marks_failed_clears_diagnostics_and_blocks_auto_restart() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    let file = workspace.write("main.rs", "x");
    let other = workspace.write("other.rs", "x");
    let file_uri = uri::path_to_uri(&canonical(&file));
    let uri_for_publish = file_uri.clone();
    workspace.route(&command, "rust", move || {
        let publish_uri = uri_for_publish.clone();
        FakeServerConfig::new()
            .with_stderr()
            .behavior(move |ctx, message| {
                match message.get("method").and_then(Value::as_str) {
                    Some("initialized") => {
                        ctx.notify(
                            "textDocument/publishDiagnostics",
                            json!({
                                "uri": publish_uri,
                                "diagnostics": [{
                                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                                    "severity": 1,
                                    "message": "boom"
                                }]
                            }),
                        );
                    }
                    Some("textDocument/hover") => {
                        ctx.write_stderr("thread 'main' panicked at src/main.rs:1\n");
                        ctx.exit(Some(101));
                    }
                    _ => {}
                }
            })
    });
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    pump_until(&mut service, |service| {
        service.is_ready(&file) && service.diagnostics_for(&file).is_some()
    });

    // A request the server abandons by crashing.
    let receiver = service
        .request_hover(&file, position(0, 0))
        .expect("hover request was sent");

    let events = pump_events_until(&mut service, |service, events| {
        service
            .status_for_path(&file)
            .is_some_and(|status| status.state == ServerState::Failed)
            && events
                .iter()
                .any(|event| matches!(event, ServiceEvent::ServerExited { .. }))
    });
    assert_eq!(
        events.len(),
        2,
        "expected the diagnostics clear then the exit: {events:?}"
    );
    match &events[0] {
        ServiceEvent::Diagnostics { path } => assert_eq!(*path, canonical(&file)),
        other => panic!("expected diagnostics clear, got {other:?}"),
    }
    let detail = match &events[1] {
        ServiceEvent::ServerExited {
            language_id,
            detail,
        } => {
            assert_eq!(language_id, "rust");
            detail.clone()
        }
        other => panic!("expected ServerExited, got {other:?}"),
    };
    assert!(detail.contains("exited with code 101"), "{detail}");
    assert!(detail.contains("panicked at src/main.rs:1"), "{detail}");
    let error = receiver.recv_timeout(WAIT).unwrap().unwrap_err();
    assert!(error.contains("exited with code 101"), "{error}");

    // Failed state is visible and blocks every feature; diagnostics were cleared.
    assert!(service.diagnostics_for(&file).is_none());
    assert!(!service.is_ready(&file));
    assert!(!service.supports(&file, LspFeature::Hover));
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    let format_error = service
        .format_blocking(
            &file,
            FormattingOptions::default(),
            Duration::from_millis(100),
        )
        .unwrap_err();
    assert!(
        format_error.contains("Rust language server failed"),
        "{format_error}"
    );
    assert!(
        format_error.contains("exited with code 101"),
        "{format_error}"
    );
    let status = service.status_for_path(&file).unwrap();
    assert_eq!(status.state, ServerState::Failed);
    assert_eq!(status.detail, detail);
    assert_eq!(status.command, command);
    assert_eq!(workspace.spawn_count("rust"), 1, "no automatic restart");

    // Opening another Rust file while the slot is Failed does not respawn it.
    service.open_document(&other, "x".to_owned(), 1);
    assert_eq!(
        workspace.spawn_count("rust"),
        1,
        "a failed server is not auto-restarted on open"
    );
    assert!(service.request_hover(&other, position(0, 0)).is_none());
    assert_eq!(
        service.status_for_path(&other).unwrap().state,
        ServerState::Failed
    );
    service.save_document(&other);
    service.close_document(&other);
    assert!(
        service.poll_events().is_empty(),
        "no spurious events after a crash"
    );

    // `restart` is the explicit way back: the next open starts a fresh server.
    service.restart();
    assert!(service.diagnostics_for(&file).is_none());
    assert_eq!(workspace.spawn_count("rust"), 1);
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(workspace.spawn_count("rust"), 2);
    pump_ready(&mut service, &file);
    assert!(service.is_ready(&file));
    service.shutdown();
    assert!(workspace.handle("rust").wait_for_method("exit", WAIT));
}

#[test]
fn statuses_cover_overrides_open_documents_and_are_sorted() {
    let workspace = Workspace::new();
    let rust_command = workspace.command("rust");
    let python_command = workspace.command("python");
    let missing_go = workspace.dir.path().join("snow-missing-gopls");
    let unknown = workspace.command("elixir");
    workspace.route(&rust_command, "rust", FakeServerConfig::new);
    workspace.route(&python_command, "python", FakeServerConfig::new);
    let settings = settings_with_servers([
        ("rust", server_config(&rust_command, &[])),
        ("python", server_config(&python_command, &[])),
        ("go", server_config(&missing_go.to_string_lossy(), &[])),
        ("lua", server_config("   ", &[])),
        ("elixir", server_config(&unknown, &[])),
    ]);
    let mut service = LspService::with_test_launcher(
        settings,
        Some(workspace.root.clone()),
        workspace.launcher.launcher(),
    );

    // Before any open: overrides are listed; uninstalled built-ins without an
    // open document and no-built-in languages are not.
    let statuses = service.statuses();
    assert_eq!(
        statuses
            .iter()
            .filter(|status| status.language_id == "rust")
            .count(),
        1,
        "status rows are deduplicated by language"
    );
    let rust = status_for(&statuses, "rust").unwrap();
    assert_eq!(rust.state, ServerState::Unavailable);
    assert_eq!(rust.command, rust_command);
    assert!(
        rust.detail.contains("starts when a Rust file is opened"),
        "{}",
        rust.detail
    );
    let python = status_for(&statuses, "python").unwrap();
    assert_eq!(python.state, ServerState::Unavailable);
    assert!(
        python
            .detail
            .contains("starts when a Python file is opened"),
        "{}",
        python.detail
    );
    let go = status_for(&statuses, "go").unwrap();
    assert_eq!(go.state, ServerState::Unavailable);
    assert_eq!(go.command, missing_go.to_string_lossy().into_owned());
    assert!(
        go.detail
            .contains("Configured language server for Go was not found"),
        "{}",
        go.detail
    );
    assert!(go.detail.contains("lsp_servers.go"), "{}", go.detail);
    let lua = status_for(&statuses, "lua").unwrap();
    assert_eq!(lua.command, "");
    assert!(
        lua.detail.contains("disabled by lsp_servers.lua"),
        "{}",
        lua.detail
    );
    let elixir = status_for(&statuses, "elixir").unwrap();
    assert_eq!(elixir.label, "elixir");
    assert!(
        elixir.detail.contains("Unknown language id `elixir`"),
        "{}",
        elixir.detail
    );
    for absent in ["java", "csharp", "kotlin", "swift", "zig"] {
        assert!(
            status_for(&statuses, absent).is_none(),
            "{absent} has no server and no open document"
        );
    }
    // Sorted by label, then language id.
    let keys: Vec<(&str, &str)> = statuses
        .iter()
        .map(|status| (status.label.as_str(), status.language_id.as_str()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
    assert!(
        statuses.iter().all(|status| !status.label.is_empty()),
        "every row carries a label: {statuses:?}"
    );

    // Opening a Rust file starts its server; the status row becomes Ready.
    let main = workspace.write("main.rs", "x");
    service.open_document(&main, "x".to_owned(), 1);
    pump_ready(&mut service, &main);
    let rust = service.status_for_path(&main).unwrap();
    assert_eq!(rust.state, ServerState::Ready);
    assert_eq!(rust.label, "Rust");
    assert_eq!(rust.command, rust_command);
    assert_eq!(workspace.spawn_count("rust"), 1);

    // Opening a Python file starts a second, independent server.
    let script = workspace.write("app.py", "print(1)");
    service.open_document(&script, "print(1)".to_owned(), 1);
    pump_ready(&mut service, &script);
    assert_eq!(workspace.spawn_count("python"), 1);
    assert_eq!(workspace.spawn_count("rust"), 1);
    assert_eq!(
        service.status_for_path(&script).unwrap().state,
        ServerState::Ready
    );

    // A no-built-in language with an open document gets an explanatory row and
    // never spawns anything.
    let java = workspace.write("Main.java", "class Main {}");
    service.open_document(&java, "class Main {}".to_owned(), 1);
    let java_status = service.status_for_path(&java).expect("Java row");
    assert_eq!(java_status.label, "Java");
    assert_eq!(java_status.state, ServerState::Unavailable);
    assert_eq!(
        java_status.detail,
        "No language server is available for Java; configure lsp_servers.java in settings.json"
    );
    assert!(!service.is_ready(&java));
    assert!(service.request_completion(&java, position(0, 0)).is_none());

    // Go (missing override) and Lua (disabled override) rows explain why no
    // server started, and nothing was spawned for them.
    for (name, language, needle) in [
        ("main.go", "go", "was not found"),
        ("init.lua", "lua", "disabled by lsp_servers.lua"),
    ] {
        let path = workspace.write(name, "x");
        service.open_document(&path, "x".to_owned(), 1);
        let status = service
            .status_for_path(&path)
            .unwrap_or_else(|| panic!("{language} row"));
        assert_eq!(status.state, ServerState::Unavailable, "{language}");
        assert!(
            status.detail.contains(needle),
            "{language}: {}",
            status.detail
        );
    }

    // Still deduplicated and sorted after opens; the unknown override never
    // starts a server.
    let statuses = service.statuses();
    let language_ids: Vec<&str> = statuses
        .iter()
        .map(|status| status.language_id.as_str())
        .collect();
    let mut unique = language_ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        language_ids.len(),
        unique.len(),
        "duplicate status rows: {language_ids:?}"
    );
    let labels: Vec<&str> = statuses
        .iter()
        .map(|status| status.label.as_str())
        .collect();
    let mut sorted_labels = labels.clone();
    sorted_labels.sort_unstable();
    assert_eq!(labels, sorted_labels);
    assert_eq!(workspace.launcher.spawn_count("elixir"), 0);
    assert_eq!(workspace.launcher.spawn_count("go"), 0);
    assert_eq!(workspace.launcher.spawn_count("lua"), 0);
    service.shutdown();
}

#[test]
fn disabled_service_has_no_statuses_servers_or_requests() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "x");
    let mut settings = workspace.settings_for("rust", &command);
    settings.enabled = false;
    let mut service = LspService::with_test_launcher(
        settings,
        Some(workspace.root.clone()),
        workspace.launcher.launcher(),
    );
    assert!(service.statuses().is_empty());
    assert!(service.status_for_path(&file).is_none());
    service.open_document(&file, "x".to_owned(), 1);
    assert_eq!(workspace.spawn_count("rust"), 0);
    assert!(
        service.statuses().is_empty(),
        "disabled LSP reports nothing"
    );
    assert!(!service.is_ready(&file));
    assert!(service.request_hover(&file, position(0, 0)).is_none());
    assert!(service.diagnostics_for(&file).is_none());
    assert_eq!(
        service.position_encoding_for(&file),
        PositionEncoding::Utf16
    );
    assert!(service.trigger_characters(&file).is_empty());
    assert!(service.poll_events().is_empty());
    assert!(
        service
            .format_blocking(
                &file,
                FormattingOptions::default(),
                Duration::from_millis(50)
            )
            .is_err()
    );
    service.shutdown();
}
