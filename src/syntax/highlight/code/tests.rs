//! Per-language tests for the shared C-like lexer family (Rust, JavaScript,
//! TypeScript, Python and the generic C-like mode).
//!
//! Kept next to `code.rs`; the tests inspect the private per-line state fields
//! that are `pub(super)` within `highlight`.

use crate::syntax::highlight::state::{LineState, MlStr};
use crate::syntax::test_support::*;
use crate::syntax::{Highlighter, Language, TokenKind, TokenSpan};

// ----- Rust -----

#[test]
fn rust_core_tokens() {
    let hl = Highlighter::new(Language::Rust);

    let line = "pub fn add(a: i32, b: i32) -> i32 { a + b }";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "pub", TokenKind::Keyword);
    assert_exact(line, &spans, "fn", TokenKind::Keyword);
    assert_exact(line, &spans, "add", TokenKind::Function);
    assert_exact(line, &spans, "i32", TokenKind::Type);
    assert_exact(line, &spans, "->", TokenKind::Operator);
    assert_plain(line, &spans, "a");
    assert_plain(line, &spans, "b");
    assert_exact(line, &spans, "+", TokenKind::Operator);

    let line = "let mut name: String = String::from(\"snow\");";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "let", TokenKind::Keyword);
    assert_exact(line, &spans, "mut", TokenKind::Keyword);
    assert_plain(line, &spans, "name");
    assert_exact(line, &spans, "String", TokenKind::Type);
    assert_exact(line, &spans, "::", TokenKind::Punctuation);
    assert_exact(line, &spans, "from", TokenKind::Function);
    assert_exact(line, &spans, "\"snow\"", TokenKind::String);

    let line = "match value { Some(v) => v, None => 0 }";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "match", TokenKind::Keyword);
    assert_plain(line, &spans, "value");
    assert_exact(line, &spans, "Some", TokenKind::Function);
    assert_exact(line, &spans, "None", TokenKind::Constant);
    assert_exact(line, &spans, "=>", TokenKind::Operator);
    assert_exact(line, &spans, "0", TokenKind::Number);
}

#[test]
fn rust_strings_chars_lifetimes_comments_and_macros() {
    let hl = Highlighter::new(Language::Rust);
    let lines = [
        "// line comment",
        "/* outer /* inner */ still outer */",
        "let name = \"snow\\n\";",
        "let raw = r#\"raw \" string\"#;",
        "let c = 'x'; let life: &'static str; let nl = '\\n';",
        "println!(\"hello {}\", MAX_LEN);",
        "#[derive(Debug, Clone)]",
        "struct Widget { value: Option<Vec<u8>> }",
        "if a != b { vec![1_u32, 0xff]; }",
    ];
    let spans = highlight_lines(&hl, &lines);

    assert_eq!(spans[0].len(), 1);
    assert_exact(lines[0], &spans[0], "// line comment", TokenKind::Comment);
    assert_eq!(spans[1].len(), 1);
    assert_exact(
        lines[1],
        &spans[1],
        "/* outer /* inner */ still outer */",
        TokenKind::Comment,
    );

    assert_exact(lines[2], &spans[2], "let", TokenKind::Keyword);
    assert_plain(lines[2], &spans[2], "name");
    assert_exact(lines[2], &spans[2], "=", TokenKind::Operator);
    assert_exact(lines[2], &spans[2], "\"snow\\n\"", TokenKind::String);

    assert_exact(
        lines[3],
        &spans[3],
        "r#\"raw \" string\"#",
        TokenKind::String,
    );

    assert_exact(lines[4], &spans[4], "'x'", TokenKind::String);
    assert_exact(lines[4], &spans[4], "'static", TokenKind::Type);
    assert_exact(lines[4], &spans[4], "'\\n'", TokenKind::String);
    assert_exact(lines[4], &spans[4], "str", TokenKind::Type);

    assert_exact(lines[5], &spans[5], "println!", TokenKind::Macro);
    assert_exact(lines[5], &spans[5], "\"hello {}\"", TokenKind::String);
    assert_exact(lines[5], &spans[5], "MAX_LEN", TokenKind::Constant);

    assert_exact(lines[6], &spans[6], "#", TokenKind::Macro);
    assert_exact(lines[6], &spans[6], "derive", TokenKind::Attribute);
    assert_exact(lines[6], &spans[6], "Debug", TokenKind::Type);
    assert_exact(lines[6], &spans[6], "Clone", TokenKind::Type);

    assert_exact(lines[7], &spans[7], "struct", TokenKind::Keyword);
    assert_exact(lines[7], &spans[7], "Widget", TokenKind::Type);
    assert_plain(lines[7], &spans[7], "value");
    assert_exact(lines[7], &spans[7], "Option", TokenKind::Type);
    assert_exact(lines[7], &spans[7], "Vec", TokenKind::Type);
    assert_exact(lines[7], &spans[7], "u8", TokenKind::Type);
    assert_exact(lines[7], &spans[7], ">>", TokenKind::Operator);

    assert_exact(lines[8], &spans[8], "if", TokenKind::Keyword);
    assert_exact(lines[8], &spans[8], "!=", TokenKind::Operator);
    assert_exact(lines[8], &spans[8], "vec!", TokenKind::Macro);
    assert_exact(lines[8], &spans[8], "1_u32", TokenKind::Number);
    assert_exact(lines[8], &spans[8], "0xff", TokenKind::Number);
}

