//! Shared lexical primitives for the hand-written highlighter.
//!
//! This module owns the byte-level scanners (identifiers, numbers, quoted
//! strings, block comments, ...), the small character-class helpers and
//! [`Ctx`], the span collector that enforces the contiguous/merged span
//! contract documented on [`TokenSpan`]. The language lexers in `highlight`
//! compose these helpers instead of duplicating scanning logic.
//!
//! Everything here is `pub(super)`: shared across `syntax::highlight` and its
//! language modules, but private to the `syntax` domain.

use crate::syntax::token::{TokenKind, TokenSpan};

// ---------------------------------------------------------------------------
// Character classes and small helpers
// ---------------------------------------------------------------------------

/// Width in bytes of the UTF-8 sequence starting with `b`.
#[inline]
pub(super) const fn utf8_width(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b & 0xE0 == 0xC0 {
        2
    } else if b & 0xF0 == 0xE0 {
        3
    } else if b & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

/// Bytes that may start an identifier: ASCII letters, `_` and any non-ASCII
/// byte (so unicode identifiers are consumed as a whole by [`scan_ident`]).
#[inline]
pub(super) fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// Bytes that may continue an identifier.
#[inline]
pub(super) fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// `true` for ALL_CAPS constant-style names such as `MAX_LEN` or `HTTP2`.
///
/// Single capital letters (`T`) are treated as type names instead, and `_` /
/// `__` alone are not constants.
pub(super) fn is_const_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let mut has_upper = false;
    for &c in bytes {
        if c == b'_' || c.is_ascii_digit() {
            continue;
        }
        if c.is_ascii_uppercase() {
            has_upper = true;
            continue;
        }
        return false;
    }
    has_upper
}

/// `true` for PascalCase type names (`String`, `Widget`, `T`).
pub(super) fn is_type_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_uppercase() {
        return false;
    }
    // ALL_CAPS names (`MAX_LEN`) are constants rather than types; the caller
    // checks `is_const_name` first anyway, but keep the helpers consistent.
    !is_const_name(s)
}

/// Classify a single ASCII symbol byte into an operator or punctuation kind.
/// Runs of the same kind are merged by [`Ctx::push`], so `==` and `::` come out
/// as single spans.
pub(super) fn classify_symbol(b: u8) -> TokenKind {
    match b {
        b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^'
        | b'~' | b'?' | b'@' | b'#' | b'$' => TokenKind::Operator,
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' | b'.' => {
            TokenKind::Punctuation
        }
        _ => TokenKind::Plain,
    }
}

/// Skip spaces, tabs and carriage returns starting at `i`.
#[inline]
pub(super) fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    let n = bytes.len();
    while i < n && matches!(bytes[i], b' ' | b'\t' | b'\r') {
        i += 1;
    }
    i
}

/// Index of the first byte at or after `i` that is not horizontal whitespace.
#[inline]
pub(super) fn next_non_ws(bytes: &[u8], i: usize) -> Option<usize> {
    let j = skip_ws(bytes, i);
    if j < bytes.len() { Some(j) } else { None }
}

/// Find the first occurrence of `needle` at or after `from`.
pub(super) fn find_byte(bytes: &[u8], from: usize, needle: u8) -> Option<usize> {
    if from >= bytes.len() {
        return None;
    }
    bytes[from..]
        .iter()
        .position(|&b| b == needle)
        .map(|p| p + from)
}

