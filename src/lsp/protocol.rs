//! LSP protocol types and permissive server-response parsing.
//!
//! The app consumes a small, editor-oriented subset of LSP: diagnostics,
//! completion, hover, definitions and formatting. This module defines the
//! typed shapes for that subset (re-exported from [`crate::lsp`]) and the
//! parsers that turn raw JSON-RPC `result`/`params` values into them.
//!
//! Parsing is deliberately permissive about *shape variants* the specification
//! allows (a hover's `contents` may be a string, a `MarkupContent` or an array;
//! a completion `textEdit` may be a `TextEdit` or an `InsertReplaceEdit`; a
//! definition result may be `Location`, `Location[]` or `LocationLink[]`) and
//! strict about *types*: a result whose top-level shape is unrecognised is a
//! descriptive `Err`, never a panic, while individual malformed list entries
//! are skipped where dropping them keeps the rest usable. Servers routinely
//! omit optional fields, so missing optional data becomes `None`/default; a
//! diagnostic without a `severity` is treated as an error (LSP leaves the
//! interpretation to the client and the editor shows it as a problem).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Zero-based line/character position in the negotiated position encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// Half-open range between two positions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// Normalised definition target. `Location` results use the same range for
/// both target range and selection range.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationLink {
    pub target_uri: String,
    pub target_range: Range,
    pub target_selection_range: Range,
}

/// Diagnostic severity; omitted severities are interpreted as [`Self::Error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

/// One diagnostic plus its related information flattened to readable lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Option<DiagnosticSeverity>,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
    /// Each entry is `"message (path:line)"` (or just the message when the
    /// server gave no usable location).
    pub related: Vec<String>,
}

/// A single text replacement in a document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

/// Completion edit that offers different ranges for insert and replace modes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertReplaceEdit {
    pub insert: Range,
    pub replace: Range,
    pub new_text: String,
}

/// The edit a completion item applies, in either LSP representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionTextEdit {
    TextEdit(TextEdit),
    InsertReplace(InsertReplaceEdit),
}

/// One completion candidate in server order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub kind: Option<u32>,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub sort_text: Option<String>,
    pub insert_text: Option<String>,
    pub insert_text_format: Option<u32>,
    pub text_edit: Option<CompletionTextEdit>,
    pub additional_text_edits: Vec<TextEdit>,
    pub preselect: bool,
}

/// Hover result: an ordered list of prose/code blocks plus an optional range.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    pub contents: Vec<HoverContent>,
    pub range: Option<Range>,
}

/// One block of hover content. `language: Some(..)` marks a code block
/// (from an LSP `MarkedString`); `None` is markdown/plain prose (a string or
/// `MarkupContent`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverContent {
    pub language: Option<String>,
    pub text: String,
}

/// Formatting options sent with `textDocument/formatting`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormattingOptions {
    pub tab_size: u32,
    pub insert_spaces: bool,
}

/// Encoding used for `Position.character` in both directions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PositionEncoding {
    /// UTF-16 code units (the LSP default and the only encoding we advertise).
    #[default]
    Utf16,
    /// UTF-8 bytes.
    Utf8,
    /// Unicode scalar values.
    Utf32,
}

/// Server capabilities that drive the editor's feature gates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerCapabilities {
    pub completion: bool,
    pub completion_trigger_characters: Vec<String>,
    pub hover: bool,
    pub definition: bool,
    pub formatting: bool,
    pub position_encoding: PositionEncoding,
}

/// Parsed `textDocument/publishDiagnostics` params.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PublishDiagnostics {
    pub(crate) uri: String,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

// ---------------------------------------------------------------------------
// Server capabilities
// ---------------------------------------------------------------------------