#[test]
fn rust_nested_block_comment_and_raw_string_states() {
    let hl = Highlighter::new(Language::Rust);

    let lines = [
        "let a = 1; /* start",
        "fn inside_comment() { let b = 2; }",
        "/* nested */ still comment",
        "end */ let c = 3;",
    ];
    let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
    assert_spans(lines[0], &s0);
    assert_eq!(st0.block_comment, 1);
    assert_exact(lines[0], &s0, "let", TokenKind::Keyword);
    assert_exact(lines[0], &s0, "1", TokenKind::Number);
    assert_exact(lines[0], &s0, "/* start", TokenKind::Comment);

    let (s1, st1) = hl.highlight_line(lines[1], st0);
    assert_spans(lines[1], &s1);
    assert_eq!(st1.block_comment, 1);
    assert_eq!(s1.len(), 1);
    assert_exact(lines[1], &s1, lines[1], TokenKind::Comment);

    let (s2, st2) = hl.highlight_line(lines[2], st1);
    assert_spans(lines[2], &s2);
    assert_eq!(st2.block_comment, 1);
    assert_eq!(s2.len(), 1);
    assert_exact(lines[2], &s2, lines[2], TokenKind::Comment);

    let (s3, st3) = hl.highlight_line(lines[3], st2);
    assert_spans(lines[3], &s3);
    assert_eq!(st3, LineState::default());
    assert_exact(lines[3], &s3, "end */", TokenKind::Comment);
    assert_exact(lines[3], &s3, "let", TokenKind::Keyword);
    assert_plain(lines[3], &s3, "c");
    assert_exact(lines[3], &s3, "3", TokenKind::Number);

    // Raw strings can span lines too.
    let lines = [
        "let s = r#\"line one",
        "fn not_a_keyword()",
        "end\"#; let after = 1;",
    ];
    let (r0, rst0) = hl.highlight_line(lines[0], LineState::default());
    assert_spans(lines[0], &r0);
    assert_eq!(rst0.ml, MlStr::RustRaw);
    assert_eq!(rst0.raw_hashes, 1);
    assert_exact(lines[0], &r0, "let", TokenKind::Keyword);
    assert_exact(lines[0], &r0, "r#\"line one", TokenKind::String);

    let (r1, rst1) = hl.highlight_line(lines[1], rst0);
    assert_spans(lines[1], &r1);
    assert_eq!(rst1.ml, MlStr::RustRaw);
    assert_eq!(r1.len(), 1);
    assert_exact(lines[1], &r1, "fn not_a_keyword()", TokenKind::String);

    let (r2, rst2) = hl.highlight_line(lines[2], rst1);
    assert_spans(lines[2], &r2);
    assert_eq!(rst2, LineState::default());
    assert_exact(lines[2], &r2, "end\"#", TokenKind::String);
    assert_exact(lines[2], &r2, "let", TokenKind::Keyword);
    assert_plain(lines[2], &r2, "after");
    assert_exact(lines[2], &r2, "1", TokenKind::Number);
}

