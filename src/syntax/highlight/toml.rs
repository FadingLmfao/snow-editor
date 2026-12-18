//! Lexer for TOML: table headers, dotted/quoted keys, strings, numbers,
//! dates, inline tables and the multi-line string states.

use crate::syntax::keywords::is_toml_literal;
use crate::syntax::lexer::{
    Ctx, classify_symbol, find_seq, is_ident_start, next_non_ws, number_end, scan_quoted,
    scan_quoted_plain, scan_triple_body, skip_ws, utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::{LineState, MlStr};

fn is_toml_bare_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b >= 0x80
}

/// Scan a TOML bare-key segment (letters, digits, `_`, `-`).
fn scan_toml_word(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n && is_toml_bare_key_char(bytes[i]) {
        i += 1;
    }
    i
}

/// If the identifier chain starting at `start` (`a`, `a.b`, `a . b.c`) is
/// followed by `=`, return the end of the last identifier; otherwise `None`.
fn toml_key_chain_end(bytes: &[u8], start: usize) -> Option<usize> {
    let n = bytes.len();
    let mut end = scan_toml_word(bytes, start);
    loop {
        let mut k = skip_ws(bytes, end);
        if bytes.get(k) == Some(&b'.') {
            k = skip_ws(bytes, k + 1);
            if k < n && is_toml_bare_key_char(bytes[k]) {
                end = scan_toml_word(bytes, k);
                continue;
            }
            return None;
        }
        if bytes.get(k) == Some(&b'=') {
            return Some(end);
        }
        return None;
    }
}

/// Scan a TOML number or date/time literal starting at `start`. Dates
/// (`1979-05-27T07:32:00Z`) and local times (`07:32:00`) are emitted as
/// [`TokenKind::Number`] as well.
fn toml_number_or_date_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let signed_start = matches!(bytes.get(start).copied(), Some(b'+' | b'-'));
    let d0 = if signed_start { start + 1 } else { start };
    if d0 >= n || !bytes[d0].is_ascii_digit() {
        return start + 1;
    }
    let mut d = d0;
    while d < n && bytes[d].is_ascii_digit() {
        d += 1;
    }
    let count = d - d0;
    if !signed_start && count == 4 && bytes.get(d) == Some(&b'-') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    if count == 2 && bytes.get(d) == Some(&b':') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    let end = number_end(bytes, d0);
    end.max(start + 1)
}

