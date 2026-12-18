//! Highlighter entry point and language dispatch.
//!
//! [`Highlighter`] owns the selected [`Language`] and sends each line to the
//! matching lexer. [`LineState`] carries the few constructs that span lines
//! from one call to the next.
//!
//! Lexers live in one module per language family:
//!
//! * `code` is the shared lexer for Rust, JavaScript, TypeScript, Python and
//!   the generic C-like family;
//! * `json`, `html`, `css`, `markdown`, `toml`, `yaml` and `shell` each have a
//!   dedicated lexer.
//!
//! All of them build spans through the shared `Ctx` collector in
//! `crate::syntax::lexer`, so the output contract (contiguous, merged,
//! UTF-8-boundary spans covering the whole line) holds for every language.

mod code;
mod css;
mod html;
mod json;
mod markdown;
mod shell;
mod state;
mod toml;
mod yaml;

use crate::syntax::language::Language;
use crate::syntax::lexer::Ctx;
#[cfg(debug_assertions)]
use crate::syntax::lexer::debug_check_spans;
use crate::syntax::token::{TokenKind, TokenSpan};

use code::{CodeLang, lex_code};
use css::lex_css;
use html::lex_html;
use json::lex_json;
use markdown::lex_markdown;
use shell::lex_shell;
use toml::lex_toml;
use yaml::lex_yaml;

pub use state::LineState;

/// Line-oriented syntax highlighter.
///
/// Create one per editor buffer and call [`Highlighter::highlight_line`] for
/// each visible line, threading the returned [`LineState`] into the next line.
pub struct Highlighter {
    language: Language,
}

impl Highlighter {
    /// Create a highlighter for `language`.
    pub fn new(language: Language) -> Self {
        Self { language }
    }

    /// The language this highlighter is currently configured for.
    pub fn language(&self) -> Language {
        self.language
    }

    /// Switch the language. The caller is responsible for discarding any
    /// cached per-line states (stale states are also ignored safely).
    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    /// Tokenize one line (which must not contain a `'\n'`, the UI strips line
    /// endings). `state` is the state at the end of the previous line.
    ///
    /// Returns the spans covering the line completely and the state at the end
    /// of this line. An empty line produces no spans.
    pub fn highlight_line(&self, line: &str, state: LineState) -> (Vec<TokenSpan>, LineState) {
        let mut ctx = Ctx::new(line);
        let end_state = match self.language {
            Language::PlainText => {
                if !line.is_empty() {
                    ctx.push(0, line.len(), TokenKind::Plain);
                }
                LineState::default()
            }
            Language::Rust => lex_code(&mut ctx, state, CodeLang::Rust),
            Language::JavaScript => lex_code(&mut ctx, state, CodeLang::JavaScript),
            Language::TypeScript => lex_code(&mut ctx, state, CodeLang::TypeScript),
            Language::Json => lex_json(&mut ctx),
            Language::Python => lex_code(&mut ctx, state, CodeLang::Python),
            Language::Html => lex_html(&mut ctx, state),
            Language::Css => lex_css(&mut ctx, state),
            Language::Markdown => lex_markdown(&mut ctx, state),
            Language::Toml => lex_toml(&mut ctx, state),
            Language::Yaml => lex_yaml(&mut ctx),
            Language::CLike => lex_code(&mut ctx, state, CodeLang::CLike),
            Language::Shell => lex_shell(&mut ctx),
        };
        #[cfg(debug_assertions)]
        debug_check_spans(line, &ctx.out);
        (ctx.out, end_state)
    }
}

#[cfg(test)]
mod tests {
    use crate::syntax::highlight::state::MlStr;
    use crate::syntax::test_support::*;
    use crate::syntax::{Highlighter, Language, LineState, TokenKind, TokenSpan};

    // ----- API and general contracts -----

    #[test]
    fn highlighter_accessors_and_state_traits() {
        let mut hl = Highlighter::new(Language::Rust);
        assert_eq!(hl.language(), Language::Rust);
        hl.set_language(Language::Python);
        assert_eq!(hl.language(), Language::Python);
        let state = LineState::default();
        let copy = state;
        assert_eq!(state, copy);
        assert_ne!(
            state,
            LineState {
                block_comment: 1,
                ..state
            }
        );
    }