/// Find the first occurrence of the byte string `needle` at or after `from`.
pub(super) fn find_seq(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= bytes.len() {
        return None;
    }
    let hay = &bytes[from..];
    if hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

// ---------------------------------------------------------------------------
// Shared scanners
// ---------------------------------------------------------------------------

/// Scan an identifier starting at `start` (which must be a boundary and an
/// identifier start byte). Consumes whole UTF-8 characters, so the returned
/// index is always a character boundary.
pub(super) fn scan_ident(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Like [`scan_ident`] but also allows `$` (JavaScript/TypeScript identifiers).
pub(super) fn scan_ident_js(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Scan a numeric literal starting at `start` (which points at a digit).
///
/// Handles `0x`/`0b`/`0o` prefixes, decimal fractions (only when the `.` is
/// followed by a digit, so `0..10` is not swallowed), exponents, `_` separators
/// and type/unit suffixes (`u32`, `f64`, `px`, ...).
pub(super) fn number_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    if start >= n {
        return start;
    }
    let mut i = start;
    let first = bytes[i];
    if first == b'0'
        && matches!(
            bytes.get(i + 1).copied(),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        i += 2;
        while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if i < n
        && bytes[i] == b'.'
        && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit())
    {
        i += 1;
        while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if i < n && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < n && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        if j < n && bytes[j].is_ascii_digit() {
            i = j;
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
    }
    // Suffixes such as `u32`, `f64`, `ULL`, `px` or Python's `j`.
    while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

/// Scan a quoted literal starting at `start` (the opening quote). Backslash
/// escapes are honoured. Returns the index just past the closing quote, or the
/// end of the line if the literal is unterminated.
pub(super) fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == quote {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Like [`scan_quoted`] but with no escape processing (shell single quotes,
/// TOML literal strings, Go raw strings).
pub(super) fn scan_quoted_plain(bytes: &[u8], start: usize, quote: u8) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan for the closing delimiter of a triple-quoted block whose content starts
/// at `from`. Returns `(end, closed)` where `end` is just past the closing
/// delimiter, or the end of the line when unclosed.
///
/// When `allow_escape` is set, a backslash escapes the following byte so
/// `\"""` does not close a Python docstring while `\\` still allows the
/// following `"""` to close it.
pub(super) fn scan_triple_body(
    bytes: &[u8],
    from: usize,
    quote: u8,
    allow_escape: bool,
) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    let mut run = 0u8;
    while i < n {
        let b = bytes[i];
        if allow_escape && b == b'\\' {
            i += 2;
            run = 0;
            continue;
        }
        if b == quote {
            run += 1;
            if run == 3 {
                return (i + 1, true);
            }
            i += 1;
            continue;
        }
        run = 0;
        i += 1;
    }
    (n, false)
}

/// Scan a JavaScript/TypeScript template literal body starting at `from` (just
/// after the opening backtick). Escaped backticks do not close the literal;
/// `${ ... }` interpolations are treated as part of the string.
pub(super) fn scan_js_template(bytes: &[u8], from: usize) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'`' {
            return (i + 1, true);
        }
        i += 1;
    }
    (n, false)
}

/// Scan a shell backtick command substitution starting at the opening backtick.
pub(super) fn scan_backtick(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'`' {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan the body of a Rust raw string starting just after the opening quote.
/// A raw string is closed by `"` followed by exactly `hashes` `#` characters.
pub(super) fn scan_raw_body(bytes: &[u8], from: usize, hashes: usize) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        if bytes[i] == b'"' {
            let mut j = i + 1;
            let mut k = 0;
            while k < hashes && j < n && bytes[j] == b'#' {
                j += 1;
                k += 1;
            }
            if k == hashes {
                return (j, true);
            }
        }
        i += 1;
    }
    (n, false)
}

/// Continue scanning a block comment from `from` (just after an opening `/*` or
/// the start of a continuation line).
///
/// `depth` starts at the current nesting depth (1 for a fresh comment). Nested
/// `/*` only increases the depth when `nested` is true (Rust). Returns
/// `(end, closed)`; when unclosed, `depth` holds the remaining nesting depth.
pub(super) fn scan_block_comment(
    bytes: &[u8],
    from: usize,
    nested: bool,
    depth: &mut u8,
) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        let b = bytes[i];
        if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            *depth = depth.saturating_sub(1);
            if *depth == 0 {
                return (i, true);
            }
            continue;
        }
        if nested && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            *depth = depth.saturating_add(1);
            i += 2;
            continue;
        }
        i += 1;
    }
    (n, false)
}

// ---------------------------------------------------------------------------
// Span collector
// ---------------------------------------------------------------------------

/// Accumulates spans for one line, merging adjacent spans of the same kind so
/// the result is contiguous and gap-free.
pub(super) struct Ctx<'a> {
    pub(super) line: &'a str,
    pub(super) bytes: &'a [u8],
    pub(super) out: Vec<TokenSpan>,
}

impl<'a> Ctx<'a> {
    pub(super) fn new(line: &'a str) -> Self {
        // A rough token-per-three-bytes heuristic avoids most reallocations
        // while staying tame for very long lines.
        let capacity = (line.len() / 3 + 8).min(4096);
        Self {
            line,
            bytes: line.as_bytes(),
            out: Vec::with_capacity(capacity),
        }
    }

    #[inline]
    pub(super) fn push(&mut self, start: usize, end: usize, kind: TokenKind) {
        if start >= end {
            return;
        }
        if let Some(last) = self.out.last_mut()
            && last.end == start
            && last.kind == kind
        {
            last.end = end;
            return;
        }
        self.out.push(TokenSpan { start, end, kind });
    }

    #[inline]
    pub(super) fn starts_with(&self, at: usize, pat: &[u8]) -> bool {
        self.bytes.get(at..).is_some_and(|s| s.starts_with(pat))
    }
}

/// Debug-only verification of the span contract. Compiled out in release.
#[cfg(debug_assertions)]
pub(super) fn debug_check_spans(line: &str, spans: &[TokenSpan]) {
    if line.is_empty() {
        debug_assert!(spans.is_empty(), "empty line produced spans: {spans:?}");
        return;
    }
    debug_assert!(!spans.is_empty(), "non-empty line produced no spans");
    let mut cursor = 0usize;
    for span in spans {
        debug_assert_eq!(span.start, cursor, "span gap/overlap in {spans:?}");
        debug_assert!(span.start < span.end, "zero-length span {span:?}");
        debug_assert!(
            line.is_char_boundary(span.start) && line.is_char_boundary(span.end),
            "span {span:?} splits a UTF-8 character of {line:?}"
        );
        cursor = span.end;
    }
    debug_assert_eq!(cursor, line.len(), "spans do not cover the whole line");
}
