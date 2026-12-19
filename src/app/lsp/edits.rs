//! Coordinate conversion and edit application between the editor model and LSP.
//!
//! The editor's [`Position`] counts Unicode scalar values in LF-normalized
//! text, while LSP positions count code units in the encoding negotiated at
//! `initialize` (UTF-16 unless the server insists otherwise). This module is the
//! single conversion boundary for the LSP integration, and it applies LSP
//! `TextEdit`s as one undoable document replacement so completion/formatting
//! never scatter coordinate math or partial undo steps across the app.

use crate::editor::line_ending;
use crate::editor::position;
use crate::editor::{Document, Position, Selection};
use crate::lsp::{
    CompletionItem, Diagnostic, DiagnosticSeverity, PositionEncoding, Range, TextEdit,
};

/// A diagnostic range converted to editor positions for rendering and
/// navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct DiagnosticSpan {
    pub start: Position,
    pub end: Position,
    pub severity: DiagnosticSeverity,
}

/// One LSP text edit resolved to editor positions. `primary` marks the edit
/// whose end receives the caret after a completion is accepted.
#[derive(Clone, Debug)]
pub(super) struct ResolvedEdit {
    pub(super) start: Position,
    pub(super) end: Position,
    pub(super) new_text: String,
    pub(super) primary: bool,
}

/// Convert an LSP position into an editor position, clamped to the document.
pub(super) fn position_from_lsp(
    doc: &Document,
    position: crate::lsp::Position,
    encoding: PositionEncoding,
) -> Position {
    let line_count = doc.line_count().max(1);
    let line = (position.line as usize).min(line_count - 1);
    let line_text = doc.line(line);
    let column = match encoding {
        PositionEncoding::Utf16 => {
            position::column_from_utf16(line_text, position.character as usize)
        }
        PositionEncoding::Utf8 => position::byte_to_column(line_text, position.character as usize),
        PositionEncoding::Utf32 => (position.character as usize).min(line_text.chars().count()),
    };
    Position::new(line, column)
}

/// Convert an editor position into an LSP position in the negotiated encoding.
pub(super) fn position_to_lsp(
    doc: &Document,
    position: Position,
    encoding: PositionEncoding,
) -> crate::lsp::Position {
    let line = position.line.min(doc.line_count().saturating_sub(1));
    let column = position.column.min(doc.line_len(line));
    let line_text = doc.line(line);
    let character = match encoding {
        PositionEncoding::Utf16 => position::column_to_utf16(line_text, column),
        PositionEncoding::Utf8 => position::column_to_byte(line_text, column),
        PositionEncoding::Utf32 => column,
    };
    crate::lsp::Position {
        line: line as u32,
        character: character as u32,
    }
}

/// Convert an LSP range into ordered editor positions.
pub(super) fn range_to_positions(
    doc: &Document,
    range: Range,
    encoding: PositionEncoding,
) -> (Position, Position) {
    let start = position_from_lsp(doc, range.start, encoding);
    let end = position_from_lsp(doc, range.end, encoding);
    if start <= end {
        (start, end)
    } else {
        (end, start)
    }
}

/// Convert diagnostics to editor spans, dropping empty/out-of-order ranges.
pub(super) fn diagnostic_spans(
    doc: &Document,
    diagnostics: &[Diagnostic],
    encoding: PositionEncoding,
) -> Vec<DiagnosticSpan> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            let (start, end) = range_to_positions(doc, diagnostic.range, encoding);
            let severity = diagnostic.severity.unwrap_or(DiagnosticSeverity::Error);
            DiagnosticSpan {
                start,
                end,
                severity,
            }
        })
        .collect()
}

/// Resolve one LSP `TextEdit` to editor positions.
fn resolve_edit(
    doc: &Document,
    edit: &TextEdit,
    encoding: PositionEncoding,
    primary: bool,
) -> ResolvedEdit {
    let (start, end) = range_to_positions(doc, edit.range, encoding);
    ResolvedEdit {
        start,
        end,
        new_text: line_ending::normalize_newlines(&edit.new_text),
        primary,
    }
}

/// Resolve a list of LSP edits, marking `primary_index` as the caret target.
pub(super) fn resolve_edits(
    doc: &Document,
    edits: &[TextEdit],
    encoding: PositionEncoding,
    primary_index: Option<usize>,
) -> Vec<ResolvedEdit> {
    edits
        .iter()
        .enumerate()
        .map(|(index, edit)| resolve_edit(doc, edit, encoding, Some(index) == primary_index))
        .filter(|edit| !(edit.start == edit.end && edit.new_text.is_empty()))
        .collect()
}

