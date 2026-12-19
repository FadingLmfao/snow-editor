use super::*;
use serde_json::json;

fn range(start_line: u32, start_char: u32, end_line: u32, end_char: u32) -> Range {
    Range {
        start: Position {
            line: start_line,
            character: start_char,
        },
        end: Position {
            line: end_line,
            character: end_char,
        },
    }
}

// ---------------------------------------------------------------------------
// Types and serialization
// ---------------------------------------------------------------------------

#[test]
fn positions_and_formatting_options_serialize_in_lsp_shape() {
    assert_eq!(
        serde_json::to_value(Position {
            line: 3,
            character: 9
        })
        .unwrap(),
        json!({"line": 3, "character": 9})
    );
    assert_eq!(
        serde_json::to_value(FormattingOptions {
            tab_size: 4,
            insert_spaces: true
        })
        .unwrap(),
        json!({"tabSize": 4, "insertSpaces": true})
    );
    let options: FormattingOptions = serde_json::from_value(json!({
        "tabSize": 2,
        "insertSpaces": false
    }))
    .unwrap();
    assert_eq!(
        options,
        FormattingOptions {
            tab_size: 2,
            insert_spaces: false
        }
    );
}

#[test]
fn defaults_are_available_for_app_fixtures() {
    let diagnostic = Diagnostic {
        range: range(0, 1, 0, 4),
        severity: None,
        ..Diagnostic::default()
    };
    assert_eq!(diagnostic.message, "");
    assert_eq!(diagnostic.related, Vec::<String>::new());
    let item = CompletionItem {
        label: "main".to_owned(),
        ..CompletionItem::default()
    };
    assert!(item.text_edit.is_none());
    assert!(!item.preselect);
    assert_eq!(Hover::default().contents, Vec::new());
    assert_eq!(TextEdit::default().new_text, "");
    assert_eq!(InsertReplaceEdit::default().insert, Range::default());
    assert!(matches!(
        PositionEncoding::default(),
        PositionEncoding::Utf16
    ));
}

#[test]
fn location_link_uses_camel_case_serde() {
    let link = LocationLink {
        target_uri: "file:///a.rs".to_owned(),
        target_range: range(0, 0, 0, 1),
        target_selection_range: range(0, 0, 0, 1),
    };
    let value = serde_json::to_value(&link).unwrap();
    assert_eq!(value["targetUri"], "file:///a.rs");
    assert!(value.get("targetRange").is_some());
    assert!(value.get("targetSelectionRange").is_some());
    assert_eq!(serde_json::from_value::<LocationLink>(value).unwrap(), link);
}

// ---------------------------------------------------------------------------
// Capabilities
// ---------------------------------------------------------------------------

#[test]
fn capabilities_parse_from_initialize_result_with_object_providers() {
    let result = json!({
        "capabilities": {
            "textDocumentSync": {"openClose": true, "change": 2, "save": {}},
            "completionProvider": {"triggerCharacters": [".", ":", ">"], "resolveProvider": true},
            "hoverProvider": {"workDoneProgress": true},
            "definitionProvider": true,
            "documentFormattingProvider": {"workDoneProgress": false},
            "positionEncoding": "utf-16",
            "diagnosticProvider": null
        }
    });
    let capabilities = parse_server_capabilities(&result);
    assert_eq!(
        capabilities,
        ServerCapabilities {
            completion: true,
            completion_trigger_characters: vec![".".to_owned(), ":".to_owned(), ">".to_owned()],
            hover: true,
            definition: true,
            formatting: true,
            position_encoding: PositionEncoding::Utf16,
        }
    );
}

#[test]
fn capabilities_parse_from_bare_object_and_boolean_providers() {
    let bare = json!({
        "completionProvider": {},
        "hoverProvider": true,
        "definitionProvider": false,
        "documentFormattingProvider": true,
        "textDocumentSync": 1
    });
    let capabilities = parse_server_capabilities(&bare);
    assert!(capabilities.completion);
    assert!(capabilities.completion_trigger_characters.is_empty());
    assert!(capabilities.hover);
    assert!(!capabilities.definition);
    assert!(capabilities.formatting);
}

