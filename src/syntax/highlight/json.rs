//! Lexer for JSON (and the JSON-with-comments / JSON5-style extensions that
//! are detected as JSON): strings, object keys, numbers and literals.

use crate::syntax::lexer::{
    Ctx, classify_symbol, is_ident_start, next_non_ws, number_end, scan_ident, scan_quoted, skip_ws,
};
use crate::syntax::token::TokenKind;

use super::state::LineState;

pub(super) fn lex_json(ctx: &mut Ctx<'_>) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            i = skip_ws(bytes, i);
            ctx.push(start, i, TokenKind::Plain);
            continue;
        }
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"');
            // A string followed by `:` is an object key.
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'-' || b.is_ascii_digit() {
            let negative = b == b'-';
            if negative && !matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()) {
                ctx.push(i, i + 1, TokenKind::Operator);
                i += 1;
                continue;
            }
            let start = if negative { i + 1 } else { i };
            let end = number_end(bytes, start).max(start + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let end = scan_ident(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = match word {
                "true" | "false" | "null" => TokenKind::Constant,
                _ => TokenKind::Plain,
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        i += 1;
    }
    LineState::default()
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, TokenKind};

    // ----- JSON -----

    #[test]
    fn json_keys_literals_and_numbers() {
        let hl = Highlighter::new(Language::Json);
        let line = r#"{"key": "value", "num": 12, "neg": -3.5, "exp": 1e10, "ok": true, "no": null, "arr": [1, 2]}"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""key""#, TokenKind::Property);
        assert_exact(line, &spans, r#""value""#, TokenKind::String);
        assert_exact(line, &spans, r#""num""#, TokenKind::Property);
        assert_exact(line, &spans, "12", TokenKind::Number);
        assert_exact(line, &spans, r#""neg""#, TokenKind::Property);
        assert_exact(line, &spans, "-3.5", TokenKind::Number);
        assert_exact(line, &spans, r#""exp""#, TokenKind::Property);
        assert_exact(line, &spans, "1e10", TokenKind::Number);
        assert_exact(line, &spans, r#""ok""#, TokenKind::Property);
        assert_exact(line, &spans, "true", TokenKind::Constant);
        assert_exact(line, &spans, r#""no""#, TokenKind::Property);
        assert_exact(line, &spans, "null", TokenKind::Constant);
        assert_exact(line, &spans, r#""arr""#, TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_exact(line, &spans, "2", TokenKind::Number);

        let line = r#"["a", "b"]"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""a""#, TokenKind::String);
        assert_exact(line, &spans, r#""b""#, TokenKind::String);

        let line = r#"{"nested": {"inner": [true, false, null]}}"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""nested""#, TokenKind::Property);
        assert_exact(line, &spans, r#""inner""#, TokenKind::Property);
        assert_exact(line, &spans, "true", TokenKind::Constant);
        assert_exact(line, &spans, "false", TokenKind::Constant);
        assert_exact(line, &spans, "null", TokenKind::Constant);
    }
}