#[test]
fn rust_byte_strings_line_comments_shadow_types() {
    let hl = Highlighter::new(Language::Rust);
    let line = "let bytes = b\"abc\"; let ch = b'x'; let x = r\"a\\b\";";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "b\"abc\"", TokenKind::String);
    assert_exact(line, &spans, "b'x'", TokenKind::String);
    // Raw strings do not process backslash escapes.
    assert_exact(line, &spans, "r\"a\\b\"", TokenKind::String);

    // `//` inside a string does not start a comment, and a comment hides a
    // would-be keyword.
    let line = "let s = \"// not a comment\"; // real comment let";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "\"// not a comment\"", TokenKind::String);
    assert_exact(line, &spans, "// real comment let", TokenKind::Comment);
}

// ----- JavaScript / TypeScript -----

#[test]
fn javascript_template_literal_spanning_three_lines() {
    let hl = Highlighter::new(Language::JavaScript);
    let lines = [
        "const tpl = `first ${name}",
        "second \\`escaped\\` backtick",
        "third`; const after = 42;",
        "// comment with ` backtick",
        "let s = \"str\\\"ing\";",
    ];

    let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
    assert_spans(lines[0], &s0);
    assert_eq!(st0.ml, MlStr::JsTemplate);
    assert_exact(lines[0], &s0, "const", TokenKind::Keyword);
    assert_plain(lines[0], &s0, "tpl");
    assert_exact(lines[0], &s0, "=", TokenKind::Operator);
    assert_exact(lines[0], &s0, "`first ${name}", TokenKind::String);

    let (s1, st1) = hl.highlight_line(lines[1], st0);
    assert_spans(lines[1], &s1);
    assert_eq!(st1.ml, MlStr::JsTemplate);
    assert_eq!(s1.len(), 1);
    assert_exact(
        lines[1],
        &s1,
        "second \\`escaped\\` backtick",
        TokenKind::String,
    );

    let (s2, st2) = hl.highlight_line(lines[2], st1);
    assert_spans(lines[2], &s2);
    assert_eq!(st2, LineState::default());
    assert_exact(lines[2], &s2, "third`", TokenKind::String);
    assert_exact(lines[2], &s2, ";", TokenKind::Punctuation);
    assert_exact(lines[2], &s2, "const", TokenKind::Keyword);
    assert_plain(lines[2], &s2, "after");
    assert_exact(lines[2], &s2, "=", TokenKind::Operator);
    assert_exact(lines[2], &s2, "42", TokenKind::Number);

    let (s3, st3) = hl.highlight_line(lines[3], st2);
    assert_spans(lines[3], &s3);
    assert_eq!(st3, LineState::default());
    assert_eq!(s3.len(), 1);
    assert_exact(
        lines[3],
        &s3,
        "// comment with ` backtick",
        TokenKind::Comment,
    );

    let (s4, st4) = hl.highlight_line(lines[4], st3);
    assert_spans(lines[4], &s4);
    assert_eq!(st4, LineState::default());
    assert_exact(lines[4], &s4, "let", TokenKind::Keyword);
    assert_plain(lines[4], &s4, "s");
    assert_exact(lines[4], &s4, "\"str\\\"ing\"", TokenKind::String);
}

