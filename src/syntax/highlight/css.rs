//! Lexer for CSS and the SCSS/Sass/Less extensions detected as CSS: comments,
//! selectors, at-rules, properties, values and `{ ... }` block tracking.

use crate::syntax::lexer::{
    Ctx, classify_symbol, find_seq, is_ident_cont, next_non_ws, number_end, scan_quoted, skip_ws,
    utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::LineState;

fn is_css_ident_start(bytes: &[u8], i: usize) -> bool {
    match bytes.get(i).copied() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 => true,
        Some(b'-') => matches!(
            bytes.get(i + 1).copied(),
            Some(c) if c.is_ascii_alphabetic() || c == b'-' || c == b'_' || c >= 0x80
        ),
        _ => false,
    }
}

/// CSS identifiers may contain dashes (properties, vendor prefixes, custom
/// properties, class names).
fn scan_css_ident(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || b >= 0x80 {
            i += 1;
        } else {
            break;
        }
    }
    i
}

pub(super) fn lex_css(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
    let bytes = ctx.bytes;
    let n = bytes.len();
    let mut i = 0usize;
    let mut in_block = state.css_in_block;

    if state.block_comment > 0 {
        match find_seq(bytes, 0, b"*/") {
            Some(pos) => {
                ctx.push(0, pos + 2, TokenKind::Comment);
                i = pos + 2;
            }
            None => {
                ctx.push(0, n, TokenKind::Comment);
                return LineState {
                    block_comment: 1,
                    css_in_block: in_block,
                    ..Default::default()
                };
            }
        }
    }

    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            match find_seq(bytes, i + 2, b"*/") {
                Some(pos) => {
                    ctx.push(i, pos + 2, TokenKind::Comment);
                    i = pos + 2;
                    continue;
                }
                None => {
                    ctx.push(i, n, TokenKind::Comment);
                    return LineState {
                        block_comment: 1,
                        css_in_block: in_block,
                        ..Default::default()
                    };
                }
            }
        }
        if b == b'"' || b == b'\'' {
            let end = scan_quoted(bytes, i, b);
            ctx.push(i, end, TokenKind::String);
            i = end;
            continue;
        }
        if b == b'@' {
            if i + 1 < n && is_css_ident_start(bytes, i + 1) {
                let end = scan_css_ident(bytes, i + 1);
                ctx.push(i, end, TokenKind::Macro);
                i = end;
            } else {
                ctx.push(i, i + 1, TokenKind::Operator);
                i += 1;
            }
            continue;
        }
        if b == b'#' {
            // `#rgba`/`#rrggbb` (3, 4, 6 or 8 hex digits) is a colour; anything
            // else starting with `#` is an id selector.
            let hex_start = i + 1;
            let mut hex_end = hex_start;
            while hex_end < n && bytes[hex_end].is_ascii_hexdigit() {
                hex_end += 1;
            }
            let word_end = scan_css_ident(bytes, hex_start);
            let hex_len = hex_end - hex_start;
            if hex_len >= 3 && hex_end == word_end && matches!(hex_len, 3 | 4 | 6 | 8) {
                ctx.push(i, word_end, TokenKind::Number);
                i = word_end;
            } else if word_end > hex_start {
                ctx.push(i, word_end, TokenKind::Tag);
                i = word_end;
            } else {
                ctx.push(i, i + 1, TokenKind::Punctuation);
                i += 1;
            }
            continue;
        }
        if b == b'!' {
            let is_important = bytes
                .get(i..i + 10)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"!important"))
                && !bytes.get(i + 10).is_some_and(|&c| is_ident_cont(c));
            if is_important {
                ctx.push(i, i + 10, TokenKind::Keyword);
                i += 10;
            } else {
                ctx.push(i, i + 1, TokenKind::Operator);
                i += 1;
            }
            continue;
        }
        if b.is_ascii_digit()
            || (b == b'.' && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
            || (matches!(b, b'-' | b'+')
                && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
        {
            let start = if b.is_ascii_digit() { i } else { i + 1 };
            let end = number_end(bytes, start).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        if is_css_ident_start(bytes, i) {
            let start = i;
            let end = scan_css_ident(bytes, i).max(i + 1);
            let kind = match next_non_ws(bytes, end) {
                Some(j) if bytes[j] == b':' => TokenKind::Property,
                Some(j) if bytes[j] == b'(' => TokenKind::Function,
                _ if in_block => TokenKind::Plain,
                _ => TokenKind::Tag,
            };
            ctx.push(start, end, kind);
            i = end;
            continue;
        }
        match b {
            b'{' => {
                in_block = true;
                ctx.push(i, i + 1, TokenKind::Punctuation);
                i += 1;
            }
            b'}' => {
                in_block = false;
                ctx.push(i, i + 1, TokenKind::Punctuation);
                i += 1;
            }
            _ => {
                if b >= 0x80 {
                    let width = utf8_width(b).min(n - i).max(1);
                    ctx.push(i, i + width, TokenKind::Plain);
                    i += width;
                } else {
                    ctx.push(i, i + 1, classify_symbol(b));
                    i += 1;
                }
            }
        }
    }
    LineState {
        css_in_block: in_block,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, TokenKind};

    // ----- CSS -----

    #[test]
    fn css_properties_colors_and_at_rules() {
        let hl = Highlighter::new(Language::Css);
        let lines = [
            "/* header comment",
            "   still comment */",
            ".btn, #main {",
            "  color: #ff00aa;",
            "  margin: 10px 12px !important;",
            "  background: url(\"x.png\") no-repeat;",
            "  -webkit-transition: all 0.3s ease;",
            "}",
            "@media (max-width: 600px) {",
            "  .a:hover { color: red; }",
            "}",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_eq!(spans[0].len(), 1);
        assert_exact(lines[0], &spans[0], "/* header comment", TokenKind::Comment);
        assert_eq!(spans[1].len(), 1);
        assert_exact(
            lines[1],
            &spans[1],
            "   still comment */",
            TokenKind::Comment,
        );
        assert_exact(lines[2], &spans[2], "btn", TokenKind::Tag);
        assert_exact(lines[2], &spans[2], "#main", TokenKind::Tag);
        assert_exact(lines[3], &spans[3], "color", TokenKind::Property);
        assert_exact(lines[3], &spans[3], "#ff00aa", TokenKind::Number);
        assert_exact(lines[4], &spans[4], "margin", TokenKind::Property);
        assert_exact(lines[4], &spans[4], "10px", TokenKind::Number);
        assert_exact(lines[4], &spans[4], "12px", TokenKind::Number);
        assert_exact(lines[4], &spans[4], "!important", TokenKind::Keyword);
        assert_exact(lines[5], &spans[5], "background", TokenKind::Property);
        assert_exact(lines[5], &spans[5], "url", TokenKind::Function);
        assert_exact(lines[5], &spans[5], "\"x.png\"", TokenKind::String);
        assert_plain(lines[5], &spans[5], "no-repeat");
        assert_exact(
            lines[6],
            &spans[6],
            "-webkit-transition",
            TokenKind::Property,
        );
        assert_plain(lines[6], &spans[6], "all");
        assert_exact(lines[6], &spans[6], "0.3s", TokenKind::Number);
        assert_plain(lines[6], &spans[6], "ease");
        assert_exact(lines[8], &spans[8], "@media", TokenKind::Macro);
        assert_exact(lines[8], &spans[8], "max-width", TokenKind::Property);
        assert_exact(lines[8], &spans[8], "600px", TokenKind::Number);
        assert_exact(lines[9], &spans[9], "a", TokenKind::Property);
        assert_plain(lines[9], &spans[9], "hover");
        assert_exact(lines[9], &spans[9], "color", TokenKind::Property);
        assert_plain(lines[9], &spans[9], "red");
    }
}
