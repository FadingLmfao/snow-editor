//! Shared single-pass lexer for the C-like language family.
//!
//! Rust, JavaScript, TypeScript, Python and the generic C/C++/C#/Java/Go/
//! Kotlin/Swift/Zig mode share the same scanning loop for identifiers,
//! literals, comments and operators. They differ only in keyword
//! classification (`crate::syntax::keywords`) and a few language-specific
//! literal forms (JS template literals, Python triple-quoted strings, Rust raw
//! strings).
//!
//! The family's tests live in `code/tests.rs` so both files stay within the
//! project's source-size guideline while the tests keep direct access to the
//! private per-line state they assert on.

use crate::syntax::keywords::{
    is_c_like_keyword, is_c_like_literal, is_c_like_type, is_js_keyword, is_js_literal,
    is_py_keyword, is_py_literal, is_py_type, is_rust_keyword, is_rust_literal, is_rust_type,
    is_ts_keyword, is_ts_type,
};
use crate::syntax::lexer::{
    Ctx, classify_symbol, find_byte, is_const_name, is_ident_start, is_type_name, next_non_ws,
    number_end, scan_block_comment, scan_ident, scan_ident_js, scan_js_template, scan_quoted,
    scan_quoted_plain, scan_raw_body, scan_triple_body, skip_ws, utf8_width,
};
use crate::syntax::token::TokenKind;

use super::state::{LineState, MlStr};

/// Which flavour of the shared identifier/keyword lexer is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CodeLang {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    CLike,
}

/// Classify a bare identifier without any lookahead context.
///
/// Ordering matters: `true`/`false`/`None` are `Constant` even in languages
/// where they are technically keywords; TypeScript type keywords win over the
/// JavaScript `void` keyword.
fn classify_bare(word: &str, lang: CodeLang) -> TokenKind {
    match lang {
        CodeLang::Rust => {
            if is_rust_literal(word) {
                TokenKind::Constant
            } else if is_rust_keyword(word) {
                TokenKind::Keyword
            } else if is_rust_type(word) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            }
        }
        CodeLang::JavaScript => {
            if is_js_literal(word) {
                TokenKind::Constant
            } else if is_js_keyword(word) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            }
        }
        CodeLang::TypeScript => {
            if is_js_literal(word) {
                TokenKind::Constant
            } else if is_ts_type(word) {
                TokenKind::Type
            } else if is_js_keyword(word) || is_ts_keyword(word) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            }
        }
        CodeLang::Python => {
            if is_py_literal(word) {
                TokenKind::Constant
            } else if is_py_keyword(word) {
                TokenKind::Keyword
            } else if is_py_type(word) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            }
        }
        CodeLang::CLike => {
            if is_c_like_literal(word) {
                TokenKind::Constant
            } else if is_c_like_type(word) {
                TokenKind::Type
            } else if is_c_like_keyword(word) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            }
        }
    }
}

/// For a keyword that introduces a name, the kind the next identifier receives.
fn pending_name_kind(word: &str, lang: CodeLang) -> Option<TokenKind> {
    match lang {
        CodeLang::Rust => match word {
            "fn" => Some(TokenKind::Function),
            "struct" | "enum" | "trait" | "type" | "union" | "mod" => Some(TokenKind::Type),
            _ => None,
        },
        CodeLang::JavaScript | CodeLang::TypeScript => match word {
            "function" => Some(TokenKind::Function),
            "class" | "interface" | "type" | "enum" | "namespace" | "module" => {
                Some(TokenKind::Type)
            }
            _ => None,
        },
        CodeLang::Python => match word {
            "def" => Some(TokenKind::Function),
            "class" => Some(TokenKind::Type),
            _ => None,
        },
        CodeLang::CLike => match word {
            "func" | "fun" | "fn" | "function" => Some(TokenKind::Function),
            "struct" | "class" | "enum" | "union" | "interface" | "trait" | "namespace"
            | "record" | "protocol" | "actor" | "type" | "typealias" => Some(TokenKind::Type),
            _ => None,
        },
    }
}