pub(super) fn lex_toml(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;

    // Continue a multi-line string from the previous line.
    match state.ml {
        MlStr::TomlBasic => {
            let (end, closed) = scan_triple_body(bytes, 0, b'"', true);
            ctx.push(0, end, TokenKind::String);
            if !closed {
                return LineState {
                    ml: MlStr::TomlBasic,
                    ..Default::default()
                };
            }
            i = end;
        }
        MlStr::TomlLiteral => {
            let (end, closed) = scan_triple_body(bytes, 0, b'\'', false);
            ctx.push(0, end, TokenKind::String);
            if !closed {
                return LineState {
                    ml: MlStr::TomlLiteral,
                    ..Default::default()
                };
            }
            i = end;
        }
        _ => {}
    }

    let mut st = LineState::default();
    let mut line_start = i == 0;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        let was_line_start = std::mem::take(&mut line_start);

        if b == b'#' {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }

        // `[table]` / `[[array]]` header at the start of the line.
        if was_line_start && b == b'[' {
            let double = bytes.get(i + 1) == Some(&b'[');
            let (search_from, close): (usize, &[u8]) = if double {
                (i + 2, b"]]")
            } else {
                (i + 1, b"]")
            };
            if let Some(pos) = find_seq(bytes, search_from, close) {
                let end = pos + close.len();
                ctx.push(i, end, TokenKind::Type);
                i = end;
                continue;
            }
            ctx.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
            continue;
        }

        if b == b'"' {
            if ctx.starts_with(i, b"\"\"\"") {
                let (end, closed) = scan_triple_body(bytes, i + 3, b'"', true);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = MlStr::TomlBasic;
                    break;
                }
                continue;
            }
            let end = scan_quoted(bytes, i, b'"');
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b'=') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'\'' {
            if ctx.starts_with(i, b"'''") {
                let (end, closed) = scan_triple_body(bytes, i + 3, b'\'', false);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = MlStr::TomlLiteral;
                    break;
                }
                continue;
            }
            let end = scan_quoted_plain(bytes, i, b'\'');
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b'=') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }

        // Bare key (single or dotted), otherwise a bare value word.
        if is_ident_start(b) {
            if let Some(key_end) = toml_key_chain_end(bytes, i) {
                ctx.push(i, key_end, TokenKind::Property);
                i = key_end;
                continue;
            }
            let end = scan_toml_word(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = if is_toml_literal(word) {
                TokenKind::Constant
            } else {
                TokenKind::Plain
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }

        if b.is_ascii_digit()
            || (matches!(b, b'+' | b'-')
                && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
        {
            let end = toml_number_or_date_end(bytes, i).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }

        if b >= 0x80 {
            let width = utf8_width(b).min(n - i).max(1);
            ctx.push(i, i + width, TokenKind::Plain);
            i += width;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        i += 1;
    }
    st
}

#[cfg(test)]
mod tests {
    use crate::syntax::highlight::state::MlStr;
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, LineState, TokenKind};

    // ----- TOML -----

    #[test]
    fn toml_tables_keys_strings_and_numbers() {
        let hl = Highlighter::new(Language::Toml);
        let lines = [
            "[package]",
            "name = \"snow\" # comment",
            "version = \"0.1.0\"",
            "enabled = true",
            "count = 42",
            "dotted.key = 1.5",
            "\"quoted key\" = 'literal \\n'",
            "when = 1979-05-27T07:32:00Z",
            "multi = \"\"\"line one",
            "still string\"\"\"",
            "[[bin]]",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_exact(lines[0], &spans[0], "[package]", TokenKind::Type);
        assert_exact(lines[1], &spans[1], "name", TokenKind::Property);
        assert_exact(lines[1], &spans[1], "=", TokenKind::Operator);
        assert_exact(lines[1], &spans[1], "\"snow\"", TokenKind::String);
        assert_exact(lines[1], &spans[1], "# comment", TokenKind::Comment);
        assert_exact(lines[2], &spans[2], "version", TokenKind::Property);
        assert_exact(lines[2], &spans[2], "\"0.1.0\"", TokenKind::String);
        assert_exact(lines[3], &spans[3], "enabled", TokenKind::Property);
        assert_exact(lines[3], &spans[3], "true", TokenKind::Constant);
        assert_exact(lines[4], &spans[4], "count", TokenKind::Property);
        assert_exact(lines[4], &spans[4], "42", TokenKind::Number);
        assert_exact(lines[5], &spans[5], "dotted.key", TokenKind::Property);
        assert_exact(lines[5], &spans[5], "=", TokenKind::Operator);
        assert_exact(lines[5], &spans[5], "1.5", TokenKind::Number);
        assert_exact(lines[6], &spans[6], "\"quoted key\"", TokenKind::Property);
        assert_exact(lines[6], &spans[6], "=", TokenKind::Operator);
        assert_exact(lines[6], &spans[6], "'literal \\n'", TokenKind::String);
        assert_exact(lines[7], &spans[7], "when", TokenKind::Property);
        assert_exact(
            lines[7],
            &spans[7],
            "1979-05-27T07:32:00Z",
            TokenKind::Number,
        );
        assert_exact(lines[8], &spans[8], "multi", TokenKind::Property);
        assert_exact(lines[8], &spans[8], "\"\"\"line one", TokenKind::String);
        assert_exact(lines[9], &spans[9], "still string\"\"\"", TokenKind::String);
        assert_exact(lines[10], &spans[10], "[[bin]]", TokenKind::Type);
    }

    #[test]
    fn toml_multiline_state_and_inline_tables() {
        let hl = Highlighter::new(Language::Toml);
        let (spans, state) = hl.highlight_line("a = \"\"\"open", LineState::default());
        assert_spans("a = \"\"\"open", &spans);
        assert_eq!(state.ml, MlStr::TomlBasic);
        let line = "close\"\"\"";
        let (spans, state) = hl.highlight_line(line, state);
        assert_spans(line, &spans);
        assert_eq!(state, LineState::default());
        assert_exact(line, &spans, "close\"\"\"", TokenKind::String);

        let line = "point = { x = 1, y = 2 }";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "point", TokenKind::Property);
        assert_exact(line, &spans, "x", TokenKind::Property);
        assert_exact(line, &spans, "y", TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_exact(line, &spans, "2", TokenKind::Number);

        // `[` in a value is punctuation, not a table header.
        let line = "list = [1, 2, 3]";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "list", TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_eq!(exact(line, &spans, "["), TokenKind::Punctuation);
    }
}
