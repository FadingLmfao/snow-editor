use super::*;
use serde_json::json;

fn frame(body: &str) -> Vec<u8> {
    let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn read_all(bytes: &[u8]) -> Vec<ReadOutcome> {
    let mut cursor = bytes;
    let mut outcomes = Vec::new();
    loop {
        match read_message(&mut cursor) {
            Ok(ReadOutcome::Eof) => break,
            Ok(outcome) => outcomes.push(outcome),
            Err(error) => panic!("unexpected framing error: {error}"),
        }
    }
    outcomes
}

#[test]
fn write_then_read_round_trips_multi_byte_utf8() {
    let message = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "result": { "text": "héllo — 世界 🚀", "lines": ["ü", "日本語"] }
    });
    let mut bytes = Vec::new();
    write_message(&mut bytes, &message).unwrap();
    // The header counts UTF-8 bytes, not characters, so Content-Length must be
    // strictly larger than the character count of the body.
    let text = String::from_utf8(bytes.clone()).unwrap();
    let (headers, body) = text.split_once("\r\n\r\n").unwrap();
    let declared: usize = headers
        .strip_prefix("Content-Length: ")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(declared, body.len());
    assert!(declared > body.chars().count());
    assert!(body.contains("世界"));

    let mut cursor = bytes.as_slice();
    let ReadOutcome::Message(decoded) = read_message(&mut cursor).unwrap() else {
        panic!("expected a message");
    };
    assert_eq!(decoded, message);
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::Eof
    ));
}

#[test]
fn accepts_extra_headers_case_insensitive_and_lf_only() {
    let body = r#"{"jsonrpc":"2.0","method":"x"}"#;
    let streams = [
        format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\nX-Vendor: yes\r\n\r\n{body}",
            body.len()
        ),
        format!("content-length: {}\r\n\r\n{body}", body.len()),
        format!("CONTENT-LENGTH:\t{}\r\n\r\n{body}", body.len()),
        format!("Content-Length: {}\nContent-Type: x\n\n{body}", body.len()),
        format!(
            "X-Header: 1\r\nContent-Length: {}   \r\n\r\n{body}",
            body.len()
        ),
    ];
    for stream in streams {
        let outcomes = read_all(stream.as_bytes());
        assert_eq!(outcomes.len(), 1, "stream was {stream:?}");
        match &outcomes[0] {
            ReadOutcome::Message(value) => {
                assert_eq!(value, &json!({"jsonrpc": "2.0", "method": "x"}))
            }
            other => panic!("expected message, got {other:?}"),
        }
    }
}

#[test]
fn invalid_json_body_is_reported_and_stream_stays_in_sync() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&frame("{not json"));
    bytes.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","id":1,"result":null}"#));
    let outcomes = read_all(&bytes);
    assert_eq!(outcomes.len(), 2, "outcomes: {outcomes:?}");
    assert!(matches!(outcomes[0], ReadOutcome::InvalidJson(_)));
    match &outcomes[1] {
        ReadOutcome::Message(value) => assert_eq!(value["id"], 1),
        other => panic!("expected a message, got {other:?}"),
    }
}

#[test]
fn clean_eof_between_messages() {
    let mut empty: &[u8] = b"";
    assert!(matches!(
        read_message(&mut empty).unwrap(),
        ReadOutcome::Eof
    ));

    let mut bytes = frame(r#"{"jsonrpc":"2.0","id":1,"result":1}"#);
    bytes.extend_from_slice(&frame(r#"{"jsonrpc":"2.0","id":2,"result":2}"#));
    let mut cursor = bytes.as_slice();
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::Message(_)
    ));
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::Message(_)
    ));
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::Eof
    ));
    // Repeated EOF reads stay EOF (the stream is not consumed further).
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::Eof
    ));
}