    #[test]
    fn plain_text_unicode_and_empty_lines() {
        let hl = Highlighter::new(Language::PlainText);
        let line = "héllo wörld 🚀";
        let (spans, state) = hl.highlight_line(line, LineState::default());
        assert_spans(line, &spans);
        assert_eq!(
            spans,
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                kind: TokenKind::Plain
            }]
        );
        assert_eq!(state, LineState::default());

        let (spans, state) = hl.highlight_line("", LineState::default());
        assert!(spans.is_empty());
        assert_eq!(state, LineState::default());

        let (spans, state) = hl.highlight_line("x", LineState::default());
        assert_eq!(
            spans,
            vec![TokenSpan {
                start: 0,
                end: 1,
                kind: TokenKind::Plain
            }]
        );
        assert_eq!(state, LineState::default());
    }

    #[test]
    fn empty_and_whitespace_lines_are_plain_for_every_language() {
        for &lang in Language::all() {
            let hl = Highlighter::new(lang);
            let (spans, state) = hl.highlight_line("", LineState::default());
            assert!(
                spans.is_empty(),
                "{lang:?} produced spans for an empty line: {spans:?}"
            );
            assert_eq!(
                state,
                LineState::default(),
                "{lang:?} changed state on an empty line"
            );

            let ws = " \t  ";
            let (spans, state) = hl.highlight_line(ws, LineState::default());
            assert_spans(ws, &spans);
            assert_eq!(
                spans,
                vec![TokenSpan {
                    start: 0,
                    end: ws.len(),
                    kind: TokenKind::Plain
                }],
                "{lang:?} whitespace line"
            );
            assert_eq!(
                state,
                LineState::default(),
                "{lang:?} changed state on a whitespace line"
            );
        }
    }

    #[test]
    fn unicode_spans_stay_on_char_boundaries() {
        let rust = Highlighter::new(Language::Rust);
        let line = "let café = \"日本語 🚀\"; // naïve";
        let spans = one(&rust, line);
        assert_exact(line, &spans, "let", TokenKind::Keyword);
        assert_plain(line, &spans, "café");
        assert_exact(line, &spans, "=", TokenKind::Operator);
        assert_exact(line, &spans, "\"日本語 🚀\"", TokenKind::String);
        assert_exact(line, &spans, "// naïve", TokenKind::Comment);

        let py = Highlighter::new(Language::Python);
        let line = "变量 = '值'  # 注释";
        let spans = one(&py, line);
        assert_plain(line, &spans, "变量");
        assert_exact(line, &spans, "=", TokenKind::Operator);
        assert_exact(line, &spans, "'值'", TokenKind::String);
        assert_exact(line, &spans, "# 注释", TokenKind::Comment);

        let json = Highlighter::new(Language::Json);
        let line = "{\"clé\": \"välue ☃\"}";
        let spans = one(&json, line);
        assert_exact(line, &spans, "\"clé\"", TokenKind::Property);
        assert_exact(line, &spans, "\"välue ☃\"", TokenKind::String);

        let html = Highlighter::new(Language::Html);
        let line = "<p>héllo</p>";
        let spans = one(&html, line);
        assert_exact(line, &spans, "<p", TokenKind::Tag);
        assert_plain(line, &spans, "héllo");
        assert_exact(line, &spans, "</p", TokenKind::Tag);

        let md = Highlighter::new(Language::Markdown);
        let line = "# Héllo 🚀";
        let spans = one(&md, line);
        assert_exact(line, &spans, "# Héllo 🚀", TokenKind::Heading);

        let shell = Highlighter::new(Language::Shell);
        let line = "echo \"héllo\" # wörld";
        let spans = one(&shell, line);
        assert_exact(line, &spans, "echo", TokenKind::Function);
        assert_exact(line, &spans, "\"héllo\"", TokenKind::String);
        assert_exact(line, &spans, "# wörld", TokenKind::Comment);
    }

    #[test]
    fn stale_line_state_from_other_languages_is_ignored() {
        let rust = Highlighter::new(Language::Rust);
        let (_, stale_block) = rust.highlight_line("/*", LineState::default());
        let (_, stale_raw) = rust.highlight_line("let s = r#\"\"", LineState::default());
        assert_eq!(stale_block.block_comment, 1);
        assert_eq!(stale_raw.ml, MlStr::RustRaw);
        assert_eq!(stale_raw.raw_hashes, 1);

        let json = Highlighter::new(Language::Json);
        let line = r#"{"a": 1}"#;
        for stale in [stale_block, stale_raw] {
            let (spans, state) = json.highlight_line(line, stale);
            assert_spans(line, &spans);
            assert_exact(line, &spans, r#""a""#, TokenKind::Property);
            assert_exact(line, &spans, "1", TokenKind::Number);
            assert_eq!(state, LineState::default());
        }

        let python = Highlighter::new(Language::Python);
        let line = "def f(): pass";
        let (spans, state) = python.highlight_line(line, stale_block);
        assert_spans(line, &spans);
        assert_exact(line, &spans, "def", TokenKind::Keyword);
        assert_exact(line, &spans, "f", TokenKind::Function);
        assert_exact(line, &spans, "pass", TokenKind::Keyword);
        assert_eq!(state, LineState::default());

        let js = Highlighter::new(Language::JavaScript);
        let line = "let x = 1;";
        let (spans, state) = js.highlight_line(line, stale_raw);
        assert_spans(line, &spans);
        assert_exact(line, &spans, "let", TokenKind::Keyword);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_eq!(state, LineState::default());

        // A nested Rust block-comment depth must not leak into C-like.
        let (_, deep) = rust.highlight_line("/* /* /*", LineState::default());
        assert_eq!(deep.block_comment, 3);
        let clike = Highlighter::new(Language::CLike);
        let lines = ["end */ int x = 1;"];
        let (spans, state) = clike.highlight_line(lines[0], deep);
        assert_spans(lines[0], &spans);
        assert_exact(lines[0], &spans, "end */", TokenKind::Comment);
        assert_exact(lines[0], &spans, "int", TokenKind::Type);
        assert_eq!(state, LineState::default());

        let plain = Highlighter::new(Language::PlainText);
        let line = "still plain /* not a comment";
        let (spans, state) = plain.highlight_line(line, stale_block);
        assert_eq!(
            spans,
            vec![TokenSpan {
                start: 0,
                end: line.len(),
                kind: TokenKind::Plain
            }]
        );
        assert_eq!(state, LineState::default());
    }

    #[test]
    fn span_contract_holds_for_tricky_lines_in_every_language() {
        // Lines chosen to exercise unterminated strings/comments, lone
        // delimiters, multi-byte characters and empty fragments.
        let tricky = [
            "",
            " ",
            "\t  ",
            "'",
            "\"",
            "`",
            "\\",
            "\\\\",
            "\\\"",
            "/*",
            "*/",
            "/*/",
            "//",
            "<!--",
            "-->",
            "<",
            ">",
            "<>",
            "<div",
            "</div>",
            "<?xml",
            "<!DOCTYPE",
            "#",
            "##",
            "# Heading",
            "```",
            "~~~",
            "\"\"\"",
            "'''",
            "r#\"\"#",
            "r#\"open",
            "\"\"\"open",
            "'''open",
            "`open",
            "/* open",
            "<!-- open",
            "key: value",
            "key:",
            "a = b",
            "arr = [1, 2.5, 0xff]",
            "1.2.3",
            "0x",
            "0b",
            "0o",
            "1e",
            "1e+",
            "1_000u32",
            "-",
            ".",
            "..",
            "->",
            "=>",
            "!=",
            "==",
            "::",
            "$$",
            "${",
            "$(cmd)",
            "$'x'",
            "$VAR",
            "@decorator",
            "#[derive(Debug)]",
            "café = \"日本語 🚀\"",
            "变量 = '值' # 注释",
            "é",
            "🚀🚀",
            "a\tb  c",
            "}}}}{{{{",
            "()[]{}",
            "\"unterminated",
            "'unterminated",
            "`unterminated",
            "<!-- unterminated",
            "<a href=\"x\">text</a>",
            "fn foo<'a>(x: &'a str) -> &'a str { x }",
            "const s = `a ${b} \\` c",
            "def f(x: int) -> str: return f\"{x}\"",
            "name: \"value\" # note",
            "[table]",
            "key = 1",
        ];

        // States produced by every language's tricky input; each language is
        // additionally exercised with the states produced by all languages seen
        // so far, so stale-state isolation is covered too.
        let mut known_states: Vec<LineState> = vec![LineState::default()];
        for &lang in Language::all() {
            let hl = Highlighter::new(lang);
            let mut produced = Vec::new();
            for line in tricky {
                let (spans, state) = hl.highlight_line(line, LineState::default());
                assert_spans(line, &spans);
                if state != LineState::default() {
                    produced.push(state);
                }
            }
            known_states.extend(produced);
            for &state in &known_states {
                for line in tricky {
                    let (spans, _) = hl.highlight_line(line, state);
                    assert_spans(line, &spans);
                }
            }
            // Chaining all lines together exercises multi-line state handoff.
            let mut state = LineState::default();
            for line in tricky {
                let (spans, next) = hl.highlight_line(line, state);
                assert_spans(line, &spans);
                state = next;
            }
        }
    }
}
