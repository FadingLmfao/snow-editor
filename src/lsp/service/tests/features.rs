//! Service feature tests: typed requests, capability gates and formatting.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::lsp::protocol::{CompletionTextEdit, HoverContent, InsertReplaceEdit};

#[test]
fn requests_round_trip_through_the_service() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", || {
        FakeServerConfig::new().behavior(|ctx, message| {
            let Some(method) = message.get("method").and_then(Value::as_str) else {
                return;
            };
            match method {
                "textDocument/completion" => ctx.reply(
                    message,
                    json!({
                        "isIncomplete": false,
                        "items": [
                            {
                                "label": "alpha",
                                "kind": 3,
                                "detail": "fn alpha",
                                "textEdit": {
                                    "insert": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 3}},
                                    "replace": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}},
                                    "newText": "alpha"
                                }
                            },
                            {"label": "beta", "insertText": "beta", "insertTextFormat": 2, "preselect": true}
                        ]
                    }),
                ),
                "textDocument/hover" => ctx.reply(
                    message,
                    json!({
                        "contents": {"kind": "markdown", "value": "**hover**"},
                        "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 6}}
                    }),
                ),
                "textDocument/definition" => ctx.reply(
                    message,
                    json!([{
                        "targetUri": "file:///work/lib.rs",
                        "targetRange": {"start": {"line": 5, "character": 0}, "end": {"line": 7, "character": 1}},
                        "targetSelectionRange": {"start": {"line": 5, "character": 4}, "end": {"line": 5, "character": 9}}
                    }]),
                ),
                "textDocument/formatting" => ctx.reply(
                    message,
                    json!([{
                        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 0}},
                        "newText": "fn main() {}\n"
                    }]),
                ),
                _ => {}
            }
        })
    });
    let file = workspace.write("main.rs", "fna");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "fna".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");
    let expected_uri = uri::path_to_uri(&canonical(&file));

    // Completion: InsertReplaceEdit, preselect, insertTextFormat, server order.
    let receiver = service
        .request_completion(&file, position(1, 3))
        .expect("completion is available");
    let items = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].label, "alpha");
    assert_eq!(items[0].kind, Some(3));
    assert_eq!(items[0].detail.as_deref(), Some("fn alpha"));
    assert_eq!(
        items[0].text_edit,
        Some(CompletionTextEdit::InsertReplace(InsertReplaceEdit {
            insert: Range {
                start: position(1, 3),
                end: position(1, 3),
            },
            replace: Range {
                start: position(1, 0),
                end: position(1, 3),
            },
            new_text: "alpha".to_owned(),
        }))
    );
    assert_eq!(items[1].label, "beta");
    assert!(items[1].preselect);
    assert_eq!(items[1].insert_text_format, Some(2));
    let completion = handle
        .message_with_method("textDocument/completion")
        .unwrap();
    assert_eq!(completion["params"]["textDocument"]["uri"], expected_uri);
    assert_eq!(
        completion["params"]["position"],
        json!({"line": 1, "character": 3})
    );
    assert_eq!(completion["params"]["context"]["triggerKind"], 1);

    // Hover.
    let receiver = service
        .request_hover(&file, position(1, 2))
        .expect("hover is available");
    let hover = receiver
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap()
        .expect("hover");
    assert_eq!(
        hover.contents,
        vec![HoverContent {
            language: None,
            text: "**hover**".to_owned()
        }]
    );
    assert_eq!(
        hover.range,
        Some(Range {
            start: position(1, 2),
            end: position(1, 6)
        })
    );
    let hover_request = handle.message_with_method("textDocument/hover").unwrap();
    assert_eq!(hover_request["params"]["textDocument"]["uri"], expected_uri);
    assert_eq!(
        hover_request["params"]["position"],
        json!({"line": 1, "character": 2})
    );

    // Definition (LocationLink[]).
    let receiver = service
        .request_definition(&file, position(0, 0))
        .expect("definition is available");
    let links = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(
        links,
        vec![LocationLink {
            target_uri: "file:///work/lib.rs".to_owned(),
            target_range: Range {
                start: position(5, 0),
                end: position(7, 1)
            },
            target_selection_range: Range {
                start: position(5, 4),
                end: position(5, 9)
            }
        }]
    );

    // Formatting through the async receiver and through `format_blocking`.
    let options = FormattingOptions {
        tab_size: 4,
        insert_spaces: true,
    };
    let receiver = service
        .request_formatting(&file, options)
        .expect("formatting is available");
    let edits = receiver.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(
        edits,
        vec![TextEdit {
            range: Range {
                start: position(0, 0),
                end: position(2, 0)
            },
            new_text: "fn main() {}\n".to_owned()
        }]
    );
    let formatting = handle
        .message_with_method("textDocument/formatting")
        .unwrap();
    assert_eq!(
        formatting["params"]["options"],
        json!({"tabSize": 4, "insertSpaces": true})
    );
    let blocking = service
        .format_blocking(&file, options, Duration::from_millis(500))
        .expect("format_blocking succeeds");
    assert_eq!(blocking.len(), 1);
    assert_eq!(blocking[0].new_text, "fn main() {}\n");
    assert_eq!(handle.count_method("textDocument/formatting"), 2);

    // Requests for a file that is not open are refused without hitting the
    // server.
    let other = workspace.write("other.rs", "fn other() {}");
    assert!(service.request_hover(&other, position(0, 0)).is_none());
    assert!(service.request_completion(&other, position(0, 0)).is_none());
    assert!(service.request_definition(&other, position(0, 0)).is_none());
    assert!(service.request_formatting(&other, options).is_none());
    assert_eq!(handle.count_method("textDocument/hover"), 1);

    service.shutdown();
    assert!(handle.wait_for_method("exit", WAIT));
}

