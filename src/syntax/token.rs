//! Token kinds and spans produced by the syntax highlighter.
//!
//! [`TokenSpan`] is the unit the UI turns into a layout section: a byte range
//! into one line together with a visual [`TokenKind`]. The span contract is
//! documented on [`TokenSpan`].

/// The kind of a highlighted token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// Ordinary identifiers, whitespace and unknown symbols.
    Plain,
    /// Language keywords and control flow.
    Keyword,
    /// Type names, primitives and constructors.
    Type,
    /// Function definitions and calls.
    Function,
    /// String and character literals.
    String,
    /// Numeric literals.
    Number,
    /// Line and block comments (and Markdown block quotes).
    Comment,
    /// Operators such as `+`, `=>` or `!=`.
    Operator,
    /// Structural punctuation such as brackets, commas and semicolons.
    Punctuation,
    /// Fields after `.`, JSON/YAML/TOML keys and CSS properties.
    Property,
    /// HTML/XML tag names.
    Tag,
    /// HTML attribute names, Rust attributes and Python decorators.
    Attribute,
    /// Boolean/null literals and ALL_CAPS constant names.
    Constant,
    /// Markdown headings (the entire heading line).
    Heading,
    /// Markdown links (the whole `[text](url)`, image or autolink).
    Link,
    /// Rust macro invocations, C-like preprocessor directives, CSS at-rules,
    /// Markdown fence lines.
    Macro,
}

/// A highlighted slice of a line, in byte offsets.
///
/// `start` is inclusive and `end` exclusive. Spans returned by
/// [`Highlighter::highlight_line`](crate::syntax::Highlighter::highlight_line)
/// cover the whole line contiguously, are sorted, non-empty and always fall on
/// UTF-8 character boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenSpan {
    /// Byte offset into the line, inclusive.
    pub start: usize,
    /// Byte offset into the line, exclusive.
    pub end: usize,
    /// Visual kind of the token.
    pub kind: TokenKind,
}
