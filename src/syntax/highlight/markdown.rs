//! Lexer for Markdown: headings, block quotes, fenced code blocks, inline
//! code, links and autolinks.

use crate::syntax::lexer::Ctx;
use crate::syntax::token::TokenKind;

use super::state::LineState;

/// `true` when the line starts (after up to three spaces) with a ``` or ~~~
/// fence of at least three characters.
fn is_md_fence_line(bytes: &[u8]) -> bool {
    let n = bytes.len();
    let mut i = 0usize;
    let mut spaces = 0usize;
    while i < n && bytes[i] == b' ' && spaces < 3 {
        i += 1;
        spaces += 1;
    }
    let fence = match bytes.get(i).copied() {
        Some(b'`') => b'`',
        Some(b'~') => b'~',
        _ => return false,
    };
    let mut count = 0usize;
    while i < n && bytes[i] == fence {
        i += 1;
        count += 1;
    }
    count >= 3
}

/// End of a Markdown link `[text](url)` starting at the `[` index, returning
/// the index just past `)`.
fn find_md_link(bytes: &[u8], open: usize) -> Option<usize> {
    let n = bytes.len();
    let mut j = open + 1;
    while j < n && bytes[j] != b']' {
        j += 1;
    }
    if j >= n || bytes.get(j + 1) != Some(&b'(') {
        return None;
    }
    let mut k = j + 2;
    while k < n && bytes[k] != b')' {
        k += 1;
    }
    if k < n { Some(k + 1) } else { None }
}

/// End of a Markdown autolink `<https://...>` / `<mailto:...>` / `<a@b.c>`
/// starting at `<`, returning the index just past `>`.
fn find_md_autolink(bytes: &[u8], i: usize) -> Option<usize> {
    let n = bytes.len();
    let mut gt = i + 1;
    while gt < n && bytes[gt] != b'>' {
        gt += 1;
    }
    if gt >= n {
        return None;
    }
    let inner = &bytes[i + 1..gt];
    if inner.is_empty() {
        return None;
    }
    let has_scheme = inner.starts_with(b"http://")
        || inner.starts_with(b"https://")
        || inner.starts_with(b"mailto:")
        || inner.starts_with(b"ftp://");
    let looks_like_email = !inner.contains(&b' ')
        && !inner.contains(&b'\t')
        && inner.contains(&b'@')
        && inner.contains(&b'.');
    if has_scheme || looks_like_email {
        Some(gt + 1)
    } else {
        None
    }
}