#[test]
fn capabilities_tolerate_missing_null_and_unknown_shapes() {
    for input in [
        json!(null),
        json!({}),
        json!({"capabilities": null}),
        json!({"capabilities": "nonsense"}),
        json!({"capabilities": {
            "completionProvider": null,
            "hoverProvider": null,
            "definitionProvider": "yes",
            "documentFormattingProvider": 3,
            "textDocumentSync": {"change": 1},
            "positionEncoding": null
        }}),
    ] {
        let capabilities = parse_server_capabilities(&input);
        assert_eq!(
            capabilities,
            ServerCapabilities::default(),
            "input: {input}"
        );
    }
    // A `false` provider explicitly disables the feature.
    let disabled = parse_server_capabilities(&json!({
        "capabilities": {
            "completionProvider": false,
            "hoverProvider": false,
            "definitionProvider": false,
            "documentFormattingProvider": false
        }
    }));
    assert_eq!(disabled, ServerCapabilities::default());
}

#[test]
fn capabilities_parse_position_encoding_variants() {
    let encoding = |value: Value| {
        parse_server_capabilities(&json!({"capabilities": {"positionEncoding": value}}))
            .position_encoding
    };
    assert_eq!(encoding(json!("utf-16")), PositionEncoding::Utf16);
    assert_eq!(encoding(json!("utf-8")), PositionEncoding::Utf8);
    assert_eq!(encoding(json!("utf-32")), PositionEncoding::Utf32);
    assert_eq!(encoding(json!("UTF-8")), PositionEncoding::Utf8);
    assert_eq!(encoding(json!("latin-1")), PositionEncoding::Utf16);
    assert_eq!(encoding(json!(17)), PositionEncoding::Utf16);
    assert_eq!(encoding(Value::Null), PositionEncoding::Utf16);
}

#[test]
fn capabilities_ignore_text_document_sync_of_any_shape() {
    for sync in [
        json!(0),
        json!(1),
        json!(2),
        json!({"openClose": true, "change": 1}),
        json!({"openClose": false, "change": 2, "save": true}),
        json!(null),
    ] {
        let capabilities = parse_server_capabilities(&json!({
            "capabilities": {"textDocumentSync": sync, "hoverProvider": true}
        }));
        assert!(capabilities.hover, "sync: {sync}");
        assert_eq!(
            capabilities,
            ServerCapabilities {
                hover: true,
                ..ServerCapabilities::default()
            }
        );
    }
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

#[test]
fn publish_diagnostics_maps_severity_code_and_related_information() {
    let params = json!({
        "uri": "file:///C:/proj/src/main.rs",
        "diagnostics": [
            {
                "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 7}},
                "severity": 1,
                "code": "E0425",
                "source": "rustc",
                "message": "cannot find value `x`",
                "relatedInformation": [
                    {
                        "location": {"uri": "file:///C:/proj/src/main.rs", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}},
                        "message": "defined here"
                    }
                ]
            },
            {
                "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 1}},
                "severity": 2,
                "code": 123,
                "message": "unused variable"
            },
            {
                "range": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 1}},
                "severity": 3,
                "message": "info"
            },
            {
                "range": {"start": {"line": 4, "character": 0}, "end": {"line": 4, "character": 1}},
                "severity": 4,
                "message": "hint"
            },
            {
                "range": {"start": {"line": 5, "character": 0}, "end": {"line": 5, "character": 1}},
                "message": "no severity"
            },
            {
                "range": {"start": {"line": 6, "character": 0}, "end": {"line": 6, "character": 1}},
                "severity": 9,
                "message": "unknown severity"
            },
            {"message": "no range"},
            "not an object"
        ]
    });
    let parsed = parse_publish_diagnostics(&params).expect("uri present");
    assert_eq!(parsed.uri, "file:///C:/proj/src/main.rs");
    let diagnostics = parsed.diagnostics;
    assert_eq!(diagnostics.len(), 7, "non-object entries are skipped");

    let first = &diagnostics[0];
    assert_eq!(first.range, range(1, 2, 1, 7));
    assert_eq!(first.severity, Some(DiagnosticSeverity::Error));
    assert_eq!(first.code.as_deref(), Some("E0425"));
    assert_eq!(first.source.as_deref(), Some("rustc"));
    assert_eq!(first.message, "cannot find value `x`");
    // The line in the related location is shown 1-based to humans.
    let expected_location = if cfg!(windows) {
        r"defined here (C:\proj\src\main.rs:1)"
    } else {
        "defined here (/C:/proj/src/main.rs:1)"
    };
    assert_eq!(first.related, vec![expected_location.to_owned()]);

    assert_eq!(diagnostics[1].severity, Some(DiagnosticSeverity::Warning));
    assert_eq!(diagnostics[1].code.as_deref(), Some("123"));
    assert!(diagnostics[1].source.is_none());
    assert!(diagnostics[1].related.is_empty());

    assert_eq!(
        diagnostics[2].severity,
        Some(DiagnosticSeverity::Information)
    );
    assert_eq!(diagnostics[3].severity, Some(DiagnosticSeverity::Hint));
    // Omitted severity is interpreted as an error.
    assert_eq!(diagnostics[4].severity, Some(DiagnosticSeverity::Error));
    // Unknown severity numbers are kept as None rather than guessed.
    assert_eq!(diagnostics[5].severity, None);
    // A diagnostic without a range defaults to the document start.
    assert_eq!(diagnostics[6].range, Range::default());
    assert_eq!(diagnostics[6].message, "no range");
}