#[test]
fn javascript_functions_properties_and_operators() {
    let hl = Highlighter::new(Language::JavaScript);
    let line = "const el = document.getElementById(\"app\"); // grab";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "const", TokenKind::Keyword);
    assert_plain(line, &spans, "el");
    assert_plain(line, &spans, "document");
    assert_exact(line, &spans, "getElementById", TokenKind::Function);
    assert_exact(line, &spans, "\"app\"", TokenKind::String);
    assert_exact(line, &spans, "// grab", TokenKind::Comment);

    let line = "const o = { a: 1 }; o.field = obj.other;";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "field", TokenKind::Property);
    assert_exact(line, &spans, "other", TokenKind::Property);

    // Division is not mistaken for a regex literal or comment.
    let line = "const half = total / 2; /* block */ const done = true;";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "/", TokenKind::Operator);
    assert_exact(line, &spans, "2", TokenKind::Number);
    assert_exact(line, &spans, "/* block */", TokenKind::Comment);
    assert_exact(line, &spans, "true", TokenKind::Constant);

    // JSX-ish markup must not break coverage; strings are still strings.
    let line = "<div className=\"x\">Hello</div>";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "\"x\"", TokenKind::String);
    assert_plain(line, &spans, "className");
}

#[test]
fn typescript_keywords_and_types() {
    let hl = Highlighter::new(Language::TypeScript);
    let lines = [
        "interface User { readonly id: number; name?: string; }",
        "type Pair<T> = [T, T];",
        "enum Color { Red, Green }",
        "function greet(user: User): string { return user.name ?? \"anon\"; }",
        "const n = 1_000 as number;",
    ];
    let spans = highlight_lines(&hl, &lines);

    let l0 = lines[0];
    assert_exact(l0, &spans[0], "interface", TokenKind::Keyword);
    assert_exact(l0, &spans[0], "User", TokenKind::Type);
    assert_exact(l0, &spans[0], "readonly", TokenKind::Keyword);
    assert_plain(l0, &spans[0], "id");
    assert_exact(l0, &spans[0], "number", TokenKind::Type);
    assert_exact(l0, &spans[0], "string", TokenKind::Type);
    assert_exact(l0, &spans[0], "?", TokenKind::Operator);

    let l1 = lines[1];
    assert_exact(l1, &spans[1], "type", TokenKind::Keyword);
    assert_exact(l1, &spans[1], "Pair", TokenKind::Type);
    assert_exact(l1, &spans[1], "T", TokenKind::Type);

    let l2 = lines[2];
    assert_exact(l2, &spans[2], "enum", TokenKind::Keyword);
    assert_exact(l2, &spans[2], "Color", TokenKind::Type);
    assert_exact(l2, &spans[2], "Red", TokenKind::Type);
    assert_exact(l2, &spans[2], "Green", TokenKind::Type);

    let l3 = lines[3];
    assert_exact(l3, &spans[3], "function", TokenKind::Keyword);
    assert_exact(l3, &spans[3], "greet", TokenKind::Function);
    assert_exact(l3, &spans[3], "User", TokenKind::Type);
    assert_exact(l3, &spans[3], "string", TokenKind::Type);
    assert_exact(l3, &spans[3], "return", TokenKind::Keyword);
    assert_exact(l3, &spans[3], "name", TokenKind::Property);
    assert_exact(l3, &spans[3], "??", TokenKind::Operator);
    assert_exact(l3, &spans[3], "\"anon\"", TokenKind::String);

    let l4 = lines[4];
    assert_exact(l4, &spans[4], "const", TokenKind::Keyword);
    assert_exact(l4, &spans[4], "1_000", TokenKind::Number);
    assert_exact(l4, &spans[4], "as", TokenKind::Keyword);
    assert_exact(l4, &spans[4], "number", TokenKind::Type);

    // TS-only keywords must stay plain in plain JavaScript.
    let js = Highlighter::new(Language::JavaScript);
    let line = "interface Foo {}";
    let spans = one(&js, line);
    assert_plain(line, &spans, "interface");
    assert_exact(line, &spans, "Foo", TokenKind::Type);
}

// ----- Python -----