pub(super) fn lex_markdown(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
    let bytes = ctx.bytes;
    let n = bytes.len();

    // --- Fenced code blocks ---
    if state.fence {
        if is_md_fence_line(bytes) {
            // Closing fence line.
            ctx.push(0, n, TokenKind::Macro);
            return LineState::default();
        }
        // Code inside the fence is rendered as a string-like block.
        ctx.push(0, n, TokenKind::String);
        return LineState {
            fence: true,
            ..Default::default()
        };
    }
    if is_md_fence_line(bytes) {
        // Opening fence line (including its info string).
        ctx.push(0, n, TokenKind::Macro);
        return LineState {
            fence: true,
            ..Default::default()
        };
    }

    // --- ATX heading: up to 6 `#` followed by whitespace or end of line ---
    let mut s = 0usize;
    while s < n && bytes[s] == b' ' {
        s += 1;
    }
    if s < n && bytes[s] == b'#' {
        let mut h = s;
        while h < n && bytes[h] == b'#' {
            h += 1;
        }
        if h - s <= 6 && (h == n || matches!(bytes[h], b' ' | b'\t')) {
            ctx.push(0, n, TokenKind::Heading);
            return LineState::default();
        }
    }

    // --- Block quote: the whole line is a comment ---
    if s < n && bytes[s] == b'>' {
        ctx.push(0, n, TokenKind::Comment);
        return LineState::default();
    }

    // --- Inline content ---
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        match b {
            b'`' => {
                // Inline code: a run of N backticks is closed by the next run of
                // exactly N backticks, or by the end of the line.
                let mut run = 0usize;
                let mut j = i;
                while j < n && bytes[j] == b'`' {
                    run += 1;
                    j += 1;
                }
                let mut close: Option<usize> = None;
                let mut k = j;
                while k < n {
                    if bytes[k] == b'`' {
                        let mut r = 0usize;
                        let mut m = k;
                        while m < n && bytes[m] == b'`' {
                            r += 1;
                            m += 1;
                        }
                        if r == run {
                            close = Some(m);
                            break;
                        }
                        k = m;
                    } else {
                        k += 1;
                    }
                }
                let end = close.unwrap_or(n);
                ctx.push(i, end, TokenKind::String);
                i = end;
            }
            b'[' | b'!' => {
                let link_start = i;
                let open = if b == b'!' {
                    if bytes.get(i + 1) == Some(&b'[') {
                        i + 1
                    } else {
                        i
                    }
                } else {
                    i
                };
                if bytes.get(open) == Some(&b'[')
                    && let Some(end) = find_md_link(bytes, open)
                {
                    ctx.push(link_start, end, TokenKind::Link);
                    i = end;
                    continue;
                }
                ctx.push(i, i + 1, TokenKind::Plain);
                i += 1;
            }
            b'<' => {
                if let Some(end) = find_md_autolink(bytes, i) {
                    ctx.push(i, end, TokenKind::Link);
                    i = end;
                } else {
                    ctx.push(i, i + 1, TokenKind::Plain);
                    i += 1;
                }
            }
            b'h' => {
                // Bare URL starting at a word boundary.
                let at_boundary = i == 0
                    || matches!(
                        bytes[i - 1],
                        b' ' | b'\t' | b'(' | b'[' | b'<' | b'*' | b'_' | b'~'
                    );
                if at_boundary
                    && (ctx.starts_with(i, b"https://") || ctx.starts_with(i, b"http://"))
                {
                    let mut e = i;
                    while e < n
                        && !matches!(
                            bytes[e],
                            b' ' | b'\t' | b')' | b'>' | b']' | b',' | b'"' | b'\''
                        )
                    {
                        e += 1;
                    }
                    while e > i && matches!(bytes[e - 1], b'.' | b',' | b';' | b':' | b'!' | b'?') {
                        e -= 1;
                    }
                    if e > i {
                        ctx.push(i, e, TokenKind::Link);
                        i = e;
                        continue;
                    }
                }
                ctx.push(i, i + 1, TokenKind::Plain);
                i += 1;
            }
            _ => {
                let start = i;
                i += 1;
                while i < n && !matches!(bytes[i], b'`' | b'[' | b'!' | b'<' | b'h') {
                    i += 1;
                }
                ctx.push(start, i, TokenKind::Plain);
            }
        }
    }
    LineState::default()
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, LineState, TokenKind};

    // ----- Markdown -----

    #[test]
    fn markdown_headings_links_and_fences() {
        let hl = Highlighter::new(Language::Markdown);
        let lines = [
            "# Title",
            "Some `inline code` and [a link](https://example.com) here.",
            "```rust",
            "fn code() { /* not highlighted */ }",
            "# Not a heading",
            "```",
            "> a quote",
            "# After fence",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_eq!(spans[0].len(), 1);
        assert_exact(lines[0], &spans[0], "# Title", TokenKind::Heading);
        assert_plain(lines[1], &spans[1], "Some ");
        assert_exact(lines[1], &spans[1], "`inline code`", TokenKind::String);
        assert_plain(lines[1], &spans[1], " and ");
        assert_exact(
            lines[1],
            &spans[1],
            "[a link](https://example.com)",
            TokenKind::Link,
        );
        assert_plain(lines[1], &spans[1], " here.");
        assert_exact(lines[2], &spans[2], "```rust", TokenKind::Macro);
        assert_eq!(spans[3].len(), 1);
        assert_exact(lines[3], &spans[3], lines[3], TokenKind::String);
        assert_exact(lines[4], &spans[4], "# Not a heading", TokenKind::String);
        assert_exact(lines[5], &spans[5], "```", TokenKind::Macro);
        assert_eq!(spans[6].len(), 1);
        assert_exact(lines[6], &spans[6], "> a quote", TokenKind::Comment);
        assert_exact(lines[7], &spans[7], "# After fence", TokenKind::Heading);

        let line = "See <https://a.b> or https://c.de/x.";
        let spans = one(&hl, line);
        assert_plain(line, &spans, "See ");
        assert_exact(line, &spans, "<https://a.b>", TokenKind::Link);
        assert_exact(line, &spans, "https://c.de/x", TokenKind::Link);
        assert_plain(line, &spans, ".");

        let line = "![alt](img.png)";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "![alt](img.png)", TokenKind::Link);
    }

    #[test]
    fn markdown_fence_state_persists_across_many_lines() {
        let hl = Highlighter::new(Language::Markdown);
        let mut state = LineState::default();
        for (idx, line) in ["~~~", "plain one", "# still code", "plain two"]
            .iter()
            .enumerate()
        {
            let (spans, next) = hl.highlight_line(line, state);
            assert_spans(line, &spans);
            let expected = if idx == 0 {
                TokenKind::Macro
            } else {
                TokenKind::String
            };
            assert_eq!(spans[0].kind, expected);
            assert!(next.fence);
            state = next;
        }
        let line = "~~~";
        let (spans, next) = hl.highlight_line(line, state);
        assert_spans(line, &spans);
        assert_eq!(spans[0].kind, TokenKind::Macro);
        assert!(!next.fence);
    }
}
