//! Lexer for HTML/XML markup: comments, tags, attributes, doctype/PI
//! declarations, raw `<script>` / `<style>` content and inline CSS blocks.

use crate::syntax::lexer::{
    Ctx, classify_symbol, find_byte, find_seq, number_end, scan_quoted, skip_ws, utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::LineState;

fn is_html_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.') || b >= 0x80
}

fn is_html_attr_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || matches!(b, b'_' | b':' | b'@') || b >= 0x80
}

fn is_html_attr_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.' | b'@') || b >= 0x80
}

/// `true` when `<` at `i` opens a tag: `<name` or `</name`.
fn is_html_tag_open(bytes: &[u8], i: usize) -> bool {
    match bytes.get(i + 1).copied() {
        Some(c) if c.is_ascii_alphabetic() || c == b'_' => true,
        Some(b'/') => {
            matches!(bytes.get(i + 2).copied(), Some(c) if c.is_ascii_alphabetic() || c == b'_')
        }
        _ => false,
    }
}

/// Find the closing tag `</name...>` for a raw element (script/style).
/// `name` must be lowercase ASCII. Returns the index of the `<`.
fn find_close_tag(bytes: &[u8], from: usize, name: &[u8]) -> Option<usize> {
    let n = bytes.len();
    let mut i = from;
    while i < n {
        if bytes[i] == b'<' {
            let mut j = i + 1;
            if bytes.get(j) == Some(&b'/') {
                j += 1;
                if j + name.len() <= n && bytes[j..j + name.len()].eq_ignore_ascii_case(name) {
                    let after = j + name.len();
                    if matches!(
                        bytes.get(after).copied(),
                        None | Some(b' ' | b'\t' | b'\r' | b'>' | b'/')
                    ) {
                        return Some(i);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Tokenize one tag starting at `<` (`start`). Returns the index just past the
/// tag (or the end of the line) and the raw-content mode to enter for the rest
/// of the line: 0 = none, 1 = `<script>`, 2 = `<style>`.
fn lex_html_tag(ctx: &mut Ctx<'_>, start: usize) -> (usize, u8) {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = start + 1;
    let mut closing = false;
    if bytes.get(i) == Some(&b'/') {
        closing = true;
        i += 1;
    }
    let name_start = i;
    while i < n && is_html_name_byte(bytes[i]) {
        i += 1;
    }
    if i == name_start {
        // Not actually a tag name: emit the `<` as punctuation and give up.
        ctx.push(start, start + 1, TokenKind::Punctuation);
        return (start + 1, 0);
    }
    let name_end = i;
    ctx.push(start, i, TokenKind::Tag);
    let is_script = line[name_start..name_end].eq_ignore_ascii_case("script");
    let is_style = line[name_start..name_end].eq_ignore_ascii_case("style");

    let mut after_eq = false;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        if b == b'>' {
            // `<br/>`: a `/` immediately before `>` marks a self-closing tag.
            let self_closing = i > start && bytes[i - 1] == b'/';
            ctx.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
            if !closing && !self_closing {
                if is_script {
                    return (i, 1);
                }
                if is_style {
                    return (i, 2);
                }
            }
            return (i, 0);
        }
        if after_eq {
            match b {
                b'"' | b'\'' => {
                    let end = scan_quoted(bytes, i, b);
                    ctx.push(i, end, TokenKind::String);
                    i = end;
                    after_eq = false;
                    continue;
                }
                b'/' | b'=' => {
                    // Fall through to the normal handling below.
                }
                _ => {
                    if b.is_ascii_digit() {
                        let end = number_end(bytes, i).max(i + 1);
                        ctx.push(i, end, TokenKind::Number);
                        i = end;
                    } else {
                        let s = i;
                        while i < n && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'>') {
                            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>') {
                                break;
                            }
                            i += 1;
                        }
                        if i == s {
                            i += 1;
                        }
                        ctx.push(s, i, TokenKind::String);
                    }
                    after_eq = false;
                    continue;
                }
            }
        }
        match b {
            b'/' => {
                ctx.push(i, i + 1, TokenKind::Punctuation);
                i += 1;
                after_eq = false;
            }
            b'=' => {
                ctx.push(i, i + 1, TokenKind::Operator);
                i += 1;
                after_eq = true;
            }
            b'"' | b'\'' => {
                let end = scan_quoted(bytes, i, b);
                ctx.push(i, end, TokenKind::String);
                i = end;
            }
            _ if is_html_attr_start(b) => {
                let s = i;
                i += 1;
                while i < n && is_html_attr_cont(bytes[i]) {
                    i += 1;
                }
                ctx.push(s, i, TokenKind::Attribute);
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
    (n, 0)
}

pub(super) fn lex_html(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
    let bytes = ctx.bytes;
    let n = bytes.len();
    let mut i = 0usize;

    // Continue an HTML comment from the previous line.
    if state.html_comment {
        match find_seq(bytes, 0, b"-->") {
            Some(pos) => {
                ctx.push(0, pos + 3, TokenKind::Comment);
                i = pos + 3;
            }
            None => {
                ctx.push(0, n, TokenKind::Comment);
                return LineState {
                    html_comment: true,
                    ..Default::default()
                };
            }
        }
    }

    // Continue raw `<script>` / `<style>` content from the previous line.
    let raw = if state.html_comment {
        0
    } else {
        state.html_raw
    };
    if raw != 0 {
        let name: &[u8] = if raw == 1 { b"script" } else { b"style" };
        match find_close_tag(bytes, i, name) {
            Some(pos) => {
                ctx.push(i, pos, TokenKind::String);
                i = pos;
            }
            None => {
                ctx.push(i, n, TokenKind::String);
                return LineState {
                    html_raw: raw,
                    ..Default::default()
                };
            }
        }
    }

    // Text mode: copy text up to the next `<`, then handle comments, doctypes
    // and tags until the end of the line.
    while i < n {
        let text_start = i;
        while i < n && bytes[i] != b'<' {
            i += 1;
        }
        if i > text_start {
            ctx.push(text_start, i, TokenKind::Plain);
        }
        if i >= n {
            break;
        }
        if ctx.starts_with(i, b"<!--") {
            match find_seq(bytes, i + 4, b"-->") {
                Some(pos) => {
                    ctx.push(i, pos + 3, TokenKind::Comment);
                    i = pos + 3;
                    continue;
                }
                None => {
                    ctx.push(i, n, TokenKind::Comment);
                    return LineState {
                        html_comment: true,
                        ..Default::default()
                    };
                }
            }
        }
        if ctx.starts_with(i, b"<!") || ctx.starts_with(i, b"<?") {
            match find_byte(bytes, i, b'>') {
                Some(gt) => {
                    ctx.push(i, gt + 1, TokenKind::Tag);
                    i = gt + 1;
                    continue;
                }
                None => {
                    ctx.push(i, n, TokenKind::Tag);
                    break;
                }
            }
        }
        if is_html_tag_open(bytes, i) {
            let (next, raw_kind) = lex_html_tag(ctx, i);
            i = next;
            if raw_kind != 0 {
                let name: &[u8] = if raw_kind == 1 { b"script" } else { b"style" };
                if i < n {
                    match find_close_tag(bytes, i, name) {
                        Some(pos) => {
                            ctx.push(i, pos, TokenKind::String);
                            i = pos;
                        }
                        None => {
                            ctx.push(i, n, TokenKind::String);
                            return LineState {
                                html_raw: raw_kind,
                                ..Default::default()
                            };
                        }
                    }
                } else {
                    return LineState {
                        html_raw: raw_kind,
                        ..Default::default()
                    };
                }
            }
            continue;
        }
        // A lone `<` in text is just text.
        ctx.push(i, i + 1, TokenKind::Plain);
        i += 1;
    }
    LineState::default()
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, LineState, TokenKind};

    // ----- HTML -----

    #[test]
    fn html_comments_tags_attributes_and_strings() {
        let hl = Highlighter::new(Language::Html);
        let lines = [
            "<!-- start of comment",
            "still <div class=\"in-comment\"> commented",
            "end --> <div class=\"box\">Hello</div>",
            "<!DOCTYPE html>",
        ];
        let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
        assert_spans(lines[0], &s0);
        assert!(st0.html_comment);
        assert_eq!(s0.len(), 1);
        assert_exact(lines[0], &s0, lines[0], TokenKind::Comment);

        let (s1, st1) = hl.highlight_line(lines[1], st0);
        assert_spans(lines[1], &s1);
        assert!(st1.html_comment);
        assert_eq!(s1.len(), 1);
        assert_exact(lines[1], &s1, lines[1], TokenKind::Comment);

        let (s2, st2) = hl.highlight_line(lines[2], st1);
        assert_spans(lines[2], &s2);
        assert_eq!(st2, LineState::default());
        assert_exact(lines[2], &s2, "end -->", TokenKind::Comment);
        assert_exact(lines[2], &s2, "<div", TokenKind::Tag);
        assert_exact(lines[2], &s2, "class", TokenKind::Attribute);
        assert_exact(lines[2], &s2, "=", TokenKind::Operator);
        assert_exact(lines[2], &s2, "\"box\"", TokenKind::String);
        assert_plain(lines[2], &s2, "Hello");
        assert_exact(lines[2], &s2, "</div", TokenKind::Tag);

        let (s3, st3) = hl.highlight_line(lines[3], st2);
        assert_spans(lines[3], &s3);
        assert_eq!(st3, LineState::default());
        assert_exact(lines[3], &s3, "<!DOCTYPE html>", TokenKind::Tag);

        // Boolean attributes and unquoted values.
        let line = "<input disabled value=42>";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "<input", TokenKind::Tag);
        assert_exact(line, &spans, "disabled", TokenKind::Attribute);
        assert_exact(line, &spans, "value", TokenKind::Attribute);
        assert_exact(line, &spans, "=", TokenKind::Operator);
        assert_exact(line, &spans, "42", TokenKind::Number);

        // A `<` that does not start a tag stays plain text.
        let line = "a < b and c <= d";
        let spans = one(&hl, line);
        assert_eq!(spans.len(), 1);
        assert_plain(line, &spans, line);
    }

    #[test]
    fn html_script_and_style_content_is_stateful() {
        let hl = Highlighter::new(Language::Html);
        let line = "<script>if (a < b) { x(); }</script><p>ok</p>";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "<script", TokenKind::Tag);
        assert_exact(line, &spans, "if (a < b) { x(); }", TokenKind::String);
        assert_exact(line, &spans, "</script", TokenKind::Tag);
        assert_exact(line, &spans, "<p", TokenKind::Tag);
        assert_plain(line, &spans, "ok");
        assert_exact(line, &spans, "</p", TokenKind::Tag);

        let lines = ["<style>/* css in html", ".a { color: red; }", "*/</style>"];
        let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
        assert_spans(lines[0], &s0);
        assert_eq!(st0.html_raw, 2);
        assert_exact(lines[0], &s0, "<style", TokenKind::Tag);
        assert_exact(lines[0], &s0, "/* css in html", TokenKind::String);

        let (s1, st1) = hl.highlight_line(lines[1], st0);
        assert_spans(lines[1], &s1);
        assert_eq!(st1.html_raw, 2);
        assert_eq!(s1.len(), 1);
        assert_exact(lines[1], &s1, lines[1], TokenKind::String);

        let (s2, st2) = hl.highlight_line(lines[2], st1);
        assert_spans(lines[2], &s2);
        assert_eq!(st2, LineState::default());
        assert_exact(lines[2], &s2, "*/", TokenKind::String);
        assert_exact(lines[2], &s2, "</style", TokenKind::Tag);
    }
}
