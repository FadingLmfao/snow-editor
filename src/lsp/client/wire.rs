//! Wire-message builders for the client: the `initialize` request parameters
//! and the document-synchronization notifications.
//!
//! Kept in one place so the exact capabilities the client advertises and the
//! full-text sync shapes are easy to audit and test. `initialize_params`
//! advertises only what the editor consumes: pushed diagnostics (no pull
//! diagnostics), hover/completion/definition/formatting, workspace folders,
//! and no client-side workspace configuration, apply-edit or dynamic
//! registration. Text synchronization is not declared (`didOpen`/`didChange`/
//! `didSave`/`didClose` are sent unconditionally).

use std::path::Path;

use serde_json::{Value, json};

use crate::lsp::jsonrpc;
use crate::lsp::uri;

/// The client name/version reported to servers in `clientInfo`.
const CLIENT_NAME: &str = "SnowEditor";
const CLIENT_VERSION: &str = "0.1.0";

/// Build the `initialize` request params. `root` is the canonical workspace
/// root (or the file's parent); it becomes `rootUri`, `rootPath` and the single
/// `workspaceFolders` entry.
pub(super) fn initialize_params(root: Option<&Path>) -> Value {
    let (root_uri, root_path, workspace_folders) = match root {
        Some(root) => {
            let uri = uri::path_to_uri(root);
            let display = uri::strip_verbatim_path(root);
            let name = root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| display.to_string_lossy().into_owned());
            (
                Value::String(uri.clone()),
                Value::String(display.to_string_lossy().into_owned()),
                json!([{ "uri": uri, "name": name }]),
            )
        }
        None => (Value::Null, Value::Null, Value::Null),
    };
    json!({
        "processId": std::process::id(),
        "clientInfo": { "name": CLIENT_NAME, "version": CLIENT_VERSION },
        "rootUri": root_uri,
        "rootPath": root_path,
        "workspaceFolders": workspace_folders,
        "capabilities": {
            "general": {
                "positionEncodings": ["utf-16"]
            },
            "textDocument": {
                "publishDiagnostics": { "relatedInformation": true },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "completion": {
                    "completionItem": {
                        "snippetSupport": false,
                        "documentationFormat": ["markdown", "plaintext"],
                        "insertReplaceSupport": false
                    },
                    "contextSupport": true
                },
                "definition": { "linkSupport": true }
            },
            "workspace": {
                "workspaceFolders": true,
                "configuration": false,
                "applyEdit": false
            },
            "window": {
                "workDoneProgress": false,
                "showMessage": {
                    "messageActionItem": { "additionalPropertiesSupport": false }
                }
            }
        }
    })
}

/// `textDocument/didOpen`: full document text at the opening version.
pub(super) fn did_open_message(uri: &str, language_id: &str, text: &str, version: i64) -> Value {
    jsonrpc::notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": language_id,
                "version": version,
                "text": text
            }
        }),
    )
}

/// `textDocument/didChange` with a full-text content change (no range): the
/// client does not track incremental ranges, it mirrors the whole buffer.
pub(super) fn did_change_message(uri: &str, text: &str, version: i64) -> Value {
    jsonrpc::notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": version },
            "contentChanges": [ { "text": text } ]
        }),
    )
}

/// `textDocument/didSave` without text (the server already has the buffer).
pub(super) fn did_save_message(uri: &str) -> Value {
    jsonrpc::notification(
        "textDocument/didSave",
        json!({ "textDocument": { "uri": uri } }),
    )
}

/// `textDocument/didClose`.
pub(super) fn did_close_message(uri: &str) -> Value {
    jsonrpc::notification(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": uri } }),
    )
}
