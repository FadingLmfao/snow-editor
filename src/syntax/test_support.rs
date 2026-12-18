//! Shared assertions and helpers for the syntax highlighter tests.
//!
//! Every per-language test module verifies the span contract through
//! [`assert_spans`], and the small `exact` / `assert_plain` / `one` helpers
//! keep the per-language expectations readable. Test-only; compiled out of
//! normal builds.

use crate::syntax::lexer::is_ident_cont;
use crate::syntax::{Highlighter, LineState, TokenKind, TokenSpan};

/// Verify the span contract: sorted, contiguous, non-overlapping, no empty
/// spans, everything on UTF-8 char boundaries, covering the whole line,
/// adjacent kinds merged, and an empty line producing no spans.
pub(super) fn assert_spans(line: &str, spans: &[TokenSpan]) {
    if line.is_empty() {
        assert!(
            spans.is_empty(),
            "empty line must produce no spans, got {spans:?}"
        );
        return;
    }
    assert!(
        !spans.is_empty(),
        "non-empty line {line:?} produced no spans"
    );
    let mut cursor = 0usize;
    for (idx, span) in spans.iter().enumerate() {
        assert!(span.start < span.end, "zero-length span at {idx}: {span:?}");
        assert_eq!(
            span.start, cursor,
            "span {idx} is not contiguous: {spans:?} for {line:?}"
        );
        assert!(
            span.end <= line.len(),
            "span past end of line: {span:?} in {line:?}"
        );
        assert!(
            line.is_char_boundary(span.start),
            "span start is not a char boundary: {span:?} in {line:?}"
        );
        assert!(
            line.is_char_boundary(span.end),
            "span end is not a char boundary: {span:?} in {line:?}"
        );
        cursor = span.end;
    }
    assert_eq!(
        cursor,
        line.len(),
        "spans do not cover the whole line: {spans:?} for {line:?}"
    );
    for pair in spans.windows(2) {
        assert_ne!(
            pair[0].kind, pair[1].kind,
            "adjacent spans of the same kind were not merged: {spans:?}"
        );
    }
}

/// Kind of the span whose text equals `text` exactly (all occurrences must
/// share the same kind).
pub(super) fn exact(line: &str, spans: &[TokenSpan], text: &str) -> TokenKind {
    let mut found: Option<TokenKind> = None;
    for span in spans {
        if &line[span.start..span.end] == text {
            if let Some(previous) = found {
                assert_eq!(
                    previous, span.kind,
                    "same text {text:?} has different kinds in {line:?}: {spans:?}"
                );
            }
            found = Some(span.kind);
        }
    }
    match found {
        Some(kind) => kind,
        None => panic!("no span equal to {text:?} in line {line:?}; spans: {spans:?}"),
    }
}

pub(super) fn assert_exact(line: &str, spans: &[TokenSpan], text: &str, kind: TokenKind) {
    assert_eq!(
        exact(line, spans, text),
        kind,
        "unexpected kind for {text:?} in line {line:?}; spans: {spans:?}"
    );
}

/// Assert that `needle` occurs as plain text: some occurrence of `needle`
/// (bounded by non-identifier characters when it starts/ends with one)
/// lies inside a [`TokenKind::Plain`] span. Plain whitespace, identifiers
/// and unknown symbols are merged into single spans, so exact span matching
/// is not appropriate for them.
pub(super) fn assert_plain(line: &str, spans: &[TokenSpan], needle: &str) {
    let bytes = line.as_bytes();
    let first_word = needle.as_bytes().first().is_some_and(|&b| is_ident_cont(b));
    let last_word = needle.as_bytes().last().is_some_and(|&b| is_ident_cont(b));
    let mut search = 0usize;
    while search <= line.len() {
        let Some(rel) = line[search..].find(needle) else {
            break;
        };
        let start = search + rel;
        let end = start + needle.len();
        let before_ok = !first_word || start == 0 || !is_ident_cont(bytes[start - 1]);
        let after_ok = !last_word || end == line.len() || !is_ident_cont(bytes[end]);
        if before_ok && after_ok {
            for span in spans {
                if span.start <= start && end <= span.end && span.kind == TokenKind::Plain {
                    return;
                }
            }
        }
        let mut next = start + 1;
        while next < line.len() && !line.is_char_boundary(next) {
            next += 1;
        }
        if next <= search {
            next = search + 1;
        }
        search = next;
    }
    panic!("no Plain token {needle:?} in line {line:?}; spans: {spans:?}");
}

/// Run `lines` through the highlighter threading state, checking every
/// line's span invariants.
pub(super) fn highlight_lines(hl: &Highlighter, lines: &[&str]) -> Vec<Vec<TokenSpan>> {
    let mut state = LineState::default();
    let mut out = Vec::with_capacity(lines.len());
    for &line in lines {
        let (spans, next) = hl.highlight_line(line, state);
        assert_spans(line, &spans);
        out.push(spans);
        state = next;
    }
    out
}

/// Highlight a single line from the default state.
pub(super) fn one(hl: &Highlighter, line: &str) -> Vec<TokenSpan> {
    let (spans, _) = hl.highlight_line(line, LineState::default());
    assert_spans(line, &spans);
    spans
}
