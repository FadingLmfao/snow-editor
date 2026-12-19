//! Service diagnostics tests: publish/clear flow, store normalization and
//! server messages.

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::lsp::jsonrpc;
use crate::lsp::protocol::DiagnosticSeverity;

#[test]
fn diagnostics_flow_through_poll_and_are_cleared_on_close() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let file = workspace.write("main.rs", "fn main() {}");
    let other = workspace.write("other.rs", "fn other() {}");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "fn main() {}".to_owned(), 1);
    pump_ready(&mut service, &file);
    let handle = workspace.handle("rust");
    let file_key = canonical(&file);
    let file_uri = uri::path_to_uri(&file_key);

    // Publish two diagnostics for the open file, one for a file that is not
    // open, then a marker log message so the test knows both arrived.
    handle.send_message(jsonrpc::notification(
        "textDocument/publishDiagnostics",
        json!({
            "uri": file_uri,
            "diagnostics": [
                {
                    "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}},
                    "severity": 1,
                    "code": "E001",
                    "source": "rustc",
                    "message": "bad name",
                    "relatedInformation": [{
                        "location": {"uri": "file:///work/lib.rs", "range": {"start": {"line": 9, "character": 0}, "end": {"line": 9, "character": 2}}},
                        "message": "declared here"
                    }]
                },
                {
                    "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}},
                    "severity": 2,
                    "message": "unused"
                }
            ]
        }),
    ));
    publish_one(&handle, &other, "not open", 1);
    handle.send_message(jsonrpc::notification(
        "window/logMessage",
        json!({"type": 4, "message": "marker"}),
    ));
    let events = pump_events_until(&mut service, |service, events| {
        service.diagnostics_for(&file).is_some()
            && events.iter().any(|event| {
                matches!(event, ServiceEvent::Message { message, .. } if message == "marker")
            })
    });
    assert_eq!(
        events,
        vec![
            ServiceEvent::Diagnostics {
                path: file_key.clone()
            },
            ServiceEvent::Message {
                level: MessageLevel::Log,
                message: "marker".to_owned()
            }
        ],
        "only the open document's diagnostics are surfaced"
    );

    let diagnostics = service.diagnostics_for(&file).expect("stored diagnostics");
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].severity, Some(DiagnosticSeverity::Error));
    assert_eq!(diagnostics[0].code.as_deref(), Some("E001"));
    assert_eq!(diagnostics[0].source.as_deref(), Some("rustc"));
    assert_eq!(diagnostics[0].message, "bad name");
    assert_eq!(
        diagnostics[0].range,
        Range {
            start: position(0, 3),
            end: position(0, 7)
        }
    );
    assert!(
        diagnostics[0].related[0].starts_with("declared here ("),
        "{:?}",
        diagnostics[0].related
    );
    assert_eq!(diagnostics[1].severity, Some(DiagnosticSeverity::Warning));
    assert_eq!(diagnostics[1].message, "unused");
    assert!(
        service.diagnostics_for(&other).is_none(),
        "diagnostics for files that are not open are not kept"
    );
    // Lookup tolerates canonical spelling differences (`\\?\` on Windows).
    assert!(service.diagnostics_for(&file_key).is_some());
    assert!(service.diagnostics_for(&file).is_some());
    assert!(
        service
            .diagnostics_for(&uri::strip_verbatim_path(&file_key))
            .is_some()
    );
    assert!(
        service
            .diagnostics_for(Path::new("/definitely/other.rs"))
            .is_none()
    );

    // An empty publish removes the entry and emits a refresh event.
    handle.send_message(jsonrpc::notification(
        "textDocument/publishDiagnostics",
        json!({"uri": file_uri, "diagnostics": []}),
    ));
    let events = pump_events_until(&mut service, |service, events| {
        service.diagnostics_for(&file).is_none()
            && events
                .iter()
                .any(|event| matches!(event, ServiceEvent::Diagnostics { .. }))
    });
    assert_eq!(
        events,
        vec![ServiceEvent::Diagnostics {
            path: file_key.clone()
        }]
    );

    // Publish again, then close: the store is cleared, the app is told to
    // refresh and the server receives didClose.
    publish_one(&handle, &file, "again", 1);
    pump_until(&mut service, |service| {
        service.diagnostics_for(&file).is_some()
    });
    service.close_document(&file);
    assert!(service.diagnostics_for(&file).is_none());
    assert_eq!(
        service.poll_events(),
        vec![ServiceEvent::Diagnostics {
            path: file_key.clone()
        }]
    );
    assert!(handle.wait_for_method("textDocument/didClose", WAIT));

    // A late publish for the now-closed file is ignored.
    publish_one(&handle, &file, "late", 1);
    thread::sleep(Duration::from_millis(120));
    assert!(service.poll_events().is_empty());
    assert!(service.diagnostics_for(&file).is_none());

    service.shutdown();
    assert!(handle.wait_for_method("exit", WAIT));
}