/// Parse server capabilities from an `initialize` result.
///
/// Accepts either the full `InitializeResult` (`{ "capabilities": { .. } }`) or
/// a bare capabilities object, so the parser can also be exercised directly.
/// Provider entries may be `true`, `false`, `null`, or an options object
/// (`{ "triggerCharacters": [..] }`); anything unrecognised simply means "not
/// supported". `textDocumentSync` may be a number or an object and is accepted
/// without affecting these gates (the client always sends full-text changes
/// and a `didSave` notification; see `client`).
pub(crate) fn parse_server_capabilities(result: &Value) -> ServerCapabilities {
    let capabilities = match result.get("capabilities") {
        Some(capabilities) => capabilities,
        None => result,
    };
    let Some(object) = capabilities.as_object() else {
        return ServerCapabilities::default();
    };
    let completion_provider = object.get("completionProvider");
    let completion = matches!(
        completion_provider,
        Some(Value::Object(_)) | Some(Value::Bool(true))
    );
    let completion_trigger_characters = completion_provider
        .and_then(|provider| provider.get("triggerCharacters"))
        .and_then(Value::as_array)
        .map(|characters| {
            characters
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let position_encoding = match object
        .get("positionEncoding")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("utf-8") => PositionEncoding::Utf8,
        Some("utf-32") => PositionEncoding::Utf32,
        // "utf-16", an unknown encoding, or no negotiation all fall back to
        // the LSP default we advertise.
        _ => PositionEncoding::Utf16,
    };
    ServerCapabilities {
        completion,
        completion_trigger_characters,
        hover: provider_enabled(object.get("hoverProvider")),
        definition: provider_enabled(object.get("definitionProvider")),
        formatting: provider_enabled(object.get("documentFormattingProvider")),
        position_encoding,
    }
}

/// Whether a `*Provider` capability entry enables the feature: `true` or an
/// options object enables it; `false`, `null` and absent disable it.
fn provider_enabled(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(enabled)) => *enabled,
        Some(Value::Object(_)) => true,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Parse `textDocument/publishDiagnostics` params. Returns `None` when `uri`
/// is missing or not a string (nothing can be attributed).
pub(crate) fn parse_publish_diagnostics(params: &Value) -> Option<PublishDiagnostics> {
    let object = params.as_object()?;
    let uri = object.get("uri").and_then(Value::as_str)?.to_owned();
    let diagnostics = object
        .get("diagnostics")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_diagnostic).collect())
        .unwrap_or_default();
    Some(PublishDiagnostics { uri, diagnostics })
}

fn parse_diagnostic(value: &Value) -> Option<Diagnostic> {
    let object = value.as_object()?;
    let range = object
        .get("range")
        .and_then(parse_range)
        .unwrap_or_default();
    // LSP allows omitting `severity` and leaves interpretation to the client;
    // the editor shows omitted/unknown severities as errors.
    let severity = match object.get("severity").and_then(Value::as_u64) {
        None => Some(DiagnosticSeverity::Error),
        Some(1) => Some(DiagnosticSeverity::Error),
        Some(2) => Some(DiagnosticSeverity::Warning),
        Some(3) => Some(DiagnosticSeverity::Information),
        Some(4) => Some(DiagnosticSeverity::Hint),
        Some(_) => None,
    };
    let code = match object.get("code") {
        Some(Value::String(code)) => Some(code.clone()),
        Some(Value::Number(code)) => Some(code.to_string()),
        _ => None,
    };
    let source = object
        .get("source")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let message = object
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let related = object
        .get("relatedInformation")
        .map(parse_related_information)
        .unwrap_or_default();
    Some(Diagnostic {
        range,
        severity,
        code,
        source,
        message,
        related,
    })
}

/// Flatten `DiagnosticRelatedInformation[]` into readable lines. A related
/// item with a usable location becomes `"message (path:line)"` (1-based line,
/// matching how the editor reports positions to people); items without a
/// location keep their message only.
fn parse_related_information(value: &Value) -> Vec<String> {
    let mut related = Vec::new();
    let Some(items) = value.as_array() else {
        return related;
    };
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let message = object
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let location = object.get("location");
        let uri = location
            .and_then(|location| location.get("uri"))
            .and_then(Value::as_str);
        let line = location
            .and_then(|location| location.get("range"))
            .and_then(parse_range)
            .map(|range| range.start.line + 1);
        let text = match (uri, line) {
            (Some(uri), Some(line)) => {
                let file = super::uri::uri_to_path(uri)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|| uri.to_owned());
                if message.is_empty() {
                    format!("{file}:{line}")
                } else {
                    format!("{message} ({file}:{line})")
                }
            }
            _ => message.to_owned(),
        };
        if !text.is_empty() {
            related.push(text);
        }
    }
    related
}

// ---------------------------------------------------------------------------
// Completion
// ---------------------------------------------------------------------------