#[test]
fn publish_diagnostics_handles_empty_missing_and_invalid_payloads() {
    let empty =
        parse_publish_diagnostics(&json!({"uri": "file:///a.rs", "diagnostics": []})).unwrap();
    assert_eq!(empty.uri, "file:///a.rs");
    assert!(empty.diagnostics.is_empty());

    let no_array = parse_publish_diagnostics(&json!({"uri": "file:///a.rs"})).unwrap();
    assert!(no_array.diagnostics.is_empty());

    let null_diagnostics =
        parse_publish_diagnostics(&json!({"uri": "file:///a.rs", "diagnostics": null})).unwrap();
    assert!(null_diagnostics.diagnostics.is_empty());

    assert!(parse_publish_diagnostics(&json!({"diagnostics": []})).is_none());
    assert!(parse_publish_diagnostics(&json!({"uri": 7, "diagnostics": []})).is_none());
    assert!(parse_publish_diagnostics(&json!(null)).is_none());
    assert!(
        parse_publish_diagnostics(&json!({"uri": "file:///a.rs", "diagnostics": "bad"}))
            .unwrap()
            .diagnostics
            .is_empty()
    );
}

#[test]
fn related_information_without_location_keeps_plain_message_and_skips_blanks() {
    let params = json!({
        "uri": "file:///a.rs",
        "diagnostics": [{
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
            "message": "m",
            "relatedInformation": [
                {"message": "see the docs"},
                {"location": {"uri": "file:///b.rs", "range": {"start": {"line": 9, "character": 0}, "end": {"line": 9, "character": 1}}}, "message": ""},
                {"message": "   "},
                "junk"
            ]
        }]
    });
    let parsed = parse_publish_diagnostics(&params).unwrap();
    let related = &parsed.diagnostics[0].related;
    assert_eq!(related[0], "see the docs");
    assert!(related[1].ends_with("b.rs:10"), "{related:?}");
    assert_eq!(related.len(), 2, "{related:?}");
}

// ---------------------------------------------------------------------------
// Completion
// ---------------------------------------------------------------------------