#[test]
fn python_triple_quoted_strings_span_lines() {
    let hl = Highlighter::new(Language::Python);
    let lines = [
        "\"\"\"Module docstring",
        "still inside the docstring def class",
        "\"\"\"def foo(x: int) -> str:",
        "    return \"hi\"  # done",
        "class Bar(Base):",
        "    @staticmethod",
        "    def baz(self):",
        "        flag = True",
        "        return None if flag else f\"v={flag}\"",
    ];

    let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
    assert_spans(lines[0], &s0);
    assert_eq!(st0.ml, MlStr::PyTripleDouble);
    assert_eq!(s0.len(), 1);
    assert_exact(lines[0], &s0, "\"\"\"Module docstring", TokenKind::String);

    let (s1, st1) = hl.highlight_line(lines[1], st0);
    assert_spans(lines[1], &s1);
    assert_eq!(st1.ml, MlStr::PyTripleDouble);
    assert_eq!(s1.len(), 1);
    assert_exact(
        lines[1],
        &s1,
        "still inside the docstring def class",
        TokenKind::String,
    );

    let (s2, st2) = hl.highlight_line(lines[2], st1);
    assert_spans(lines[2], &s2);
    assert_eq!(st2, LineState::default());
    assert_exact(lines[2], &s2, "\"\"\"", TokenKind::String);
    assert_exact(lines[2], &s2, "def", TokenKind::Keyword);
    assert_exact(lines[2], &s2, "foo", TokenKind::Function);
    assert_plain(lines[2], &s2, "x");
    assert_exact(lines[2], &s2, "int", TokenKind::Type);
    assert_exact(lines[2], &s2, "->", TokenKind::Operator);
    assert_exact(lines[2], &s2, "str", TokenKind::Type);

    let mut state = st2;
    let mut rest: Vec<Vec<TokenSpan>> = Vec::new();
    for line in &lines[3..] {
        let (spans, next) = hl.highlight_line(line, state);
        assert_spans(line, &spans);
        rest.push(spans);
        state = next;
    }
    assert_exact(lines[3], &rest[0], "return", TokenKind::Keyword);
    assert_exact(lines[3], &rest[0], "\"hi\"", TokenKind::String);
    assert_exact(lines[3], &rest[0], "# done", TokenKind::Comment);
    assert_exact(lines[4], &rest[1], "class", TokenKind::Keyword);
    assert_exact(lines[4], &rest[1], "Bar", TokenKind::Type);
    assert_exact(lines[4], &rest[1], "Base", TokenKind::Type);
    assert_exact(lines[5], &rest[2], "@staticmethod", TokenKind::Attribute);
    assert_exact(lines[6], &rest[3], "def", TokenKind::Keyword);
    assert_exact(lines[6], &rest[3], "baz", TokenKind::Function);
    assert_exact(lines[6], &rest[3], "self", TokenKind::Keyword);
    assert_plain(lines[7], &rest[4], "flag");
    assert_exact(lines[7], &rest[4], "True", TokenKind::Constant);
    assert_exact(lines[8], &rest[5], "return", TokenKind::Keyword);
    assert_exact(lines[8], &rest[5], "None", TokenKind::Constant);
    assert_exact(lines[8], &rest[5], "if", TokenKind::Keyword);
    assert_exact(lines[8], &rest[5], "else", TokenKind::Keyword);
    assert_exact(lines[8], &rest[5], "f\"v={flag}\"", TokenKind::String);
    assert_eq!(state, LineState::default());
}

#[test]
fn python_single_triple_quotes_and_prefixed_strings() {
    let hl = Highlighter::new(Language::Python);
    let lines = [
        "x = '''one",
        "two''' + \"three\"",
        "r = r\"raw\\n\"  # note",
    ];
    let (s0, st0) = hl.highlight_line(lines[0], LineState::default());
    assert_spans(lines[0], &s0);
    assert_eq!(st0.ml, MlStr::PyTripleSingle);
    assert_plain(lines[0], &s0, "x");
    assert_exact(lines[0], &s0, "'''one", TokenKind::String);

    let (s1, st1) = hl.highlight_line(lines[1], st0);
    assert_spans(lines[1], &s1);
    assert_eq!(st1, LineState::default());
    assert_exact(lines[1], &s1, "two'''", TokenKind::String);
    assert_exact(lines[1], &s1, "+", TokenKind::Operator);
    assert_exact(lines[1], &s1, "\"three\"", TokenKind::String);

    let (s2, st2) = hl.highlight_line(lines[2], st1);
    assert_spans(lines[2], &s2);
    assert_eq!(st2, LineState::default());
    assert_exact(lines[2], &s2, "r\"raw\\n\"", TokenKind::String);
    assert_exact(lines[2], &s2, "# note", TokenKind::Comment);
}

