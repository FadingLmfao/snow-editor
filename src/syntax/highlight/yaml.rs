//! Lexer for YAML: document markers, comments, keys, scalars, anchors/aliases
//! and YAML 1.1 boolean/null literals.

use crate::syntax::keywords::is_yaml_literal;
use crate::syntax::lexer::{
    Ctx, classify_symbol, is_const_name, is_ident_start, number_end, scan_quoted, skip_ws,
    utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::LineState;

/// Scan a YAML plain word (bare key or scalar). Stops at whitespace and at the
/// ASCII characters that start YAML indicators or flow collections; `-` and `.`
/// and `/` are allowed inside so keys like `my-key` stay one token.
fn scan_yaml_word(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b == b' '
            || b == b'\t'
            || b == b'\r'
            || matches!(
                b,
                b':' | b','
                    | b'['
                    | b']'
                    | b'{'
                    | b'}'
                    | b'#'
                    | b'&'
                    | b'*'
                    | b'!'
                    | b'|'
                    | b'>'
                    | b'"'
                    | b'\''
                    | b'%'
                    | b'@'
                    | b'`'
                    | b'?'
            )
        {
            break;
        }
        i += 1;
    }
    i
}

/// `true` when the token ending at `end` is followed by `:` and something that
/// makes it a mapping key (`key:`, `key: value`, `{key: value}`).
fn yaml_is_key_end(bytes: &[u8], end: usize) -> bool {
    let j = skip_ws(bytes, end);
    if bytes.get(j) != Some(&b':') {
        return false;
    }
    matches!(
        bytes.get(j + 1).copied(),
        None | Some(b' ' | b'\t' | b'\r' | b',' | b']' | b'}' | b'#')
    )
}

/// YAML single-quoted scalar (`''` escapes a quote).
fn scan_yaml_single(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan a YAML number, date or time literal.
fn yaml_number_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let signed = matches!(bytes.get(start).copied(), Some(b'+' | b'-'));
    let d0 = if signed { start + 1 } else { start };
    if d0 >= n || !bytes[d0].is_ascii_digit() {
        return start + 1;
    }
    let mut d = d0;
    while d < n && bytes[d].is_ascii_digit() {
        d += 1;
    }
    let count = d - d0;
    if !signed && count == 4 && bytes.get(d) == Some(&b'-') {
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

pub(super) fn lex_yaml(ctx: &mut Ctx<'_>) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        // `#` starts a comment only at the start of a line or after whitespace.
        if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t')) {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"');
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'\'' {
            let end = scan_yaml_single(bytes, i);
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        // Document markers `---` / `...`.
        if b == b'-' || b == b'.' {
            let prefix_ws = bytes[..i].iter().all(|&c| c == b' ' || c == b'\t');
            if prefix_ws && (ctx.starts_with(i, b"---") || ctx.starts_with(i, b"...")) {
                ctx.push(i, i + 3, TokenKind::Keyword);
                i += 3;
                continue;
            }
        }
        // Anchors, aliases and tags: `&name`, `*name`, `!tag`, `!!str`.
        if matches!(b, b'&' | b'*' | b'!') {
            let mut j = i + 1;
            while j < n {
                let c = bytes[j];
                if c.is_ascii_alphanumeric()
                    || matches!(c, b'_' | b'-' | b'.' | b':' | b'/' | b'!' | b'<' | b'>')
                    || c >= 0x80
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if j > i + 1 {
                ctx.push(i, j, TokenKind::Keyword);
                i = j;
                continue;
            }
        }
        // `~` is YAML's null literal when it stands alone.
        if b == b'~' {
            let after = bytes.get(i + 1).copied();
            if after.is_none() || matches!(after, Some(b' ' | b'\t' | b'\r' | b',' | b']' | b'}')) {
                ctx.push(i, i + 1, TokenKind::Constant);
                i += 1;
                continue;
            }
        }
        if b.is_ascii_digit()
            || (matches!(b, b'+' | b'-')
                && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
        {
            let end = yaml_number_end(bytes, i).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        // Plain scalar or bare mapping key.
        if is_ident_start(b) {
            let end = scan_yaml_word(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else if is_yaml_literal(word) || is_const_name(word) {
                TokenKind::Constant
            } else {
                TokenKind::Plain
            };
            ctx.push(i, end, kind);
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
    LineState::default()
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, TokenKind};

    // ----- YAML -----

    #[test]
    fn yaml_keys_values_and_markers() {
        let hl = Highlighter::new(Language::Yaml);
        let lines = [
            "---",
            "# top comment",
            "name: SnowEditor",
            "nested:",
            "  - item-one",
            "  - key: value",
            "count: 42",
            "enabled: true",
            "nothing: null",
            "quoted: \"a value\"",
            "single: 'it''s fine'",
            "anchor: &base",
            "alias: *base",
            "url: https://example.com # comment",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_exact(lines[0], &spans[0], "---", TokenKind::Keyword);
        assert_eq!(spans[1].len(), 1);
        assert_exact(lines[1], &spans[1], "# top comment", TokenKind::Comment);
        assert_exact(lines[2], &spans[2], "name", TokenKind::Property);
        assert_plain(lines[2], &spans[2], "SnowEditor");
        assert_exact(lines[3], &spans[3], "nested", TokenKind::Property);
        assert_exact(lines[4], &spans[4], "-", TokenKind::Operator);
        assert_plain(lines[4], &spans[4], "item-one");
        assert_exact(lines[5], &spans[5], "-", TokenKind::Operator);
        assert_exact(lines[5], &spans[5], "key", TokenKind::Property);
        assert_plain(lines[5], &spans[5], "value");
        assert_exact(lines[6], &spans[6], "count", TokenKind::Property);
        assert_exact(lines[6], &spans[6], "42", TokenKind::Number);
        assert_exact(lines[7], &spans[7], "enabled", TokenKind::Property);
        assert_exact(lines[7], &spans[7], "true", TokenKind::Constant);
        assert_exact(lines[8], &spans[8], "nothing", TokenKind::Property);
        assert_exact(lines[8], &spans[8], "null", TokenKind::Constant);
        assert_exact(lines[9], &spans[9], "quoted", TokenKind::Property);
        assert_exact(lines[9], &spans[9], "\"a value\"", TokenKind::String);
        assert_exact(lines[10], &spans[10], "single", TokenKind::Property);
        assert_exact(lines[10], &spans[10], "'it''s fine'", TokenKind::String);
        assert_exact(lines[11], &spans[11], "anchor", TokenKind::Property);
        assert_exact(lines[11], &spans[11], "&base", TokenKind::Keyword);
        assert_exact(lines[12], &spans[12], "alias", TokenKind::Property);
        assert_exact(lines[12], &spans[12], "*base", TokenKind::Keyword);
        assert_exact(lines[13], &spans[13], "url", TokenKind::Property);
        assert_plain(lines[13], &spans[13], "https");
        assert_exact(lines[13], &spans[13], "//", TokenKind::Operator);
        assert_plain(lines[13], &spans[13], "example.com");
        assert_exact(lines[13], &spans[13], "# comment", TokenKind::Comment);

        // Quoted key followed by a colon is a property.
        let line = "\"quoted key\": value";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "\"quoted key\"", TokenKind::Property);
        assert_plain(line, &spans, "value");
    }
}