#[test]
fn completion_parses_null_list_and_item_fields() {
    assert_eq!(parse_completion_response(&Value::Null).unwrap(), Vec::new());
    assert_eq!(
        parse_completion_response(&json!({"items": []})).unwrap(),
        Vec::new()
    );
    assert_eq!(
        parse_completion_response(&json!({"isIncomplete": true})).unwrap(),
        Vec::new()
    );
    assert!(parse_completion_response(&json!(5)).is_err());
    assert!(parse_completion_response(&json!({"items": "nope"})).is_err());

    let result = json!({
        "isIncomplete": true,
        "items": [
            {
                "label": "println!",
                "kind": 15,
                "detail": "macro println!",
                "documentation": "Prints to stdout.",
                "sortText": "0aaa",
                "insertText": "println!",
                "insertTextFormat": 2,
                "preselect": true,
                "additionalTextEdits": [
                    {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "use std::io;\n"}
                ],
                "textEdit": {
                    "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 5}},
                    "newText": "println!"
                }
            },
            {
                "label": "print!",
                "documentation": {"kind": "markdown", "value": "**print** to stdout"},
                "textEdit": {
                    "insert": {"start": {"line": 1, "character": 1}, "end": {"line": 1, "character": 2}},
                    "replace": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}},
                    "newText": "print!"
                }
            },
            {"label": "no extras"},
            {"detail": "missing label"},
            42
        ]
    });
    let items = parse_completion_response(&result).unwrap();
    assert_eq!(items.len(), 3, "entries without a label are skipped");
    assert_eq!(items[0].label, "println!");
    assert_eq!(items[0].kind, Some(15));
    assert_eq!(items[0].detail.as_deref(), Some("macro println!"));
    assert_eq!(items[0].documentation.as_deref(), Some("Prints to stdout."));
    assert_eq!(items[0].sort_text.as_deref(), Some("0aaa"));
    assert_eq!(items[0].insert_text.as_deref(), Some("println!"));
    assert_eq!(items[0].insert_text_format, Some(2));
    assert!(items[0].preselect);
    assert_eq!(items[0].additional_text_edits.len(), 1);
    assert_eq!(items[0].additional_text_edits[0].new_text, "use std::io;\n");
    assert_eq!(items[0].additional_text_edits[0].range, range(0, 0, 0, 0));
    assert_eq!(
        items[0].text_edit,
        Some(CompletionTextEdit::TextEdit(TextEdit {
            range: range(4, 2, 4, 5),
            new_text: "println!".to_owned()
        }))
    );

    assert_eq!(items[1].label, "print!");
    assert_eq!(
        items[1].documentation.as_deref(),
        Some("**print** to stdout")
    );
    assert_eq!(items[1].insert_text_format, None);
    assert!(!items[1].preselect);
    assert!(items[1].additional_text_edits.is_empty());
    assert_eq!(
        items[1].text_edit,
        Some(CompletionTextEdit::InsertReplace(InsertReplaceEdit {
            insert: range(1, 1, 1, 2),
            replace: range(1, 0, 1, 3),
            new_text: "print!".to_owned()
        }))
    );

    let plain = &items[2];
    assert_eq!(plain.label, "no extras");
    assert!(plain.kind.is_none());
    assert!(plain.detail.is_none());
    assert!(plain.documentation.is_none());
    assert!(plain.text_edit.is_none());
    assert!(plain.insert_text.is_none());
}

#[test]
fn completion_accepts_bare_array_and_ignores_broken_edits() {
    let result = json!([
        {
            "label": "a",
            "documentation": {"value": "prose without kind"},
            "textEdit": {"newText": "a"},
            "additionalTextEdits": "not an array"
        },
        {
            "label": "b",
            "textEdit": {"insert": {"start": {"line": 0, "character": 0}}, "newText": "b"}
        },
        {
            "label": "c",
            "kind": 999999999999999u64,
            "insertTextFormat": "two"
        }
    ]);
    let items = parse_completion_response(&result).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(
        items[0].documentation.as_deref(),
        Some("prose without kind")
    );
    assert!(
        items[0].text_edit.is_none(),
        "textEdit without a range/insert is ignored"
    );
    assert!(items[0].additional_text_edits.is_empty());
    assert!(
        items[1].text_edit.is_none(),
        "insert edit without replace is ignored"
    );
    // Huge kinds clamp instead of wrapping.
    assert_eq!(items[2].kind, Some(u32::MAX));
    assert_eq!(items[2].insert_text_format, None);
}

// ---------------------------------------------------------------------------
// Hover
// ---------------------------------------------------------------------------

