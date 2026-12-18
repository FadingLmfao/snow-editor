//! Lexer for shell scripts (and the Makefiles / Dockerfiles / shell dotfiles
//! detected as Shell): comments, words, assignments, variables, strings,
//! builtins, keywords and backtick command substitution.

use crate::syntax::keywords::{is_shell_builtin, is_shell_keyword};
use crate::syntax::lexer::{
    Ctx, is_const_name, is_ident_cont, is_ident_start, scan_backtick, scan_quoted,
    scan_quoted_plain, skip_ws, utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::LineState;

/// Bytes that make up a shell word. Everything except whitespace and the shell
/// metacharacters (plus `=`, which is treated as an operator so `NAME=value`
/// splits cleanly).
fn is_shell_word_byte(b: u8) -> bool {
    !matches!(
        b,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'|'
            | b'&'
            | b';'
            | b'<'
            | b'>'
            | b'('
            | b')'
            | b'{'
            | b'}'
            | b'$'
            | b'\''
            | b'"'
            | b'`'
            | b'\\'
            | b'='
    )
}

fn is_shell_number(word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|&c| c.is_ascii_digit() || c == b'.' || c == b'_')
}

fn classify_shell_word(word: &str) -> TokenKind {
    if is_shell_keyword(word) {
        TokenKind::Keyword
    } else if is_shell_builtin(word) {
        TokenKind::Function
    } else if matches!(word, "true" | "false") {
        TokenKind::Constant
    } else if is_shell_number(word) {
        TokenKind::Number
    } else if is_const_name(word) {
        // Environment-style constant names such as `PATH` or `HOME`.
        TokenKind::Constant
    } else {
        TokenKind::Plain
    }
}

/// If the `$` at `start` introduces a variable expansion, return its end:
/// `$VAR`, `${VAR}`, `$1`, `$?`, `$@`, ...
fn scan_shell_var(bytes: &[u8], start: usize) -> Option<usize> {
    let n = bytes.len();
    let next = *bytes.get(start + 1)?;
    if next == b'{' {
        let mut j = start + 2;
        while j < n && bytes[j] != b'}' {
            j += 1;
        }
        return Some(if j < n { j + 1 } else { n });
    }
    if is_ident_start(next) {
        let mut j = start + 1;
        while j < n && is_ident_cont(bytes[j]) {
            j += 1;
        }
        return Some(j);
    }
    if next.is_ascii_digit() || matches!(next, b'?' | b'@' | b'*' | b'#' | b'!' | b'$' | b'-') {
        return Some(start + 2);
    }
    None
}

pub(super) fn lex_shell(ctx: &mut Ctx<'_>) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    let mut pending_fn = false;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        // `#` starts a comment only at the start of a word.
        if b == b'#'
            && (i == 0
                || matches!(
                    bytes[i - 1],
                    b' ' | b'\t' | b';' | b'|' | b'&' | b'(' | b')' | b'{' | b'}'
                ))
        {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }
        if b == b'\'' {
            let end = scan_quoted_plain(bytes, i, b'\'');
            ctx.push(i, end, TokenKind::String);
            i = end;
            continue;
        }
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"');
            ctx.push(i, end, TokenKind::String);
            i = end;
            continue;
        }
        if b == b'`' {
            let end = scan_backtick(bytes, i);
            ctx.push(i, end, TokenKind::String);
            i = end;
            continue;
        }
        if b == b'$' {
            match bytes.get(i + 1).copied() {
                // ANSI-C quoting `$'...'` and locale strings `$"..."`.
                Some(q @ (b'\'' | b'"')) => {
                    let end = scan_quoted(bytes, i + 1, q);
                    ctx.push(i, end, TokenKind::String);
                    i = end;
                }
                _ => {
                    if let Some(end) = scan_shell_var(bytes, i) {
                        ctx.push(i, end, TokenKind::Property);
                        i = end;
                    } else {
                        // `$(` command substitution: `$` then `(` follows.
                        ctx.push(i, i + 1, TokenKind::Operator);
                        i += 1;
                    }
                }
            }
            continue;
        }
        if b == b'\\' {
            // Escaped character: emit the backslash and the escaped character
            // together as plain text.
            let mut end = i + 1;
            if end < n {
                let c = bytes[end];
                end += if c < 0x80 {
                    1
                } else {
                    utf8_width(c).min(n - end).max(1)
                };
            }
            ctx.push(i, end, TokenKind::Plain);
            i = end;
            continue;
        }
        if matches!(
            b,
            b'|' | b'&' | b';' | b'<' | b'>' | b'=' | b'(' | b')' | b'{' | b'}'
        ) {
            let kind = if matches!(b, b'(' | b')' | b'{' | b'}') {
                TokenKind::Punctuation
            } else {
                TokenKind::Operator
            };
            ctx.push(i, i + 1, kind);
            i += 1;
            continue;
        }
        if is_shell_word_byte(b) {
            let start = i;
            let mut j = i;
            while j < n && is_shell_word_byte(bytes[j]) {
                j += 1;
            }
            let word = &line[start..j];
            let mut kind = classify_shell_word(word);
            if pending_fn {
                pending_fn = false;
                kind = TokenKind::Function;
            } else if kind == TokenKind::Keyword && word == "function" {
                pending_fn = true;
            } else if kind == TokenKind::Plain && bytes.get(j) == Some(&b'(') {
                // `name() { ... }` function definition.
                kind = TokenKind::Function;
            }
            ctx.push(start, j, kind);
            i = j;
            continue;
        }
        let width = utf8_width(b).min(n - i).max(1);
        ctx.push(i, i + width, TokenKind::Plain);
        i += width;
    }
    LineState::default()
}