/// Build the edits for accepting a completion item: primary edit first, then
/// any additional edits (imports, etc.). Servers that omit `textEdit` get a
/// plain insertion at the caret; snippets are flattened to plain text because
/// the client advertises `snippetSupport: false`.
pub(super) fn completion_edits(
    doc: &Document,
    cursor: Position,
    item: &CompletionItem,
    encoding: PositionEncoding,
) -> Vec<ResolvedEdit> {
    let plain = item.insert_text_format == Some(2);
    let text = |raw: &str| {
        let value = if plain {
            snippet_to_plain(raw)
        } else {
            raw.to_owned()
        };
        line_ending::normalize_newlines(&value)
    };
    let mut edits = Vec::new();
    let primary = match &item.text_edit {
        Some(crate::lsp::CompletionTextEdit::TextEdit(edit)) => ResolvedEdit {
            start: position_from_lsp(doc, edit.range.start, encoding),
            end: position_from_lsp(doc, edit.range.end, encoding),
            new_text: text(&edit.new_text),
            primary: true,
        },
        Some(crate::lsp::CompletionTextEdit::InsertReplace(edit)) => ResolvedEdit {
            start: position_from_lsp(doc, edit.replace.start, encoding),
            end: position_from_lsp(doc, edit.replace.end, encoding),
            new_text: text(&edit.new_text),
            primary: true,
        },
        None => {
            let raw = item.insert_text.as_deref().unwrap_or(&item.label);
            ResolvedEdit {
                start: cursor,
                end: cursor,
                new_text: text(raw),
                primary: true,
            }
        }
    };
    edits.push(primary);
    for extra in &item.additional_text_edits {
        let resolved = resolve_edit(doc, extra, encoding, false);
        if !(resolved.start == resolved.end && resolved.new_text.is_empty()) {
            edits.push(resolved);
        }
    }
    edits
}

/// Apply resolved edits to `doc` as a single undoable replacement.
///
/// Edits are applied in document order; overlapping edits (which a conforming
/// server does not send) are skipped rather than corrupting the text. When an
/// edit is marked `primary`, the caret lands at the end of its inserted text in
/// the new document; otherwise the previous selection is restored (clamped).
/// Returns `true` when the document changed.
pub(super) fn apply_edits(doc: &mut Document, edits: &[ResolvedEdit]) -> bool {
    if edits.is_empty() {
        return false;
    }
    let mut ordered: Vec<&ResolvedEdit> = edits.iter().collect();
    ordered.sort_by_key(|edit| (edit.start, edit.end));
    let old_text = doc.text().to_owned();
    let old_selection = doc.selection();
    let mut new_text = String::with_capacity(old_text.len() + 64);
    let mut cursor_byte: Option<usize> = None;
    let mut last_byte = 0usize;
    for edit in ordered {
        let start = doc.position_to_byte(edit.start);
        let end = doc.position_to_byte(edit.end);
        if start < last_byte {
            // Overlapping edit; ignore it instead of producing invalid text.
            continue;
        }
        new_text.push_str(&old_text[last_byte..start]);
        let new_start = new_text.len();
        new_text.push_str(&edit.new_text);
        if edit.primary {
            cursor_byte = Some(new_start + edit.new_text.len());
        }
        last_byte = end;
    }
    if last_byte < old_text.len() {
        new_text.push_str(&old_text[last_byte..]);
    }
    if new_text == old_text {
        return false;
    }
    let end = doc.end_position();
    let changed = doc.replace_text_range(Position::ZERO, end, &new_text);
    if changed {
        if let Some(byte) = cursor_byte {
            doc.set_cursor(position::byte_offset_to_position(&new_text, byte), false);
        } else {
            doc.set_selection(old_selection.anchor, old_selection.head);
        }
    }
    changed
}

/// Apply a full-document replacement while keeping the caret on the same
/// (clamped) location; used by format document / format on save where mapping
/// every edit through a moving cursor is not worth the complexity.
pub(super) fn apply_format_edits(doc: &mut Document, edits: &[ResolvedEdit]) -> bool {
    let selection = doc.selection();
    let changed = apply_edits(doc, edits);
    if changed {
        doc.set_selection(selection.anchor, selection.head);
        // If the caret was inside the changed region, keep it valid and inside
        // the document rather than panicking on an out-of-range column.
        let cursor = doc.cursor();
        doc.set_cursor(cursor, false);
    }
    changed
}

