//! Hand-written, line-based syntax highlighting for SnowEditor.
//!
//! The highlighter is deliberately dependency-free (`std` only) and designed to
//! run for every visible editor line on every frame:
//!
//! * one pass over the bytes of a line — no regexes and no per-token string
//!   allocations;
//! * a small, `Copy` [`LineState`] that carries the few constructs which can
//!   span lines (block comments, JS template literals, Python triple-quoted
//!   strings, HTML comments / raw `<script>`/`<style>` content, Markdown
//!   fenced code blocks, TOML multi-line strings, CSS `{ ... }` nesting);
//! * output is a contiguous, non-overlapping list of [`TokenSpan`]s covering
//!   the whole line, with adjacent equal kinds merged, so the UI can turn every
//!   span straight into a layout section.
//!
//! Architecture:
//!
//! * [`Language`] (`language.rs`) performs extension / well-known-file-name
//!   detection and exposes display labels.
//! * [`TokenKind`] / [`TokenSpan`] (`token.rs`) define the output tokens.
//! * `keywords.rs` holds the per-language keyword/type/literal predicate
//!   tables.
//! * `lexer.rs` owns the shared byte scanners (`scan_ident`, `scan_quoted`,
//!   `number_end`, `scan_block_comment`, ...), the `Ctx` span collector that
//!   merges adjacent equal kinds and guarantees the span contract, and the
//!   debug-only span verification.
//! * [`Highlighter`] and the lexers live in `highlight/`: its `mod.rs`
//!   dispatches each line to `code.rs` (the shared lexer for Rust, JavaScript,
//!   TypeScript, Python and the generic C/C++/C#/Java/Go/Kotlin/Swift/Zig
//!   mode) or to the dedicated `json`, `html`, `css`, `markdown`, `toml`,
//!   `yaml` and `shell` lexers, which reuse the same scanners.
//! * `symbols.rs` is the separate heuristic symbol index for "Go to Symbol".
//!
//! Module layout (this file is only the public façade):
//!
//! ```text
//! syntax/
//!   mod.rs            module docs, declarations and public re-exports
//!   language.rs       Language enum, detection and labels
//!   token.rs          TokenKind and TokenSpan
//!   keywords.rs       keyword/type/literal/builtin predicate tables
//!   lexer.rs          shared scanners, Ctx span collector, span debug checks
//!   highlight/
//!     mod.rs          Highlighter and per-language dispatch
//!     state.rs        LineState and multi-line string state
//!     code.rs         shared C-like lexer (Rust, JS, TS, Python, C-like)
//!     code/tests.rs   tests for the shared code lexer family
//!     json.rs         JSON lexer
//!     html.rs         HTML/XML lexer
//!     css.rs          CSS lexer
//!     markdown.rs     Markdown lexer
//!     toml.rs         TOML lexer
//!     yaml.rs         YAML lexer
//!     shell.rs        Shell lexer
//!   symbols.rs        heuristic symbol index for "Go to Symbol"
//! ```
//!
//! Known limitations (intentional trade-offs for a fast line-based highlighter):
//!
//! * HTML tags that span several lines are not carried in the state, so
//!   attributes on continuation lines of a tag are rendered as plain text.
//! * JS/TS regex literals are not recognised; `/` is always an operator.
//! * Shell variables inside double-quoted strings are part of the `String`
//!   token instead of being highlighted separately.
//! * TOML bare keys that consist only of digits (`1234 = "x"`) are rendered as
//!   numbers, and quoted dotted keys (`"a".b = 1`) only highlight the `b`
//!   segment as a property.
//! * YAML block-scalar bodies (`|` / `>`) are tokenized as ordinary YAML lines
//!   rather than being forced to plain text.

pub mod symbols;

mod highlight;
mod keywords;
mod language;
mod lexer;
mod token;

#[cfg(test)]
mod test_support;

pub use highlight::{Highlighter, LineState};
pub use language::Language;
pub use token::{TokenKind, TokenSpan};
