//! Per-line state carried between highlighter calls.
//!
//! Only a handful of constructs can span lines, so the state is a small `Copy`
//! value. Its fields are `pub(super)` for the lexers and tests in `highlight`;
//! callers outside `highlight` treat [`LineState`] as opaque and simply pass
//! the value returned for one line into the next.

/// Which multi-line string construct (if any) is currently open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MlStr {
    #[default]
    None,
    /// JavaScript/TypeScript template literal opened with a backtick.
    JsTemplate,
    /// Python `''' ... '''`.
    PyTripleSingle,
    /// Python `""" ... """`.
    PyTripleDouble,
    /// TOML `""" ... """`.
    TomlBasic,
    /// TOML `''' ... '''`.
    TomlLiteral,
    /// Rust raw string `r#" ... "#` (number of `#` in [`LineState::raw_hashes`]).
    RustRaw,
}

/// Opaque per-line lexer state. `Default` is the state at the start of a file.
///
/// One state is cached per line by the UI and passed into
/// [`Highlighter::highlight_line`](crate::syntax::Highlighter::highlight_line).
/// Fields belonging to a different language are ignored and cleared by each
/// lexer, so a stale state after switching languages cannot corrupt the
/// output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineState {
    /// Nesting depth of an open `/* ... */` block comment (Rust nests).
    pub(super) block_comment: u8,
    /// The open multi-line string construct, if any.
    pub(super) ml: MlStr,
    /// Number of `#` characters in an open Rust raw string delimiter.
    pub(super) raw_hashes: u8,
    /// Inside an HTML/XML `<!-- ... -->` comment.
    pub(super) html_comment: bool,
    /// Inside raw text of an HTML element: 1 = `<script>`, 2 = `<style>`.
    pub(super) html_raw: u8,
    /// Inside a Markdown fenced code block.
    pub(super) fence: bool,
    /// Whether the CSS lexer is inside a `{ ... }` declaration block.
    pub(super) css_in_block: bool,
}
