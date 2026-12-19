//! Client handshake tests: initialize params, capability parsing and a rejected initialize.

use serde_json::json;

use super::*;
use crate::lsp::protocol::{PositionEncoding, ServerCapabilities};
use crate::lsp::service::ServerState;
use crate::lsp::uri;

#[test]
fn initialize_params_match_the_contract() {
    let params = initialize_params(None);
    assert_eq!(
        params["processId"].as_u64(),
        Some(std::process::id() as u64)
    );
    assert_eq!(params["clientInfo"]["name"], "SnowEditor");
    assert_eq!(params["clientInfo"]["version"], "0.1.0");
    assert!(params["rootUri"].is_null());
    assert!(params["rootPath"].is_null());
    assert!(params["workspaceFolders"].is_null());

    let capabilities = &params["capabilities"];
    assert_eq!(
        capabilities["general"]["positionEncodings"],
        json!(["utf-16"])
    );
    let text_document = &capabilities["textDocument"];
    assert_eq!(
        text_document["publishDiagnostics"]["relatedInformation"],
        json!(true)
    );
    assert_eq!(
        text_document["hover"]["contentFormat"],
        json!(["markdown", "plaintext"])
    );
    let completion = &text_document["completion"];
    assert_eq!(completion["completionItem"]["snippetSupport"], json!(false));
    assert_eq!(
        completion["completionItem"]["documentationFormat"],
        json!(["markdown", "plaintext"])
    );
    assert_eq!(
        completion["completionItem"]["insertReplaceSupport"],
        json!(false)
    );
    assert_eq!(completion["contextSupport"], json!(true));
    assert_eq!(text_document["definition"]["linkSupport"], json!(true));
    assert_eq!(capabilities["workspace"]["workspaceFolders"], json!(true));
    assert_eq!(capabilities["workspace"]["configuration"], json!(false));
    assert_eq!(capabilities["workspace"]["applyEdit"], json!(false));
    assert_eq!(capabilities["window"]["workDoneProgress"], json!(false));
    assert!(capabilities["window"]["showMessage"].is_object());
    // Pull diagnostics are not advertised (we only consume pushed
    // publishDiagnostics) and client-side text synchronization is not declared.
    assert!(text_document.get("diagnostic").is_none());
    assert!(text_document.get("diagnostics").is_none());
    assert!(text_document.get("synchronization").is_none());
    assert!(capabilities["workspace"].get("diagnostics").is_none());
}

#[test]
fn initialize_params_include_root_uri_path_and_workspace_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let params = initialize_params(Some(&root));
    let expected_uri = uri::path_to_uri(&root);
    assert_eq!(params["rootUri"], expected_uri);
    let expected_path = uri::strip_verbatim_path(&root)
        .to_string_lossy()
        .into_owned();
    assert_eq!(params["rootPath"], expected_path);
    let folders = params["workspaceFolders"]
        .as_array()
        .expect("workspaceFolders array");
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0]["uri"], expected_uri);
    assert_eq!(
        folders[0]["name"],
        root.file_name().unwrap().to_string_lossy().as_ref()
    );
}

#[test]
fn handshake_completes_and_reports_capabilities() {
    let mut harness = harness(FakeServerConfig::new(), None);
    wait_ready(&harness);
    assert!(harness.handle.wait_for_method("initialized", WAIT));
    {
        let shared = lock(&harness.shared);
        assert_eq!(shared.status.state, ServerState::Ready);
        assert!(!shared.exited);
        assert_eq!(
            shared.capabilities,
            ServerCapabilities {
                completion: true,
                completion_trigger_characters: vec![".".to_owned(), ":".to_owned(), "(".to_owned()],
                hover: true,
                definition: true,
                formatting: true,
                position_encoding: PositionEncoding::Utf16,
            }
        );
    }
    let methods = harness.handle.methods();
    assert_eq!(
        methods,
        vec!["initialize".to_owned(), "initialized".to_owned()]
    );
    let initialize = harness.handle.message_with_method("initialize").unwrap();
    assert_eq!(initialize["jsonrpc"], "2.0");
    assert_eq!(initialize["id"], 1);
    assert_eq!(initialize["method"], "initialize");
    assert!(initialize["params"]["capabilities"].is_object());

    harness.client.shutdown();
    assert!(harness.handle.wait_for_method("exit", WAIT));
}

#[test]
fn handshake_reports_root_uri_and_capability_encoding_variants() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let capabilities = json!({
        "textDocumentSync": 2,
        "hoverProvider": true,
        "definitionProvider": {"workDoneProgress": true},
        "documentFormattingProvider": false,
        "positionEncoding": "utf-8"
    });
    let mut harness = harness(
        FakeServerConfig::new().capabilities(capabilities),
        Some(root.clone()),
    );
    wait_ready(&harness);
    {
        let shared = lock(&harness.shared);
        assert!(shared.capabilities.hover);
        assert!(shared.capabilities.definition);
        assert!(!shared.capabilities.completion);
        assert!(!shared.capabilities.formatting);
        assert_eq!(
            shared.capabilities.position_encoding,
            PositionEncoding::Utf8
        );
    }
    let initialize = harness.handle.message_with_method("initialize").unwrap();
    assert_eq!(initialize["params"]["rootUri"], uri::path_to_uri(&root));
    assert!(initialize["params"]["workspaceFolders"].is_array());
    harness.client.shutdown();
    assert!(harness.handle.wait_for_method("exit", WAIT));
}

#[test]
fn rejected_initialize_marks_the_server_failed_and_terminates_it() {
    let harness = harness(
        FakeServerConfig::new().initialize_error(-32603, "workspace unavailable"),
        None,
    );
    assert!(wait_until(WAIT, || {
        lock(&harness.shared).status.state == ServerState::Failed
    }));
    let detail = match next_update(&harness) {
        ClientUpdate::Exited {
            language_id,
            generation,
            detail,
        } => {
            assert_eq!(language_id, "rust");
            assert_eq!(generation, 7);
            detail
        }
        other => panic!("expected exit update, got {other:?}"),
    };
    assert!(detail.contains("rejected initialize"), "{detail}");
    assert!(detail.contains("workspace unavailable"), "{detail}");
    {
        let shared = lock(&harness.shared);
        assert_eq!(shared.status.state, ServerState::Failed);
        assert_eq!(shared.status.detail, detail);
        assert!(shared.exited);
    }
    assert!(
        harness.handle.wait_terminated(WAIT),
        "the reader must terminate a server whose handshake failed"
    );
    assert!(
        harness.updates.recv_timeout(QUIET).is_err(),
        "failed initialize must produce exactly one exit update"
    );
}