#[test]
fn hover_flattens_all_contents_variants_in_order() {
    let result = json!({
        "contents": [
            "plain string",
            {"language": "rust", "value": "fn main() {}"},
            {"kind": "markdown", "value": "**bold** docs"},
            {"language": "text", "value": "second code"}
        ],
        "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 8}}
    });
    let hover = parse_hover_response(&result).unwrap().expect("some hover");
    assert_eq!(
        hover.contents,
        vec![
            HoverContent {
                language: None,
                text: "plain string".to_owned()
            },
            HoverContent {
                language: Some("rust".to_owned()),
                text: "fn main() {}".to_owned()
            },
            HoverContent {
                language: None,
                text: "**bold** docs".to_owned()
            },
            HoverContent {
                language: Some("text".to_owned()),
                text: "second code".to_owned()
            },
        ]
    );
    assert_eq!(hover.range, Some(range(2, 4, 2, 8)));
}

#[test]
fn hover_accepts_single_string_marked_string_and_markup_content() {
    let from_string = parse_hover_response(&json!({"contents": "hello"}))
        .unwrap()
        .unwrap();
    assert_eq!(
        from_string.contents,
        vec![HoverContent {
            language: None,
            text: "hello".to_owned()
        }]
    );
    assert!(from_string.range.is_none());

    let from_marked = parse_hover_response(
        &json!({"contents": {"language": "python", "value": "def f(): pass"}}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        from_marked.contents,
        vec![HoverContent {
            language: Some("python".to_owned()),
            text: "def f(): pass".to_owned()
        }]
    );

    let from_markup =
        parse_hover_response(&json!({"contents": {"kind": "plaintext", "value": "plain"}}))
            .unwrap()
            .unwrap();
    assert_eq!(
        from_markup.contents,
        vec![HoverContent {
            language: None,
            text: "plain".to_owned()
        }]
    );

    // Unknown object with a value but no language/kind is treated as prose.
    let from_unknown = parse_hover_response(&json!({"contents": {"value": "prose"}}))
        .unwrap()
        .unwrap();
    assert_eq!(
        from_unknown.contents,
        vec![HoverContent {
            language: None,
            text: "prose".to_owned()
        }]
    );
}

#[test]
fn hover_null_empty_and_malformed_variants() {
    assert_eq!(parse_hover_response(&Value::Null).unwrap(), None);
    // An object with no contents is still a hover object; its contents are empty.
    let empty = parse_hover_response(&json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}})).unwrap().unwrap();
    assert!(empty.contents.is_empty());
    assert!(empty.range.is_some());
    // Empty array / null contents flatten to an empty list.
    assert!(
        parse_hover_response(&json!({"contents": null}))
            .unwrap()
            .unwrap()
            .contents
            .is_empty()
    );
    assert!(
        parse_hover_response(&json!({"contents": []}))
            .unwrap()
            .unwrap()
            .contents
            .is_empty()
    );
    // Junk inside the contents array is skipped, valid siblings survive.
    let mixed = parse_hover_response(
        &json!({"contents": [1, {"value": 5}, {"language": "rs", "value": "ok"}]}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        mixed.contents,
        vec![HoverContent {
            language: Some("rs".to_owned()),
            text: "ok".to_owned()
        }]
    );
    // A non-object, non-null result is an error.
    assert!(parse_hover_response(&json!("text")).is_err());
    assert!(parse_hover_response(&json!([])).is_err());
}

// ---------------------------------------------------------------------------
// Definition
// ---------------------------------------------------------------------------

#[test]
fn definition_parses_single_location_and_location_links() {
    let location = json!({
        "uri": "file:///C:/proj/src/lib.rs",
        "range": {"start": {"line": 10, "character": 0}, "end": {"line": 10, "character": 5}}
    });
    let links = parse_definition_response(&location).unwrap();
    assert_eq!(
        links,
        vec![LocationLink {
            target_uri: "file:///C:/proj/src/lib.rs".to_owned(),
            target_range: range(10, 0, 10, 5),
            target_selection_range: range(10, 0, 10, 5),
        }]
    );

    let link = json!({
        "originSelectionRange": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}},
        "targetUri": "file:///C:/proj/src/other.rs",
        "targetRange": {"start": {"line": 20, "character": 0}, "end": {"line": 22, "character": 1}},
        "targetSelectionRange": {"start": {"line": 20, "character": 4}, "end": {"line": 20, "character": 10}}
    });
    let links = parse_definition_response(&link).unwrap();
    assert_eq!(
        links,
        vec![LocationLink {
            target_uri: "file:///C:/proj/src/other.rs".to_owned(),
            target_range: range(20, 0, 22, 1),
            target_selection_range: range(20, 4, 20, 10),
        }]
    );
}