#[test]
fn diagnostics_for_a_not_yet_created_file_are_found() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", FakeServerConfig::new);
    let missing = workspace.file("brand-new.rs");
    assert!(!missing.exists());
    let mut service = workspace.service("rust", &command);
    service.open_document(&missing, "fn new() {}".to_owned(), 1);
    pump_ready(&mut service, &missing);
    let handle = workspace.handle("rust");
    let expected_key = canonical(&missing);
    let expected_uri = uri::path_to_uri(&expected_key);
    // The server was told about this URI; diagnostics for it map back to the
    // same canonical key even though the file is not on disk.
    let did_open = handle.message_with_method("textDocument/didOpen").unwrap();
    assert_eq!(did_open["params"]["textDocument"]["uri"], expected_uri);
    handle.send_message(jsonrpc::notification(
        "textDocument/publishDiagnostics",
        json!({
            "uri": expected_uri,
            "diagnostics": [{
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                "message": "new file problem"
            }]
        }),
    ));
    let events = pump_until(&mut service, |service| {
        service.diagnostics_for(&missing).is_some()
    });
    assert_eq!(
        events,
        vec![ServiceEvent::Diagnostics { path: expected_key }]
    );
    assert_eq!(
        service.diagnostics_for(&missing).unwrap()[0].message,
        "new file problem"
    );
    service.shutdown();
}

#[test]
fn server_messages_are_forwarded_as_events() {
    let workspace = Workspace::new();
    let command = workspace.command("rust");
    workspace.route(&command, "rust", || {
        FakeServerConfig::new().behavior(|ctx, message| {
            if message.get("method").and_then(Value::as_str) == Some("initialized") {
                ctx.notify(
                    "window/showMessage",
                    json!({"type": 1, "message": "server error"}),
                );
                ctx.notify(
                    "window/showMessage",
                    json!({"type": 2, "message": "server warning"}),
                );
                ctx.notify(
                    "window/showMessage",
                    json!({"type": 3, "message": "server info"}),
                );
                ctx.notify(
                    "window/logMessage",
                    json!({"type": 4, "message": "server trace"}),
                );
            }
        })
    });
    let file = workspace.write("main.rs", "x");
    let mut service = workspace.service("rust", &command);
    service.open_document(&file, "x".to_owned(), 1);
    let events = pump_events_until(&mut service, |service, events| {
        service.is_ready(&file) && events.len() >= 4
    });
    assert_eq!(
        events,
        vec![
            ServiceEvent::Message {
                level: MessageLevel::Error,
                message: "server error".to_owned()
            },
            ServiceEvent::Message {
                level: MessageLevel::Warning,
                message: "server warning".to_owned()
            },
            ServiceEvent::Message {
                level: MessageLevel::Info,
                message: "server info".to_owned()
            },
            ServiceEvent::Message {
                level: MessageLevel::Log,
                message: "server trace".to_owned()
            },
        ]
    );
    // Nothing else is emitted.
    assert!(service.poll_events().is_empty());
    service.shutdown();
}