/// Parse a `textDocument/completion` result: `null`, a `CompletionItem[]`, or
/// a `CompletionList`. Item order is preserved; entries without a string
/// `label` are skipped.
pub(crate) fn parse_completion_response(value: &Value) -> Result<Vec<CompletionItem>, String> {
    let items = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items,
        Value::Object(object) => match object.get("items") {
            Some(Value::Array(items)) => items,
            Some(Value::Null) | None => return Ok(Vec::new()),
            Some(other) => {
                return Err(format!(
                    "completion list `items` is not an array (got {})",
                    json_kind(other)
                ));
            }
        },
        other => {
            return Err(format!(
                "completion result is not null, an array or a CompletionList (got {})",
                json_kind(other)
            ));
        }
    };
    Ok(items.iter().filter_map(parse_completion_item).collect())
}

fn parse_completion_item(value: &Value) -> Option<CompletionItem> {
    let object = value.as_object()?;
    let label = object.get("label").and_then(Value::as_str)?.to_owned();
    let kind = object.get("kind").and_then(Value::as_u64).map(clamp_u32);
    let detail = object
        .get("detail")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let documentation = parse_documentation(object.get("documentation"));
    let sort_text = object
        .get("sortText")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let insert_text = object
        .get("insertText")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let insert_text_format = object
        .get("insertTextFormat")
        .and_then(Value::as_u64)
        .map(clamp_u32);
    let text_edit = object.get("textEdit").and_then(parse_completion_text_edit);
    let additional_text_edits = object
        .get("additionalTextEdits")
        .and_then(Value::as_array)
        .map(|edits| edits.iter().filter_map(parse_text_edit).collect())
        .unwrap_or_default();
    let preselect = object
        .get("preselect")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(CompletionItem {
        label,
        kind,
        detail,
        documentation,
        sort_text,
        insert_text,
        insert_text_format,
        text_edit,
        additional_text_edits,
        preselect,
    })
}