#[test]
fn definition_preserves_order_and_normalises_mixed_arrays() {
    let result = json!([
        {
            "uri": "file:///a.rs",
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 2}}
        },
        {
            "targetUri": "file:///b.rs",
            "targetRange": {"start": {"line": 5, "character": 0}, "end": {"line": 6, "character": 0}},
            "targetSelectionRange": {"start": {"line": 5, "character": 3}, "end": {"line": 5, "character": 7}}
        },
        null,
        {
            "uri": "file:///c.rs",
            "range": {"start": {"line": 9, "character": 1}, "end": {"line": 9, "character": 4}}
        }
    ]);
    let links = parse_definition_response(&result).unwrap();
    assert_eq!(links.len(), 3);
    assert_eq!(links[0].target_uri, "file:///a.rs");
    assert_eq!(links[1].target_uri, "file:///b.rs");
    assert_eq!(links[1].target_range, range(5, 0, 6, 0));
    assert_eq!(links[1].target_selection_range, range(5, 3, 5, 7));
    assert_eq!(links[2].target_uri, "file:///c.rs");
    assert_eq!(links[2].target_selection_range, range(9, 1, 9, 4));
}

#[test]
fn definition_link_without_selection_range_falls_back_to_target_range() {
    let result = json!({
        "targetUri": "file:///a.rs",
        "targetRange": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 9}}
    });
    let links = parse_definition_response(&result).unwrap();
    assert_eq!(links[0].target_range, range(3, 0, 3, 9));
    assert_eq!(links[0].target_selection_range, range(3, 0, 3, 9));
}

#[test]
fn definition_null_empty_and_malformed_results() {
    assert_eq!(parse_definition_response(&Value::Null).unwrap(), Vec::new());
    assert_eq!(parse_definition_response(&json!([])).unwrap(), Vec::new());
    // Unknown objects, bad entries and wrong top-level types are descriptive errors.
    assert!(parse_definition_response(&json!({"nope": true})).is_err());
    assert!(parse_definition_response(&json!([{"uri": "file:///a.rs"}])).is_err());
    assert!(parse_definition_response(&json!([{"uri": "file:///a.rs", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}, "junk"])).is_err());
    assert!(parse_definition_response(&json!("file:///a.rs")).is_err());
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

#[test]
fn formatting_parses_edits_and_null_variants() {
    assert_eq!(parse_formatting_response(&Value::Null).unwrap(), Vec::new());
    assert_eq!(parse_formatting_response(&json!([])).unwrap(), Vec::new());

    let result = json!([
        {
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
            "newText": "use std::fmt;\n"
        },
        {
            "range": {"start": {"line": 4, "character": 0}, "end": {"line": 4, "character": 4}},
            "newText": "    "
        }
    ]);
    let edits = parse_formatting_response(&result).unwrap();
    assert_eq!(
        edits,
        vec![
            TextEdit {
                range: range(0, 0, 0, 0),
                new_text: "use std::fmt;\n".to_owned()
            },
            TextEdit {
                range: range(4, 0, 4, 4),
                new_text: "    ".to_owned()
            },
        ]
    );
}

#[test]
fn formatting_rejects_malformed_results() {
    assert!(parse_formatting_response(&json!("nope")).is_err());
    assert!(parse_formatting_response(&json!({"edits": []})).is_err());
    // A partial formatting pass is not silently applied.
    assert!(parse_formatting_response(&json!([
        {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "ok"},
        {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}}
    ])).is_err());
    assert!(
        parse_formatting_response(&json!([
            {"newText": "missing range"}
        ]))
        .is_err()
    );
}