#[test]
fn capability_gates_refuse_unsupported_features() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", || {
        FakeServerConfig::new()
            .capabilities(json!({
                "hoverProvider": true,
                "positionEncoding": "utf-32"
            }))
            .behavior(|ctx, message| {
                if message.get("method").and_then(Value::as_str) == Some("textDocument/hover") {
                    ctx.reply(message, json!({"contents": "hi"}));
                }
            })
    });
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);

    assert!(service.supports(&file, LspFeature::Hover));
    assert!(!service.supports(&file, LspFeature::Completion));
    assert!(!service.supports(&file, LspFeature::Definition));
    assert!(!service.supports(&file, LspFeature::Formatting));
    assert_eq!(
        service.position_encoding_for(&file),
        PositionEncoding::Utf32
    );
    assert!(service.trigger_characters(&file).is_empty());

    assert!(service.request_completion(&file, position(0, 0)).is_none());
    assert!(service.request_definition(&file, position(0, 0)).is_none());
    assert!(
        service
            .request_formatting(&file, FormattingOptions::default())
            .is_none()
    );
    let error = service
        .format_blocking(
            &file,
            FormattingOptions::default(),
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert_eq!(error, "Rust language server does not support formatting");

    let receiver = service
        .request_hover(&file, position(0, 0))
        .expect("hover is supported");
    let hover = receiver.recv_timeout(WAIT).unwrap().unwrap().unwrap();
    assert_eq!(
        hover.contents,
        vec![HoverContent {
            language: None,
            text: "hi".to_owned()
        }]
    );
    service.shutdown();
}

#[test]
fn format_blocking_reports_timeouts_starting_state_and_missing_servers() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    // The server answers the handshake but never answers formatting.
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");

    let started = Instant::now();
    let error = service
        .format_blocking(
            &file,
            FormattingOptions {
                tab_size: 2,
                insert_spaces: false,
            },
            Duration::from_millis(120),
        )
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(error, "Formatting timed out after 120 ms");
    assert!(
        elapsed >= Duration::from_millis(120),
        "returned before the deadline: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the timeout must be bounded: {elapsed:?}"
    );
    assert!(
        handle.wait_for_method("textDocument/formatting", WAIT),
        "the formatting request reached the server"
    );
    assert_eq!(
        service.status_for_path(&file).unwrap().state,
        ServerState::Ready,
        "a formatting timeout does not kill the server"
    );

    // A no-built-in language with an open document reports the specific reason.
    let java = workspace.write("Main.java", "class Main {}");
    service.open_document(&java, "class Main {}".to_owned(), 1);
    let error = service
        .format_blocking(
            &java,
            FormattingOptions::default(),
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert_eq!(
        error,
        "No language server is available for Java; configure lsp_servers.java in settings.json"
    );

    // While a server is starting, formatting says so instead of hanging.
    let python_command = workspace.command("python");
    workspace.route(&python_command, "python", || {
        FakeServerConfig::new().silent_initialize()
    });
    let mut settings = workspace.settings_for("rust", &command);
    settings
        .servers
        .insert("python".to_owned(), server_config(&python_command, &[]));
    let mut starting = LspService::with_test_launcher(
        settings,
        Some(workspace.root.clone()),
        workspace.launcher.launcher(),
    );
    let script = workspace.write("app.py", "print(1)");
    starting.open_document(&script, "print(1)".to_owned(), 1);
    let error = starting
        .format_blocking(
            &script,
            FormattingOptions::default(),
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert_eq!(error, "Python language server is still starting…");

    service.shutdown();
    starting.shutdown();
    assert!(handle.wait_for_method("exit", WAIT));
}