#[cfg(test)]
mod tests {
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, TokenKind};

    // ----- Shell -----

    #[test]
    fn shell_comments_strings_variables_and_keywords() {
        let hl = Highlighter::new(Language::Shell);
        let lines = [
            "#!/bin/bash",
            "echo $HOME ${PATH} # greet",
            "NAME=value",
            "export NAME",
            "if [ -f \"$file\" ]; then",
            "  echo 'a # b' # real comment",
            "  printf \"%s\\n\" \"$NAME\"",
            "  greet() { echo hi; }",
            "  function run { return 0; }",
            "fi",
            "count=42",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_eq!(spans[0].len(), 1);
        assert_exact(lines[0], &spans[0], "#!/bin/bash", TokenKind::Comment);
        assert_exact(lines[1], &spans[1], "echo", TokenKind::Function);
        assert_exact(lines[1], &spans[1], "$HOME", TokenKind::Property);
        assert_exact(lines[1], &spans[1], "${PATH}", TokenKind::Property);
        assert_exact(lines[1], &spans[1], "# greet", TokenKind::Comment);
        assert_exact(lines[2], &spans[2], "NAME", TokenKind::Constant);
        assert_exact(lines[2], &spans[2], "=", TokenKind::Operator);
        assert_plain(lines[2], &spans[2], "value");
        assert_exact(lines[3], &spans[3], "export", TokenKind::Keyword);
        assert_exact(lines[3], &spans[3], "NAME", TokenKind::Constant);
        assert_exact(lines[4], &spans[4], "if", TokenKind::Keyword);
        assert_exact(lines[4], &spans[4], "\"$file\"", TokenKind::String);
        assert_exact(lines[4], &spans[4], "then", TokenKind::Keyword);
        assert_exact(lines[5], &spans[5], "echo", TokenKind::Function);
        assert_exact(lines[5], &spans[5], "'a # b'", TokenKind::String);
        assert_exact(lines[5], &spans[5], "# real comment", TokenKind::Comment);
        assert_exact(lines[6], &spans[6], "printf", TokenKind::Function);
        assert_exact(lines[6], &spans[6], "\"%s\\n\"", TokenKind::String);
        assert_exact(lines[6], &spans[6], "\"$NAME\"", TokenKind::String);
        assert_exact(lines[7], &spans[7], "greet", TokenKind::Function);
        assert_exact(lines[7], &spans[7], "echo", TokenKind::Function);
        assert_plain(lines[7], &spans[7], "hi");
        assert_exact(lines[8], &spans[8], "function", TokenKind::Keyword);
        assert_exact(lines[8], &spans[8], "run", TokenKind::Function);
        assert_exact(lines[8], &spans[8], "return", TokenKind::Keyword);
        assert_exact(lines[8], &spans[8], "0", TokenKind::Number);
        assert_exact(lines[9], &spans[9], "fi", TokenKind::Keyword);
        assert_plain(lines[10], &spans[10], "count");
        assert_exact(lines[10], &spans[10], "=", TokenKind::Operator);
        assert_exact(lines[10], &spans[10], "42", TokenKind::Number);
    }
}