/// Completion `documentation` may be a plain string or a `MarkupContent`.
fn parse_documentation(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Object(object) => object
            .get("value")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

/// Completion `textEdit` is either `{ range, newText }` or
/// `{ insert, replace, newText }`; the presence of `range` decides.
fn parse_completion_text_edit(value: &Value) -> Option<CompletionTextEdit> {
    let object = value.as_object()?;
    if object.contains_key("range") {
        parse_text_edit(value).map(CompletionTextEdit::TextEdit)
    } else if object.contains_key("insert") || object.contains_key("replace") {
        let insert = object.get("insert").and_then(parse_range)?;
        let replace = object.get("replace").and_then(parse_range)?;
        let new_text = object.get("newText").and_then(Value::as_str)?.to_owned();
        Some(CompletionTextEdit::InsertReplace(InsertReplaceEdit {
            insert,
            replace,
            new_text,
        }))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Hover
// ---------------------------------------------------------------------------

/// Parse a `textDocument/hover` result: `null` or `{ contents, range? }`.
///
/// `contents` may be a string, a `MarkupContent`, a `MarkedString`
/// (`{ language, value }`) or an array of those; they are flattened into an
/// ordered list of [`HoverContent`] blocks preserving the server's order.
pub(crate) fn parse_hover_response(value: &Value) -> Result<Option<Hover>, String> {
    match value {
        Value::Null => Ok(None),
        Value::Object(object) => {
            let contents = object
                .get("contents")
                .map(parse_hover_contents)
                .unwrap_or_default();
            let range = object.get("range").and_then(parse_range);
            Ok(Some(Hover { contents, range }))
        }
        other => Err(format!(
            "hover result is not null or an object (got {})",
            json_kind(other)
        )),
    }
}

fn parse_hover_contents(value: &Value) -> Vec<HoverContent> {
    match value {
        Value::Array(items) => items.iter().filter_map(parse_hover_content).collect(),
        other => parse_hover_content(other).into_iter().collect(),
    }
}

fn parse_hover_content(value: &Value) -> Option<HoverContent> {
    match value {
        Value::String(text) => Some(HoverContent {
            language: None,
            text: text.clone(),
        }),
        Value::Object(object) => {
            let text = object.get("value").and_then(Value::as_str)?.to_owned();
            // A `MarkedString` object carries `language`; a `MarkupContent`
            // carries `kind` ("markdown"/"plaintext"). Unknown objects with a
            // string `value` are treated as prose.
            let language = object
                .get("language")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(HoverContent { language, text })
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Definition
// ---------------------------------------------------------------------------

/// Parse a `textDocument/definition` result into normalised location links.
///
/// Accepts `null`, a single `Location` (`{ uri, range }`), a `LocationLink`
/// (`{ targetUri, targetRange, targetSelectionRange, .. }`), or an array of
/// either; order is preserved. `Location` entries use their range for both
/// `target_range` and `target_selection_range`. A `LocationLink` without
/// `targetSelectionRange` falls back to its `targetRange`.
pub(crate) fn parse_definition_response(value: &Value) -> Result<Vec<LocationLink>, String> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => {
            let mut links = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                if item.is_null() {
                    continue;
                }
                let Some(link) = parse_location_like(item) else {
                    return Err(format!(
                        "definition result item {index} is neither a Location nor a LocationLink"
                    ));
                };
                links.push(link);
            }
            Ok(links)
        }
        Value::Object(_) => match parse_location_like(value) {
            Some(link) => Ok(vec![link]),
            None => Err(
                "definition result object is neither a Location (`uri`+`range`) nor a LocationLink (`targetUri`+`targetRange`)"
                    .to_owned(),
            ),
        },
        other => Err(format!(
            "definition result is not null, an object or an array (got {})",
            json_kind(other)
        )),
    }
}

fn parse_location_like(value: &Value) -> Option<LocationLink> {
    let object = value.as_object()?;
    if let Some(target_uri) = object.get("targetUri").and_then(Value::as_str) {
        // `targetRange` is required for a LocationLink; `targetSelectionRange`
        // may be absent in practice and falls back to the full target range.
        let target_range = object.get("targetRange").and_then(parse_range)?;
        let target_selection_range = object
            .get("targetSelectionRange")
            .and_then(parse_range)
            .unwrap_or(target_range);
        return Some(LocationLink {
            target_uri: target_uri.to_owned(),
            target_range,
            target_selection_range,
        });
    }
    let uri = object.get("uri").and_then(Value::as_str)?;
    let range = object.get("range").and_then(parse_range)?;
    Some(LocationLink {
        target_uri: uri.to_owned(),
        target_range: range,
        target_selection_range: range,
    })
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

/// Parse a `textDocument/formatting` result: `null`, `[]` or a `TextEdit[]`.
///
/// Each entry must have a valid `range` and a string `newText`; a malformed
/// entry is reported as an error rather than silently dropping part of a
/// formatting pass (the app would otherwise apply a partial format).
pub(crate) fn parse_formatting_response(value: &Value) -> Result<Vec<TextEdit>, String> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => {
            let mut edits = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Some(edit) = parse_text_edit(item) else {
                    return Err(format!(
                        "formatting result item {index} is not a TextEdit (`range` + `newText`)"
                    ));
                };
                edits.push(edit);
            }
            Ok(edits)
        }
        other => Err(format!(
            "formatting result is not null or an array (got {})",
            json_kind(other)
        )),
    }
}

// ---------------------------------------------------------------------------
// Shared primitives
// ---------------------------------------------------------------------------

fn parse_text_edit(value: &Value) -> Option<TextEdit> {
    let object = value.as_object()?;
    let range = object.get("range").and_then(parse_range)?;
    let new_text = object.get("newText").and_then(Value::as_str)?.to_owned();
    Some(TextEdit { range, new_text })
}

fn parse_range(value: &Value) -> Option<Range> {
    let object = value.as_object()?;
    let start = object.get("start").and_then(parse_position)?;
    let end = object.get("end").and_then(parse_position)?;
    Some(Range { start, end })
}

fn parse_position(value: &Value) -> Option<Position> {
    let object = value.as_object()?;
    let line = object.get("line").and_then(Value::as_u64)?;
    let character = object.get("character").and_then(Value::as_u64)?;
    Some(Position {
        line: clamp_u32(line),
        character: clamp_u32(character),
    })
}

/// Saturating conversion for server-provided coordinates; values beyond `u32`
/// clamp instead of wrapping.
fn clamp_u32(value: u64) -> u32 {
    value.min(u32::MAX as u64) as u32
}

/// Short JSON kind name for error messages.
fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests;