/// Flatten a VS Code-style snippet into plain text by removing placeholders and
/// keeping default values (`${1:name}` -> `name`). Advertising
/// `snippetSupport: false` should mean servers never send these, but flattening
/// protects against servers that ignore the capability.
fn snippet_to_plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '$' => match chars.peek().copied() {
                Some('{') => {
                    chars.next();
                    let mut body = String::new();
                    for next in chars.by_ref() {
                        if next == '}' {
                            break;
                        }
                        body.push(next);
                    }
                    if let Some((_, default)) = body.split_once(':') {
                        out.push_str(default);
                    }
                }
                Some(next) if next.is_ascii_digit() => {
                    chars.next();
                }
                _ => out.push('$'),
            },
            other => out.push(other),
        }
    }
    out
}

/// Whether an editor position lies within `span` (end exclusive, except for
/// zero-width spans where the start is included).
pub(super) fn span_contains(span: &DiagnosticSpan, position: Position) -> bool {
    if span.start == span.end {
        position == span.start
    } else {
        position >= span.start && position < span.end
    }
}

/// Convenience for tests and callers that need the selection represented by a
/// span.
#[allow(dead_code)]
pub(super) fn span_selection(span: &DiagnosticSpan) -> Selection {
    Selection::new(span.start, span.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::{CompletionTextEdit, InsertReplaceEdit};

    fn doc(text: &str) -> Document {
        Document::from_text(text)
    }

    #[test]
    fn lsp_positions_round_trip_across_encodings() {
        let text = "let x = \"héllo 😀\";\nsecond 中 line\n";
        let d = doc(text);
        for encoding in [
            PositionEncoding::Utf16,
            PositionEncoding::Utf8,
            PositionEncoding::Utf32,
        ] {
            for (line, column) in [(0, 0), (0, 9), (0, 16), (1, 7), (1, 9), (2, 0)] {
                let position = Position::new(line, column);
                let lsp_position = position_to_lsp(&d, position, encoding);
                let round_trip = position_from_lsp(&d, lsp_position, encoding);
                assert_eq!(round_trip, position, "{encoding:?} {position:?}");
            }
        }
    }

    #[test]
    fn emoji_is_two_utf16_units_and_four_utf8_bytes() {
        let d = doc("a😀b");
        let after_emoji = Position::new(0, 2);
        assert_eq!(
            position_to_lsp(&d, after_emoji, PositionEncoding::Utf16),
            crate::lsp::Position {
                line: 0,
                character: 3
            }
        );
        assert_eq!(
            position_to_lsp(&d, after_emoji, PositionEncoding::Utf8),
            crate::lsp::Position {
                line: 0,
                character: 5
            }
        );
        assert_eq!(
            position_to_lsp(&d, after_emoji, PositionEncoding::Utf32),
            crate::lsp::Position {
                line: 0,
                character: 2
            }
        );
    }

    #[test]
    fn out_of_range_positions_clamp() {
        let d = doc("abc\ndef");
        let pos = position_from_lsp(
            &d,
            crate::lsp::Position {
                line: 99,
                character: 99,
            },
            PositionEncoding::Utf16,
        );
        assert_eq!(pos, Position::new(1, 3));
    }

    #[test]
    fn completion_text_edit_replaces_range_and_places_caret() {
        let mut d = doc("fn main() {}\n");
        let item = CompletionItem {
            label: "println!".to_owned(),
            text_edit: Some(CompletionTextEdit::TextEdit(TextEdit {
                range: Range {
                    start: crate::lsp::Position {
                        line: 0,
                        character: 3,
                    },
                    end: crate::lsp::Position {
                        line: 0,
                        character: 7,
                    },
                },
                new_text: "println!".to_owned(),
            })),
            ..CompletionItem::default()
        };
        let cursor = Position::new(0, 7);
        let edits = completion_edits(&d, cursor, &item, PositionEncoding::Utf16);
        assert!(apply_edits(&mut d, &edits));
        assert_eq!(d.text(), "fn println!() {}\n");
        assert_eq!(d.cursor(), Position::new(0, 11));
    }

    #[test]
    fn completion_without_text_edit_inserts_at_caret() {
        let mut d = doc("foo\n");
        let item = CompletionItem {
            label: "bar".to_owned(),
            ..CompletionItem::default()
        };
        let edits = completion_edits(&d, Position::new(0, 3), &item, PositionEncoding::Utf16);
        assert!(apply_edits(&mut d, &edits));
        assert_eq!(d.text(), "foobar\n");
        assert_eq!(d.cursor(), Position::new(0, 6));
    }

    #[test]
    fn completion_applies_additional_edits_and_snippet_defaults() {
        let mut d = doc("fn main() {\n}\n");
        let item = CompletionItem {
            label: "todo".to_owned(),
            insert_text: Some("todo!(${1:message})".to_owned()),
            insert_text_format: Some(2),
            additional_text_edits: vec![TextEdit {
                range: Range {
                    start: crate::lsp::Position {
                        line: 0,
                        character: 0,
                    },
                    end: crate::lsp::Position {
                        line: 0,
                        character: 0,
                    },
                },
                new_text: "use todo::todo;\n".to_owned(),
            }],
            ..CompletionItem::default()
        };
        let cursor = Position::new(1, 0);
        let edits = completion_edits(&d, cursor, &item, PositionEncoding::Utf16);
        assert!(apply_edits(&mut d, &edits));
        // The caret sits at the start of the line holding `}`; inserting there
        // puts the completion before the brace (the server would supply an edit
        // range/newline if it wanted a new line).
        assert_eq!(d.text(), "use todo::todo;\nfn main() {\ntodo!(message)}\n");
        assert_eq!(d.cursor(), Position::new(2, 14));
    }

    #[test]
    fn insert_replace_edit_uses_replace_range() {
        let mut d = doc("foo bar");
        let item = CompletionItem {
            label: "baz".to_owned(),
            text_edit: Some(CompletionTextEdit::InsertReplace(InsertReplaceEdit {
                insert: Range {
                    start: crate::lsp::Position {
                        line: 0,
                        character: 4,
                    },
                    end: crate::lsp::Position {
                        line: 0,
                        character: 4,
                    },
                },
                replace: Range {
                    start: crate::lsp::Position {
                        line: 0,
                        character: 4,
                    },
                    end: crate::lsp::Position {
                        line: 0,
                        character: 7,
                    },
                },
                new_text: "baz".to_owned(),
            })),
            ..CompletionItem::default()
        };
        let edits = completion_edits(&d, Position::new(0, 7), &item, PositionEncoding::Utf16);
        assert!(apply_edits(&mut d, &edits));
        assert_eq!(d.text(), "foo baz");
        assert_eq!(d.cursor(), Position::new(0, 7));
    }

    #[test]
    fn format_edits_are_one_undo_step_and_restore_the_selection() {
        let mut d = doc("fn  main( ) {\nlet  x=1;\n}\n");
        d.set_cursor(Position::new(1, 5), false);
        let edits = resolve_edits(
            &d,
            &[
                TextEdit {
                    range: Range {
                        start: crate::lsp::Position {
                            line: 0,
                            character: 2,
                        },
                        end: crate::lsp::Position {
                            line: 0,
                            character: 4,
                        },
                    },
                    new_text: " ".to_owned(),
                },
                TextEdit {
                    range: Range {
                        start: crate::lsp::Position {
                            line: 1,
                            character: 0,
                        },
                        end: crate::lsp::Position {
                            line: 1,
                            character: 0,
                        },
                    },
                    new_text: "    ".to_owned(),
                },
            ],
            PositionEncoding::Utf16,
            None,
        );
        assert!(apply_format_edits(&mut d, &edits));
        assert_eq!(d.text(), "fn main( ) {\n    let  x=1;\n}\n");
        assert_eq!(d.cursor(), Position::new(1, 5));
        assert!(d.undo());
        assert_eq!(d.text(), "fn  main( ) {\nlet  x=1;\n}\n");
        assert_eq!(d.cursor(), Position::new(1, 5));
    }

    #[test]
    fn diagnostic_spans_convert_ranges_and_default_severity() {
        let d = doc("abcdef\n");
        let diagnostics = vec![Diagnostic {
            range: Range {
                start: crate::lsp::Position {
                    line: 0,
                    character: 1,
                },
                end: crate::lsp::Position {
                    line: 0,
                    character: 4,
                },
            },
            severity: None,
            ..Diagnostic::default()
        }];
        let spans = diagnostic_spans(&d, &diagnostics, PositionEncoding::Utf16);
        assert_eq!(
            spans,
            vec![DiagnosticSpan {
                start: Position::new(0, 1),
                end: Position::new(0, 4),
                severity: DiagnosticSeverity::Error,
            }]
        );
        assert!(span_contains(&spans[0], Position::new(0, 2)));
        assert!(!span_contains(&spans[0], Position::new(0, 4)));
    }

    #[test]
    fn snippet_flattening_handles_placeholders_and_escapes() {
        assert_eq!(snippet_to_plain("todo!(${1:message})"), "todo!(message)");
        assert_eq!(snippet_to_plain("$0"), "");
        assert_eq!(snippet_to_plain("${1}foo$2"), "foo");
        assert_eq!(snippet_to_plain("price \\$5"), "price $5");
    }
}