/// `true` for Python string prefixes: `r`, `b`, `u`, `f` and two-letter
/// combinations thereof (case-insensitive).
fn is_py_string_prefix(word: &str) -> bool {
    let bytes = word.as_bytes();
    if bytes.is_empty() || bytes.len() > 2 {
        return false;
    }
    bytes
        .iter()
        .all(|&c| matches!(c.to_ascii_lowercase(), b'r' | b'u' | b'b' | b'f'))
}

/// Shared lexer for Rust, JavaScript, TypeScript, Python and the generic
/// C-like languages.
///
/// The loop is deliberately a single pass over the line. Context flags:
///
/// * `pending_name`: set after `fn`, `class`, `def`, ... so the next identifier
///   is coloured as a [`TokenKind::Function`]/[`TokenKind::Type`] name;
/// * `prev_dot`: the previous significant token was `.`, so the next identifier
///   is a [`TokenKind::Property`] unless it is called (`obj.method()`);
/// * `line_start`: no non-whitespace token seen yet (needed for C-like
///   preprocessor directives at column 0).
pub(super) fn lex_code(ctx: &mut Ctx<'_>, state: LineState, lang: CodeLang) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    let mut st = LineState::default();

    // --- Continue multi-line constructs opened on a previous line. ---
    if state.block_comment > 0 && lang != CodeLang::Python {
        let nested = lang == CodeLang::Rust;
        // Non-nested languages always resume at depth 1 so a stale nested
        // depth from Rust cannot keep a JS/C-like comment open forever.
        let mut depth = if nested {
            state.block_comment.max(1)
        } else {
            1
        };
        let (end, closed) = scan_block_comment(bytes, 0, nested, &mut depth);
        ctx.push(0, end, TokenKind::Comment);
        if !closed {
            st.block_comment = depth;
            return st;
        }
        i = end;
    }
    match (lang, state.ml) {
        (CodeLang::JavaScript | CodeLang::TypeScript, MlStr::JsTemplate) => {
            let (end, closed) = scan_js_template(bytes, i);
            ctx.push(i, end, TokenKind::String);
            if !closed {
                st.ml = MlStr::JsTemplate;
                return st;
            }
            i = end;
        }
        (CodeLang::Python, MlStr::PyTripleSingle | MlStr::PyTripleDouble) => {
            let quote = if state.ml == MlStr::PyTripleSingle {
                b'\''
            } else {
                b'"'
            };
            let (end, closed) = scan_triple_body(bytes, i, quote, true);
            ctx.push(i, end, TokenKind::String);
            if !closed {
                st.ml = state.ml;
                return st;
            }
            i = end;
        }
        (CodeLang::Rust, MlStr::RustRaw) => {
            let hashes = state.raw_hashes as usize;
            let (end, closed) = scan_raw_body(bytes, i, hashes);
            ctx.push(i, end, TokenKind::String);
            if !closed {
                st.ml = MlStr::RustRaw;
                st.raw_hashes = state.raw_hashes;
                return st;
            }
            i = end;
        }
        _ => {}
    }

    let mut pending_name: Option<TokenKind> = None;
    let mut prev_dot = false;
    // A line that resumed inside a multi-line state is not at its real start.
    let mut line_start = i == 0;

    while i < n {
        let b = bytes[i];

        // Whitespace never clears the context flags (`fn  name`, `obj. field`).
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            i = skip_ws(bytes, i);
            ctx.push(start, i, TokenKind::Plain);
            continue;
        }

        // Taking the flags here means every other branch implicitly clears
        // them; the identifier branch is the only one that consumes them.
        let pending = pending_name.take();
        let was_dot = std::mem::take(&mut prev_dot);
        let was_line_start = std::mem::take(&mut line_start);

        // --- Comments ---
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') && lang != CodeLang::Python {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') && lang != CodeLang::Python {
            let nested = lang == CodeLang::Rust;
            let mut depth = 1u8;
            let (end, closed) = scan_block_comment(bytes, i + 2, nested, &mut depth);
            ctx.push(i, end, TokenKind::Comment);
            if !closed {
                st.block_comment = depth;
                return st;
            }
            i = end;
            continue;
        }
        if lang == CodeLang::Python && b == b'#' {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }

        // --- C-like preprocessor directive at the start of a line ---
        if lang == CodeLang::CLike && b == b'#' && was_line_start {
            let mut j = i + 1;
            while j < n && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            let name_start = j;
            let name_end = if j < n && is_ident_start(bytes[j]) {
                scan_ident(bytes, j)
            } else {
                j
            };
            ctx.push(i, name_end.max(i + 1), TokenKind::Macro);
            let directive = &line[name_start.min(name_end)..name_end];
            let mut k = name_end;
            // `#include <stdio.h>`: highlight the angle-bracket header path.
            if matches!(directive, "include" | "import") {
                let lt = skip_ws(bytes, k);
                if bytes.get(lt) == Some(&b'<')
                    && let Some(gt) = find_byte(bytes, lt + 1, b'>')
                {
                    ctx.push(k, lt, TokenKind::Plain);
                    ctx.push(lt, gt + 1, TokenKind::String);
                    k = gt + 1;
                }
            }
            i = k.max(i + 1);
            continue;
        }

        // --- Strings ---
        if lang == CodeLang::Rust {
            if b == b'"' {
                let end = scan_quoted(bytes, i, b'"');
                ctx.push(i, end, TokenKind::String);
                i = end;
                continue;
            }
            if b == b'\'' {
                // Distinguish `'x'` / `'\n'` char literals from `'a` lifetimes.
                let after = i + 1;
                match bytes.get(after).copied() {
                    Some(b'\\') => {
                        let end = scan_quoted(bytes, i, b'\'');
                        ctx.push(i, end, TokenKind::String);
                        i = end;
                    }
                    Some(c) => {
                        let width = utf8_width(c).min(n - after).max(1);
                        let close = after + width;
                        if bytes.get(close) == Some(&b'\'') {
                            ctx.push(i, close + 1, TokenKind::String);
                            i = close + 1;
                        } else if is_ident_start(c) {
                            let end = scan_ident(bytes, after);
                            ctx.push(i, end, TokenKind::Type);
                            i = end;
                        } else {
                            ctx.push(i, i + 1, TokenKind::Operator);
                            i += 1;
                        }
                    }
                    None => {
                        ctx.push(i, i + 1, TokenKind::Operator);
                        i += 1;
                    }
                }
                continue;
            }
        }
        if matches!(lang, CodeLang::JavaScript | CodeLang::TypeScript) {
            if b == b'"' || b == b'\'' {
                let end = scan_quoted(bytes, i, b);
                ctx.push(i, end, TokenKind::String);
                i = end;
                continue;
            }
            if b == b'`' {
                let (end, closed) = scan_js_template(bytes, i + 1);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = MlStr::JsTemplate;
                    return st;
                }
                continue;
            }
        }
        if lang == CodeLang::Python && (b == b'"' || b == b'\'') {
            if ctx.starts_with(i, &[b, b, b]) {
                let (end, closed) = scan_triple_body(bytes, i + 3, b, true);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = if b == b'"' {
                        MlStr::PyTripleDouble
                    } else {
                        MlStr::PyTripleSingle
                    };
                    return st;
                }
                continue;
            }
            let end = scan_quoted(bytes, i, b);
            ctx.push(i, end, TokenKind::String);
            i = end;
            continue;
        }
        if lang == CodeLang::CLike {
            if b == b'"' || b == b'\'' {
                let end = scan_quoted(bytes, i, b);
                ctx.push(i, end, TokenKind::String);
                i = end;
                continue;
            }
            if b == b'`' {
                // Go raw strings / Kotlin backtick identifiers (best effort).
                let end = scan_quoted_plain(bytes, i, b'`');
                ctx.push(i, end, TokenKind::String);
                i = end;
                continue;
            }
        }

        // --- Rust attributes: `#[derive]` / `#![allow]` ---
        if lang == CodeLang::Rust && b == b'#' {
            let is_attr = bytes.get(i + 1) == Some(&b'[')
                || (bytes.get(i + 1) == Some(&b'!') && bytes.get(i + 2) == Some(&b'['));
            if is_attr {
                let open = if bytes.get(i + 1) == Some(&b'!') {
                    i + 2
                } else {
                    i + 1
                };
                // `#` / `#!` as Macro, then the bracket, then the attribute name.
                ctx.push(i, open, TokenKind::Macro);
                ctx.push(open, open + 1, TokenKind::Punctuation);
                let mut j = skip_ws(bytes, open + 1);
                if j < n && is_ident_start(bytes[j]) {
                    let end = scan_ident(bytes, j);
                    ctx.push(open + 1, j, TokenKind::Plain);
                    ctx.push(j, end, TokenKind::Attribute);
                    j = end;
                } else {
                    j = open + 1;
                }
                i = j;
                continue;
            }
            ctx.push(i, i + 1, TokenKind::Operator);
            i += 1;
            continue;
        }

        // --- Python decorators / Java & C# annotations (`@name`) ---
        if (lang == CodeLang::Python || lang == CodeLang::CLike)
            && b == b'@'
            && matches!(bytes.get(i + 1).copied(), Some(c) if is_ident_start(c))
        {
            let end = scan_ident(bytes, i + 1);
            ctx.push(i, end, TokenKind::Attribute);
            i = end;
            continue;
        }

        // --- Numbers ---
        if b.is_ascii_digit() {
            let end = number_end(bytes, i).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        let leading_dot_float = matches!(
            lang,
            CodeLang::JavaScript | CodeLang::TypeScript | CodeLang::Python | CodeLang::CLike
        );
        if leading_dot_float
            && b == b'.'
            && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit())
        {
            let end = number_end(bytes, i + 1).max(i + 2);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }

        // --- Identifiers ---
        let js_ident = matches!(lang, CodeLang::JavaScript | CodeLang::TypeScript);
        if is_ident_start(b) || (js_ident && b == b'$') {
            let start = i;
            let end = if js_ident {
                scan_ident_js(bytes, i)
            } else {
                scan_ident(bytes, i)
            }
            .max(i + 1);
            let word = &line[start..end];

            // Python prefixed strings: `f"..."`, `r'...'`, `b"..."`, `rf"""..."""`.
            if lang == CodeLang::Python
                && is_py_string_prefix(word)
                && matches!(bytes.get(end).copied(), Some(q) if q == b'"' || q == b'\'')
            {
                let quote = bytes[end];
                if ctx.starts_with(end, &[quote, quote, quote]) {
                    let (str_end, closed) = scan_triple_body(bytes, end + 3, quote, true);
                    ctx.push(start, str_end, TokenKind::String);
                    i = str_end;
                    if !closed {
                        st.ml = if quote == b'"' {
                            MlStr::PyTripleDouble
                        } else {
                            MlStr::PyTripleSingle
                        };
                        return st;
                    }
                    continue;
                }
                let str_end = scan_quoted(bytes, end, quote);
                ctx.push(start, str_end, TokenKind::String);
                i = str_end;
                continue;
            }

            // Rust prefixed literals: `r"..."`, `r#"..."#`, `br#"..."#`,
            // `b"..."`, `b'x'`, `c"..."`.
            if lang == CodeLang::Rust {
                let raw_prefix = matches!(word, "r" | "br" | "cr");
                let byte_prefix = matches!(word, "b" | "c");
                if raw_prefix {
                    match bytes.get(end).copied() {
                        Some(b'"') => {
                            let (str_end, closed) = scan_raw_body(bytes, end + 1, 0);
                            ctx.push(start, str_end, TokenKind::String);
                            i = str_end;
                            if !closed {
                                st.ml = MlStr::RustRaw;
                                st.raw_hashes = 0;
                                return st;
                            }
                            continue;
                        }
                        Some(b'#') => {
                            let mut j = end + 1;
                            let mut hashes = 1usize;
                            while bytes.get(j) == Some(&b'#') {
                                hashes += 1;
                                j += 1;
                            }
                            if bytes.get(j) == Some(&b'"') {
                                let (str_end, closed) = scan_raw_body(bytes, j + 1, hashes);
                                ctx.push(start, str_end, TokenKind::String);
                                i = str_end;
                                if !closed {
                                    st.ml = MlStr::RustRaw;
                                    st.raw_hashes = hashes.min(255) as u8;
                                    return st;
                                }
                                continue;
                            }
                        }
                        _ => {}
                    }
                } else if byte_prefix {
                    match bytes.get(end).copied() {
                        Some(b'"') => {
                            let str_end = scan_quoted(bytes, end, b'"');
                            ctx.push(start, str_end, TokenKind::String);
                            i = str_end;
                            continue;
                        }
                        Some(b'\'') if word == "b" => {
                            let after = end + 1;
                            match bytes.get(after).copied() {
                                Some(b'\\') => {
                                    let str_end = scan_quoted(bytes, end, b'\'');
                                    ctx.push(start, str_end, TokenKind::String);
                                    i = str_end;
                                    continue;
                                }
                                Some(c) => {
                                    let width = utf8_width(c).min(n - after).max(1);
                                    let close = after + width;
                                    if bytes.get(close) == Some(&b'\'') {
                                        ctx.push(start, close + 1, TokenKind::String);
                                        i = close + 1;
                                        continue;
                                    }
                                }
                                None => {}
                            }
                        }
                        _ => {}
                    }
                }
            }

            // Rust macro invocation: identifier immediately followed by `!`,
            // but not the `!=` operator. This check runs before keyword
            // classification so `macro_rules!` is a macro as well.
            if lang == CodeLang::Rust
                && bytes.get(end) == Some(&b'!')
                && bytes.get(end + 1) != Some(&b'=')
            {
                ctx.push(start, end + 1, TokenKind::Macro);
                i = end + 1;
                continue;
            }

            let is_call = next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b'(');
            let kind = if was_dot {
                // `obj.field` -> Property; `obj.method()` -> Function.
                if is_call {
                    TokenKind::Function
                } else {
                    TokenKind::Property
                }
            } else {
                let bare = classify_bare(word, lang);
                if bare != TokenKind::Plain {
                    bare
                } else if let Some(pending_kind) = pending {
                    pending_kind
                } else if is_call {
                    TokenKind::Function
                } else if is_const_name(word) {
                    TokenKind::Constant
                } else if is_type_name(word) {
                    TokenKind::Type
                } else {
                    TokenKind::Plain
                }
            };
            if kind == TokenKind::Keyword
                && let Some(next) = pending_name_kind(word, lang)
            {
                pending_name = Some(next);
            }
            ctx.push(start, end, kind);
            i = end;
            continue;
        }

        // --- Operators and punctuation ---
        if b >= 0x80 {
            let width = utf8_width(b).min(n - i).max(1);
            ctx.push(i, i + width, TokenKind::Plain);
            i += width;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        if b == b'.' && bytes.get(i + 1) != Some(&b'.') && (i == 0 || bytes[i - 1] != b'.') {
            prev_dot = true;
        }
        i += 1;
    }
    st
}

#[cfg(test)]
mod tests;