fn framing_error(stream: &[u8]) -> String {
    match read_message(&mut &stream[..]) {
        Err(FrameError::Malformed(message)) => message,
        Err(FrameError::Io(error)) => panic!("expected malformed, got I/O error {error}"),
        Ok(other) => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn malformed_headers_are_rejected_with_descriptions() {
    let missing = framing_error(b"Content-Type: x\r\n\r\n{}");
    assert!(missing.contains("Content-Length"), "{missing}");

    let non_numeric = framing_error(b"Content-Length: nope\r\n\r\n{}");
    assert!(
        non_numeric.contains("invalid Content-Length"),
        "{non_numeric}"
    );

    let negative = framing_error(b"Content-Length: -1\r\n\r\n{}");
    assert!(negative.contains("invalid Content-Length"), "{negative}");

    let no_colon = framing_error(b"Content-Length 5\r\n\r\nhello");
    assert!(no_colon.contains("':'"), "{no_colon}");

    let duplicate = framing_error(b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}");
    assert!(
        duplicate.contains("duplicate Content-Length"),
        "{duplicate}"
    );

    let huge = framing_error(b"Content-Length: 999999999999\r\n\r\n");
    assert!(huge.contains("message limit"), "{huge}");

    let overlong = framing_error(
        format!("X-Long: {}\r\n\r\n", "a".repeat(MAX_HEADER_LINE_BYTES + 10)).as_bytes(),
    );
    assert!(overlong.contains("header line exceeds"), "{overlong}");

    let too_many = {
        let mut stream = String::new();
        for index in 0..(MAX_HEADER_COUNT + 1) {
            stream.push_str(&format!("X-{index}: 1\r\n"));
        }
        stream.push_str("Content-Length: 2\r\n\r\n{}");
        framing_error(stream.as_bytes())
    };
    assert!(too_many.contains("header lines"), "{too_many}");
}

#[test]
fn truncated_headers_and_bodies_are_framing_errors() {
    // EOF after a complete header line but before the blank line.
    let no_blank = framing_error(b"Content-Length: 5\r\n");
    assert!(no_blank.contains("header block"), "{no_blank}");

    // EOF in the middle of a header line.
    let partial_line = framing_error(b"Content-Len");
    assert!(partial_line.contains("':"), "{partial_line}");

    // Body shorter than Content-Length.
    let short_body = framing_error(b"Content-Length: 10\r\n\r\n{}");
    assert!(
        short_body.contains("inside a 10-byte message body"),
        "{short_body}"
    );

    // Zero-length body is framed correctly but is not valid JSON, which is a
    // recoverable InvalidJson rather than a framing error.
    let mut cursor: &[u8] = b"Content-Length: 0\r\n\r\n";
    assert!(matches!(
        read_message(&mut cursor).unwrap(),
        ReadOutcome::InvalidJson(_)
    ));
}

#[test]
fn frame_error_display_is_descriptive() {
    let error = FrameError::Malformed("bad header".to_owned());
    assert_eq!(error.to_string(), "bad header");
    let io_error = FrameError::from(io::Error::other("pipe closed"));
    assert!(io_error.to_string().contains("pipe closed"));
}

#[test]
fn message_builders_have_the_expected_shape() {
    assert_eq!(
        request(4, "textDocument/hover", json!({"a": 1})),
        json!({"jsonrpc": "2.0", "id": 4, "method": "textDocument/hover", "params": {"a": 1}})
    );
    assert_eq!(
        notification("initialized", json!({})),
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}})
    );
    assert_eq!(
        response_result(json!(9), Value::Null),
        json!({"jsonrpc": "2.0", "id": 9, "result": null})
    );
    assert_eq!(
        response_error(json!("abc"), -32601, "not found"),
        json!({"jsonrpc": "2.0", "id": "abc", "error": {"code": -32601, "message": "not found"}})
    );
}

#[test]
fn classify_distinguishes_requests_notifications_and_responses() {
    match classify(&json!({"jsonrpc": "2.0", "id": 3, "method": "m", "params": {"x": 1}})) {
        Incoming::Request { id, method, params } => {
            assert_eq!(id, 3);
            assert_eq!(method, "m");
            assert_eq!(params, json!({"x": 1}));
        }
        other => panic!("expected request, got {other:?}"),
    }
    // String ids from the server are preserved as raw JSON.
    match classify(&json!({"jsonrpc": "2.0", "id": "srv-1", "method": "m"})) {
        Incoming::Request { id, method, params } => {
            assert_eq!(id, json!("srv-1"));
            assert_eq!(method, "m");
            assert_eq!(params, Value::Null);
        }
        other => panic!("expected request, got {other:?}"),
    }
    for notification in [
        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "exit", "id": null}),
    ] {
        match classify(&notification) {
            Incoming::Notification { method, .. } => {
                assert!(method == "textDocument/publishDiagnostics" || method == "exit")
            }
            other => panic!("expected notification, got {other:?}"),
        }
    }
    match classify(&json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}})) {
        Incoming::Response { id, outcome } => {
            assert_eq!(id, 1);
            assert_eq!(outcome.unwrap(), json!({"ok": true}));
        }
        other => panic!("expected response, got {other:?}"),
    }
    // A null result is still a successful response.
    match classify(&json!({"jsonrpc": "2.0", "id": 2, "result": null})) {
        Incoming::Response {
            outcome: Ok(Value::Null),
            ..
        } => {}
        other => panic!("expected Ok(null) response, got {other:?}"),
    }
    // A null error alongside a result is treated as absent.
    match classify(&json!({"jsonrpc": "2.0", "id": 2, "result": 5, "error": null})) {
        Incoming::Response {
            outcome: Ok(value), ..
        } => assert_eq!(value, 5),
        other => panic!("expected Ok(5) response, got {other:?}"),
    }
    match classify(
        &json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32601, "message": "Method not found"}}),
    ) {
        Incoming::Response {
            id,
            outcome: Err(error),
        } => {
            assert_eq!(id, 5);
            assert_eq!(error.code, -32601);
            assert_eq!(error.message, "Method not found");
            assert_eq!(error.to_string(), "Method not found (code -32601)");
        }
        other => panic!("expected error response, got {other:?}"),
    }
    // An error object without a message still yields a readable error.
    match classify(&json!({"jsonrpc": "2.0", "id": 6, "error": {"code": 1}})) {
        Incoming::Response {
            outcome: Err(error),
            ..
        } => {
            assert_eq!(error.code, 1);
            assert!(!error.message.is_empty());
        }
        other => panic!("expected error response, got {other:?}"),
    }
}

#[test]
fn classify_rejects_malformed_messages() {
    let malformed = [
        json!("not an object"),
        json!([1, 2, 3]),
        json!(null),
        json!({"jsonrpc": "2.0"}),
        json!({"jsonrpc": "2.0", "id": 1}),
        json!({"jsonrpc": "2.0", "id": 1, "result": 1, "error": {"code": 1, "message": "both"}}),
        json!({"jsonrpc": "2.0", "id": null, "result": 1}),
    ];
    for message in malformed {
        assert!(
            matches!(classify(&message), Incoming::Malformed(_)),
            "expected malformed for {message}"
        );
    }
}