#[test]
fn python_escaped_triple_quote_does_not_close() {
    let hl = Highlighter::new(Language::Python);
    let line = "s = \"\"\"a \\\"\"\" still inside";
    let (spans, state) = hl.highlight_line(line, LineState::default());
    assert_spans(line, &spans);
    assert_eq!(state.ml, MlStr::PyTripleDouble);
    assert_eq!(spans.last().unwrap().kind, TokenKind::String);
}

// ----- C-like -----

#[test]
fn clike_preprocessor_comments_and_functions() {
    let hl = Highlighter::new(Language::CLike);
    let lines = [
        "#include <stdio.h>",
        "#define MAX_LEN 10",
        "/* block start",
        "int still_comment = 1;",
        "end */ int main(void) { // entry",
        "    printf(\"hi %d\\n\", MAX_LEN);",
        "    return 0;",
        "}",
        "struct Point { int x; };",
    ];
    let spans = highlight_lines(&hl, &lines);

    assert_exact(lines[0], &spans[0], "#include", TokenKind::Macro);
    assert_exact(lines[0], &spans[0], "<stdio.h>", TokenKind::String);
    assert_exact(lines[1], &spans[1], "#define", TokenKind::Macro);
    assert_exact(lines[1], &spans[1], "MAX_LEN", TokenKind::Constant);
    assert_exact(lines[1], &spans[1], "10", TokenKind::Number);
    assert_eq!(spans[2].len(), 1);
    assert_exact(lines[2], &spans[2], "/* block start", TokenKind::Comment);
    assert_eq!(spans[3].len(), 1);
    assert_exact(lines[3], &spans[3], lines[3], TokenKind::Comment);
    assert_exact(lines[4], &spans[4], "end */", TokenKind::Comment);
    assert_exact(lines[4], &spans[4], "int", TokenKind::Type);
    assert_exact(lines[4], &spans[4], "main", TokenKind::Function);
    assert_exact(lines[4], &spans[4], "void", TokenKind::Type);
    assert_exact(lines[4], &spans[4], "// entry", TokenKind::Comment);
    assert_exact(lines[5], &spans[5], "printf", TokenKind::Function);
    assert_exact(lines[5], &spans[5], "\"hi %d\\n\"", TokenKind::String);
    assert_exact(lines[5], &spans[5], "MAX_LEN", TokenKind::Constant);
    assert_exact(lines[6], &spans[6], "return", TokenKind::Keyword);
    assert_exact(lines[6], &spans[6], "0", TokenKind::Number);
    assert_exact(lines[8], &spans[8], "struct", TokenKind::Keyword);
    assert_exact(lines[8], &spans[8], "Point", TokenKind::Type);
    assert_plain(lines[8], &spans[8], "x");
}

#[test]
fn clike_keywords_classes_and_go_style_functions() {
    let hl = Highlighter::new(Language::CLike);

    let line = "public class Foo extends Bar { }";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "public", TokenKind::Keyword);
    assert_exact(line, &spans, "class", TokenKind::Keyword);
    assert_exact(line, &spans, "Foo", TokenKind::Type);
    assert_exact(line, &spans, "extends", TokenKind::Keyword);
    assert_exact(line, &spans, "Bar", TokenKind::Type);

    let line = "func add(a int, b int) int { return a + b }";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "func", TokenKind::Keyword);
    assert_exact(line, &spans, "add", TokenKind::Function);
    assert_exact(line, &spans, "int", TokenKind::Type);
    assert_plain(line, &spans, "a");
    assert_exact(line, &spans, "return", TokenKind::Keyword);

    let line = "let msg = \"hi\"; // note";
    let spans = one(&hl, line);
    assert_exact(line, &spans, "let", TokenKind::Keyword);
    assert_exact(line, &spans, "\"hi\"", TokenKind::String);
    assert_exact(line, &spans, "// note", TokenKind::Comment);
}
