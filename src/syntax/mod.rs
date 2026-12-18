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
//! * [`Language`] performs extension / well-known-file-name detection and
//!   exposes display labels.
//! * Shared byte scanners (`scan_ident`, `scan_quoted`, `number_end`,
//!   `scan_block_comment`, ...) implement the lexical primitives.
//! * `Ctx` collects spans, merging adjacent equal kinds and guaranteeing the
//!   span contract.
//! * `lex_code` is the shared lexer for the C-like family (Rust, JavaScript,
//!   TypeScript, Python and the generic C/C++/C#/Java/Go/Kotlin/Swift/Zig
//!   mode); the other languages have small dedicated lexers that reuse the same
//!   scanners.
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

use std::path::Path;

// ---------------------------------------------------------------------------
// Public API: languages
// ---------------------------------------------------------------------------

/// A programming/markup language understood by the highlighter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Json,
    Python,
    Html,
    Css,
    Markdown,
    Toml,
    Yaml,
    CLike,
    Shell,
    PlainText,
}

/// Every supported language in display order (used by docs/settings).
const ALL_LANGUAGES: &[Language] = &[
    Language::Rust,
    Language::JavaScript,
    Language::TypeScript,
    Language::Json,
    Language::Python,
    Language::Html,
    Language::Css,
    Language::Markdown,
    Language::Toml,
    Language::Yaml,
    Language::CLike,
    Language::Shell,
    Language::PlainText,
];

impl Language {
    /// Detect a language from the path's file name (well-known names such as
    /// `Makefile` or `Dockerfile`) and extension (case-insensitive).
    ///
    /// Unknown files fall back to [`Language::PlainText`].
    pub fn from_path(path: &Path) -> Self {
        // Well-known complete file names take precedence over the extension so
        // that e.g. `CMakeLists.txt` or `Dockerfile.dev` are still detected.
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_ascii_lowercase();
            if let Some(language) = language_from_file_name(&lower) {
                return language;
            }
        }
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let lower = ext.to_ascii_lowercase();
            if let Some(language) = language_from_extension(&lower) {
                return language;
            }
        }
        Language::PlainText
    }

    /// Human-readable label used in the UI.
    pub fn label(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Json => "JSON",
            Language::Python => "Python",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Markdown => "Markdown",
            Language::Toml => "TOML",
            Language::Yaml => "YAML",
            Language::CLike => "C / C++ / Java",
            Language::Shell => "Shell",
            Language::PlainText => "Plain Text",
        }
    }

    /// All languages in a sensible display order.
    pub fn all() -> &'static [Language] {
        ALL_LANGUAGES
    }

    /// The line-comment prefix used by "Toggle Line Comment", when the
    /// language has one. CSS/HTML/Markdown/JSON use block or markup comments
    /// and intentionally return `None` here.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Language::Rust | Language::JavaScript | Language::TypeScript | Language::CLike => {
                Some("//")
            }
            Language::Python | Language::Shell | Language::Toml | Language::Yaml => Some("#"),
            Language::Json
            | Language::Html
            | Language::Css
            | Language::Markdown
            | Language::PlainText => None,
        }
    }
}

fn language_from_file_name(lower: &str) -> Option<Language> {
    // Build files and shell dotfiles: `#` comments, quotes and `$VAR` syntax
    // make the Shell lexer a reasonable best-effort fit for Makefiles and
    // Dockerfiles.
    if lower.starts_with("dockerfile.")
        || matches!(
            lower,
            "makefile"
                | "gnumakefile"
                | "bsdmakefile"
                | "dockerfile"
                | "containerfile"
                | "cmakelists.txt"
                | ".bashrc"
                | ".bash_profile"
                | ".bash_aliases"
                | ".bash_logout"
                | ".zshrc"
                | ".zshenv"
                | ".zprofile"
                | ".profile"
                | ".env"
                | ".gitignore"
                | ".dockerignore"
        )
    {
        return Some(Language::Shell);
    }
    // INI-style configuration files share `[table]` and `key = value` syntax
    // with TOML.
    if matches!(
        lower,
        "cargo.lock" | ".gitconfig" | ".editorconfig" | ".npmrc"
    ) {
        return Some(Language::Toml);
    }
    // Extension-less READMEs are conventionally Markdown.
    if lower == "readme" {
        return Some(Language::Markdown);
    }
    None
}

fn language_from_extension(ext: &str) -> Option<Language> {
    Some(match ext {
        "rs" => Language::Rust,
        "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
        "ts" | "mts" | "cts" | "tsx" => Language::TypeScript,
        "json" | "jsonc" | "json5" | "geojson" | "webmanifest" => Language::Json,
        "py" | "pyi" | "pyw" => Language::Python,
        "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" => Language::Html,
        "css" | "scss" | "sass" | "less" => Language::Css,
        "md" | "markdown" | "mdx" | "mkd" => Language::Markdown,
        "toml" => Language::Toml,
        "yaml" | "yml" => Language::Yaml,
        "c" | "h" | "cc" | "cpp" | "cxx" | "c++" | "hh" | "hpp" | "hxx" | "h++" | "inl" | "cs"
        | "java" | "go" | "kt" | "kts" | "swift" | "zig" | "m" | "mm" => Language::CLike,
        "sh" | "bash" | "zsh" | "fish" | "ksh" | "dash" | "ash" => Language::Shell,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Public API: tokens
// ---------------------------------------------------------------------------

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
/// [`Highlighter::highlight_line`] cover the whole line contiguously, are
/// sorted, non-empty and always fall on UTF-8 character boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenSpan {
    /// Byte offset into the line, inclusive.
    pub start: usize,
    /// Byte offset into the line, exclusive.
    pub end: usize,
    /// Visual kind of the token.
    pub kind: TokenKind,
}

// ---------------------------------------------------------------------------
// Public API: per-line state
// ---------------------------------------------------------------------------

/// Which multi-line string construct (if any) is currently open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MlStr {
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
/// [`Highlighter::highlight_line`]. Fields belonging to a different language
/// are ignored and cleared by each lexer, so a stale state after switching
/// languages cannot corrupt the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineState {
    /// Nesting depth of an open `/* ... */` block comment (Rust nests).
    block_comment: u8,
    /// The open multi-line string construct, if any.
    ml: MlStr,
    /// Number of `#` characters in an open Rust raw string delimiter.
    raw_hashes: u8,
    /// Inside an HTML/XML `<!-- ... -->` comment.
    html_comment: bool,
    /// Inside raw text of an HTML element: 1 = `<script>`, 2 = `<style>`.
    html_raw: u8,
    /// Inside a Markdown fenced code block.
    fence: bool,
    /// Whether the CSS lexer is inside a `{ ... }` declaration block.
    css_in_block: bool,
}

// ---------------------------------------------------------------------------
// Character classes and small helpers
// ---------------------------------------------------------------------------

/// Width in bytes of the UTF-8 sequence starting with `b`.
#[inline]
const fn utf8_width(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b & 0xE0 == 0xC0 {
        2
    } else if b & 0xF0 == 0xE0 {
        3
    } else if b & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

/// Bytes that may start an identifier: ASCII letters, `_` and any non-ASCII
/// byte (so unicode identifiers are consumed as a whole by [`scan_ident`]).
#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// Bytes that may continue an identifier.
#[inline]
fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// `true` for ALL_CAPS constant-style names such as `MAX_LEN` or `HTTP2`.
///
/// Single capital letters (`T`) are treated as type names instead, and `_` /
/// `__` alone are not constants.
fn is_const_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let mut has_upper = false;
    for &c in bytes {
        if c == b'_' || c.is_ascii_digit() {
            continue;
        }
        if c.is_ascii_uppercase() {
            has_upper = true;
            continue;
        }
        return false;
    }
    has_upper
}

/// `true` for PascalCase type names (`String`, `Widget`, `T`).
fn is_type_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_uppercase() {
        return false;
    }
    // ALL_CAPS names (`MAX_LEN`) are constants rather than types; the caller
    // checks `is_const_name` first anyway, but keep the helpers consistent.
    !is_const_name(s)
}

/// Classify a single ASCII symbol byte into an operator or punctuation kind.
/// Runs of the same kind are merged by [`Ctx::push`], so `==` and `::` come out
/// as single spans.
fn classify_symbol(b: u8) -> TokenKind {
    match b {
        b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^'
        | b'~' | b'?' | b'@' | b'#' | b'$' => TokenKind::Operator,
        b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' | b'.' => {
            TokenKind::Punctuation
        }
        _ => TokenKind::Plain,
    }
}

/// Skip spaces, tabs and carriage returns starting at `i`.
#[inline]
fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    let n = bytes.len();
    while i < n && matches!(bytes[i], b' ' | b'\t' | b'\r') {
        i += 1;
    }
    i
}

/// Index of the first byte at or after `i` that is not horizontal whitespace.
#[inline]
fn next_non_ws(bytes: &[u8], i: usize) -> Option<usize> {
    let j = skip_ws(bytes, i);
    if j < bytes.len() { Some(j) } else { None }
}

/// Find the first occurrence of `needle` at or after `from`.
fn find_byte(bytes: &[u8], from: usize, needle: u8) -> Option<usize> {
    if from >= bytes.len() {
        return None;
    }
    bytes[from..]
        .iter()
        .position(|&b| b == needle)
        .map(|p| p + from)
}

/// Find the first occurrence of the byte string `needle` at or after `from`.
fn find_seq(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= bytes.len() {
        return None;
    }
    let hay = &bytes[from..];
    if hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

// ---------------------------------------------------------------------------
// Shared scanners
// ---------------------------------------------------------------------------

/// Scan an identifier starting at `start` (which must be a boundary and an
/// identifier start byte). Consumes whole UTF-8 characters, so the returned
/// index is always a character boundary.
fn scan_ident(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Like [`scan_ident`] but also allows `$` (JavaScript/TypeScript identifiers).
fn scan_ident_js(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Scan a numeric literal starting at `start` (which points at a digit).
///
/// Handles `0x`/`0b`/`0o` prefixes, decimal fractions (only when the `.` is
/// followed by a digit, so `0..10` is not swallowed), exponents, `_` separators
/// and type/unit suffixes (`u32`, `f64`, `px`, ...).
fn number_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    if start >= n {
        return start;
    }
    let mut i = start;
    let first = bytes[i];
    if first == b'0'
        && matches!(
            bytes.get(i + 1).copied(),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        i += 2;
        while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if i < n
        && bytes[i] == b'.'
        && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit())
    {
        i += 1;
        while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if i < n && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < n && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        if j < n && bytes[j].is_ascii_digit() {
            i = j;
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
    }
    // Suffixes such as `u32`, `f64`, `ULL`, `px` or Python's `j`.
    while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

/// Scan a quoted literal starting at `start` (the opening quote). Backslash
/// escapes are honoured. Returns the index just past the closing quote, or the
/// end of the line if the literal is unterminated.
fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == quote {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Like [`scan_quoted`] but with no escape processing (shell single quotes,
/// TOML literal strings, Go raw strings).
fn scan_quoted_plain(bytes: &[u8], start: usize, quote: u8) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan for the closing delimiter of a triple-quoted block whose content starts
/// at `from`. Returns `(end, closed)` where `end` is just past the closing
/// delimiter, or the end of the line when unclosed.
///
/// When `allow_escape` is set, a backslash escapes the following byte so
/// `\"""` does not close a Python docstring while `\\` still allows the
/// following `"""` to close it.
fn scan_triple_body(bytes: &[u8], from: usize, quote: u8, allow_escape: bool) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    let mut run = 0u8;
    while i < n {
        let b = bytes[i];
        if allow_escape && b == b'\\' {
            i += 2;
            run = 0;
            continue;
        }
        if b == quote {
            run += 1;
            if run == 3 {
                return (i + 1, true);
            }
            i += 1;
            continue;
        }
        run = 0;
        i += 1;
    }
    (n, false)
}

/// Scan a JavaScript/TypeScript template literal body starting at `from` (just
/// after the opening backtick). Escaped backticks do not close the literal;
/// `${ ... }` interpolations are treated as part of the string.
fn scan_js_template(bytes: &[u8], from: usize) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'`' {
            return (i + 1, true);
        }
        i += 1;
    }
    (n, false)
}

/// Scan a shell backtick command substitution starting at the opening backtick.
fn scan_backtick(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'`' {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan the body of a Rust raw string starting just after the opening quote.
/// A raw string is closed by `"` followed by exactly `hashes` `#` characters.
fn scan_raw_body(bytes: &[u8], from: usize, hashes: usize) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        if bytes[i] == b'"' {
            let mut j = i + 1;
            let mut k = 0;
            while k < hashes && j < n && bytes[j] == b'#' {
                j += 1;
                k += 1;
            }
            if k == hashes {
                return (j, true);
            }
        }
        i += 1;
    }
    (n, false)
}

/// Continue scanning a block comment from `from` (just after an opening `/*` or
/// the start of a continuation line).
///
/// `depth` starts at the current nesting depth (1 for a fresh comment). Nested
/// `/*` only increases the depth when `nested` is true (Rust). Returns
/// `(end, closed)`; when unclosed, `depth` holds the remaining nesting depth.
fn scan_block_comment(bytes: &[u8], from: usize, nested: bool, depth: &mut u8) -> (usize, bool) {
    let n = bytes.len();
    let mut i = from.min(n);
    while i < n {
        let b = bytes[i];
        if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            *depth = depth.saturating_sub(1);
            if *depth == 0 {
                return (i, true);
            }
            continue;
        }
        if nested && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            *depth = depth.saturating_add(1);
            i += 2;
            continue;
        }
        i += 1;
    }
    (n, false)
}

// ---------------------------------------------------------------------------
// Span collector
// ---------------------------------------------------------------------------

/// Accumulates spans for one line, merging adjacent spans of the same kind so
/// the result is contiguous and gap-free.
struct Ctx<'a> {
    line: &'a str,
    bytes: &'a [u8],
    out: Vec<TokenSpan>,
}

impl<'a> Ctx<'a> {
    fn new(line: &'a str) -> Self {
        // A rough token-per-three-bytes heuristic avoids most reallocations
        // while staying tame for very long lines.
        let capacity = (line.len() / 3 + 8).min(4096);
        Self {
            line,
            bytes: line.as_bytes(),
            out: Vec::with_capacity(capacity),
        }
    }

    #[inline]
    fn push(&mut self, start: usize, end: usize, kind: TokenKind) {
        if start >= end {
            return;
        }
        if let Some(last) = self.out.last_mut()
            && last.end == start
            && last.kind == kind
        {
            last.end = end;
            return;
        }
        self.out.push(TokenSpan { start, end, kind });
    }

    #[inline]
    fn starts_with(&self, at: usize, pat: &[u8]) -> bool {
        self.bytes.get(at..).is_some_and(|s| s.starts_with(pat))
    }
}

/// Debug-only verification of the span contract. Compiled out in release.
#[cfg(debug_assertions)]
fn debug_check_spans(line: &str, spans: &[TokenSpan]) {
    if line.is_empty() {
        debug_assert!(spans.is_empty(), "empty line produced spans: {spans:?}");
        return;
    }
    debug_assert!(!spans.is_empty(), "non-empty line produced no spans");
    let mut cursor = 0usize;
    for span in spans {
        debug_assert_eq!(span.start, cursor, "span gap/overlap in {spans:?}");
        debug_assert!(span.start < span.end, "zero-length span {span:?}");
        debug_assert!(
            line.is_char_boundary(span.start) && line.is_char_boundary(span.end),
            "span {span:?} splits a UTF-8 character of {line:?}"
        );
        cursor = span.end;
    }
    debug_assert_eq!(cursor, line.len(), "spans do not cover the whole line");
}

// ---------------------------------------------------------------------------
// Public API: highlighter
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Keyword tables (single `match` per language: no allocation, no sorting)
// ---------------------------------------------------------------------------

fn is_rust_keyword(w: &str) -> bool {
    matches!(
        w,
        "abstract"
            | "as"
            | "async"
            | "await"
            | "become"
            | "box"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "do"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "final"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "macro"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "override"
            | "priv"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "try"
            | "type"
            | "typeof"
            | "union"
            | "unsafe"
            | "unsized"
            | "use"
            | "virtual"
            | "where"
            | "while"
            | "yield"
    )
}

fn is_rust_type(w: &str) -> bool {
    matches!(
        w,
        "Self"
            | "bool"
            | "char"
            | "f32"
            | "f64"
            | "i128"
            | "i16"
            | "i32"
            | "i64"
            | "i8"
            | "isize"
            | "str"
            | "u128"
            | "u16"
            | "u32"
            | "u64"
            | "u8"
            | "usize"
    )
}

fn is_rust_literal(w: &str) -> bool {
    matches!(w, "true" | "false" | "None")
}

fn is_js_literal(w: &str) -> bool {
    matches!(
        w,
        "true" | "false" | "null" | "undefined" | "NaN" | "Infinity"
    )
}

fn is_js_keyword(w: &str) -> bool {
    matches!(
        w,
        "async"
            | "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "export"
            | "extends"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "let"
            | "new"
            | "of"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_ts_keyword(w: &str) -> bool {
    matches!(
        w,
        "abstract"
            | "accessor"
            | "as"
            | "asserts"
            | "constructor"
            | "declare"
            | "enum"
            | "implements"
            | "infer"
            | "interface"
            | "is"
            | "keyof"
            | "module"
            | "namespace"
            | "override"
            | "private"
            | "protected"
            | "public"
            | "readonly"
            | "satisfies"
            | "type"
            | "unique"
            | "using"
    )
}

fn is_ts_type(w: &str) -> bool {
    matches!(
        w,
        "any"
            | "bigint"
            | "boolean"
            | "never"
            | "number"
            | "object"
            | "string"
            | "symbol"
            | "unknown"
            | "void"
    )
}

fn is_py_literal(w: &str) -> bool {
    matches!(w, "True" | "False" | "None")
}

fn is_py_keyword(w: &str) -> bool {
    matches!(
        w,
        "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "case"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "match"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "self"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_py_type(w: &str) -> bool {
    matches!(
        w,
        "bool"
            | "bytearray"
            | "bytes"
            | "complex"
            | "dict"
            | "float"
            | "frozenset"
            | "int"
            | "list"
            | "memoryview"
            | "object"
            | "range"
            | "set"
            | "slice"
            | "str"
            | "tuple"
            | "type"
    )
}

fn is_c_like_literal(w: &str) -> bool {
    matches!(
        w,
        "true" | "false" | "null" | "nullptr" | "NULL" | "nil" | "undefined"
    )
}

fn is_c_like_type(w: &str) -> bool {
    matches!(
        w,
        "any"
            | "boolean"
            | "bool"
            | "byte"
            | "char"
            | "char16_t"
            | "char32_t"
            | "char8_t"
            | "decimal"
            | "double"
            | "dynamic"
            | "float"
            | "int"
            | "int16_t"
            | "int32_t"
            | "int64_t"
            | "int8_t"
            | "intptr_t"
            | "isize"
            | "long"
            | "object"
            | "ptrdiff_t"
            | "rune"
            | "sbyte"
            | "short"
            | "signed"
            | "size_t"
            | "ssize_t"
            | "string"
            | "uint"
            | "uint16_t"
            | "uint32_t"
            | "uint64_t"
            | "uint8_t"
            | "uintptr_t"
            | "ulong"
            | "unsigned"
            | "usize"
            | "void"
            | "wchar_t"
    )
}

fn is_c_like_keyword(w: &str) -> bool {
    matches!(
        w,
        "abstract"
            | "actor"
            | "alignas"
            | "alignof"
            | "and"
            | "as"
            | "asm"
            | "assert"
            | "async"
            | "auto"
            | "await"
            | "base"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "companion"
            | "comptime"
            | "const"
            | "constexpr"
            | "consteval"
            | "constinit"
            | "constructor"
            | "continue"
            | "data"
            | "decltype"
            | "defer"
            | "deinit"
            | "delegate"
            | "delete"
            | "do"
            | "dyn"
            | "else"
            | "enum"
            | "errdefer"
            | "event"
            | "explicit"
            | "export"
            | "extends"
            | "extern"
            | "fallthrough"
            | "final"
            | "finally"
            | "fixed"
            | "fn"
            | "for"
            | "foreach"
            | "friend"
            | "fun"
            | "func"
            | "function"
            | "goto"
            | "guard"
            | "if"
            | "impl"
            | "implements"
            | "import"
            | "in"
            | "inline"
            | "instanceof"
            | "interface"
            | "internal"
            | "is"
            | "lateinit"
            | "lazy"
            | "let"
            | "lock"
            | "loop"
            | "mod"
            | "module"
            | "move"
            | "mut"
            | "mutable"
            | "namespace"
            | "native"
            | "new"
            | "noexcept"
            | "nonmutating"
            | "not"
            | "open"
            | "operator"
            | "or"
            | "orelse"
            | "out"
            | "override"
            | "package"
            | "params"
            | "partial"
            | "private"
            | "protected"
            | "protocol"
            | "pub"
            | "public"
            | "readonly"
            | "record"
            | "ref"
            | "register"
            | "repeat"
            | "requires"
            | "restrict"
            | "resume"
            | "return"
            | "sealed"
            | "select"
            | "self"
            | "sizeof"
            | "static"
            | "struct"
            | "super"
            | "suspend"
            | "switch"
            | "synchronized"
            | "template"
            | "test"
            | "this"
            | "thread_local"
            | "throw"
            | "throws"
            | "trait"
            | "transient"
            | "try"
            | "type"
            | "typealias"
            | "typedef"
            | "typename"
            | "typeof"
            | "unchecked"
            | "union"
            | "unsafe"
            | "unowned"
            | "use"
            | "using"
            | "usingnamespace"
            | "val"
            | "var"
            | "virtual"
            | "volatile"
            | "weak"
            | "when"
            | "where"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_shell_keyword(w: &str) -> bool {
    matches!(
        w,
        "break"
            | "case"
            | "continue"
            | "coproc"
            | "declare"
            | "do"
            | "done"
            | "elif"
            | "else"
            | "esac"
            | "exit"
            | "export"
            | "fi"
            | "for"
            | "function"
            | "if"
            | "in"
            | "local"
            | "readonly"
            | "return"
            | "select"
            | "shift"
            | "then"
            | "time"
            | "typeset"
            | "unset"
            | "until"
            | "while"
    )
}

fn is_shell_builtin(w: &str) -> bool {
    matches!(
        w,
        "alias"
            | "bg"
            | "builtin"
            | "caller"
            | "cd"
            | "command"
            | "compgen"
            | "complete"
            | "compopt"
            | "dirs"
            | "disown"
            | "echo"
            | "enable"
            | "eval"
            | "exec"
            | "fc"
            | "fg"
            | "getopts"
            | "hash"
            | "help"
            | "history"
            | "jobs"
            | "kill"
            | "let"
            | "logout"
            | "popd"
            | "printf"
            | "pushd"
            | "pwd"
            | "read"
            | "set"
            | "shopt"
            | "source"
            | "suspend"
            | "test"
            | "times"
            | "trap"
            | "type"
            | "ulimit"
            | "umask"
            | "unalias"
            | "wait"
    )
}

fn is_yaml_literal(w: &str) -> bool {
    matches!(
        w,
        "true"
            | "false"
            | "null"
            | "True"
            | "False"
            | "Null"
            | "TRUE"
            | "FALSE"
            | "NULL"
            | "yes"
            | "no"
            | "Yes"
            | "No"
            | "YES"
            | "NO"
            | "on"
            | "off"
            | "On"
            | "Off"
            | "ON"
            | "OFF"
    )
}

fn is_toml_literal(w: &str) -> bool {
    matches!(w, "true" | "false" | "inf" | "nan")
}

// ---------------------------------------------------------------------------
// Shared lexer for the C-like family
// ---------------------------------------------------------------------------

/// Which flavour of the shared identifier/keyword lexer is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodeLang {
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
fn lex_code(ctx: &mut Ctx<'_>, state: LineState, lang: CodeLang) -> LineState {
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

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn lex_json(ctx: &mut Ctx<'_>) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let start = i;
            i = skip_ws(bytes, i);
            ctx.push(start, i, TokenKind::Plain);
            continue;
        }
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"');
            // A string followed by `:` is an object key.
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'-' || b.is_ascii_digit() {
            let negative = b == b'-';
            if negative && !matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()) {
                ctx.push(i, i + 1, TokenKind::Operator);
                i += 1;
                continue;
            }
            let start = if negative { i + 1 } else { i };
            let end = number_end(bytes, start).max(start + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let end = scan_ident(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = match word {
                "true" | "false" | "null" => TokenKind::Constant,
                _ => TokenKind::Plain,
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        i += 1;
    }
    LineState::default()
}

// ---------------------------------------------------------------------------
// HTML
// ---------------------------------------------------------------------------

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

fn lex_html(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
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

// ---------------------------------------------------------------------------
// CSS
// ---------------------------------------------------------------------------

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

fn lex_css(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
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

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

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

fn lex_markdown(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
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

// ---------------------------------------------------------------------------
// TOML
// ---------------------------------------------------------------------------

fn is_toml_bare_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b >= 0x80
}

/// Scan a TOML bare-key segment (letters, digits, `_`, `-`).
fn scan_toml_word(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n && is_toml_bare_key_char(bytes[i]) {
        i += 1;
    }
    i
}

/// If the identifier chain starting at `start` (`a`, `a.b`, `a . b.c`) is
/// followed by `=`, return the end of the last identifier; otherwise `None`.
fn toml_key_chain_end(bytes: &[u8], start: usize) -> Option<usize> {
    let n = bytes.len();
    let mut end = scan_toml_word(bytes, start);
    loop {
        let mut k = skip_ws(bytes, end);
        if bytes.get(k) == Some(&b'.') {
            k = skip_ws(bytes, k + 1);
            if k < n && is_toml_bare_key_char(bytes[k]) {
                end = scan_toml_word(bytes, k);
                continue;
            }
            return None;
        }
        if bytes.get(k) == Some(&b'=') {
            return Some(end);
        }
        return None;
    }
}

/// Scan a TOML number or date/time literal starting at `start`. Dates
/// (`1979-05-27T07:32:00Z`) and local times (`07:32:00`) are emitted as
/// [`TokenKind::Number`] as well.
fn toml_number_or_date_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let signed_start = matches!(bytes.get(start).copied(), Some(b'+' | b'-'));
    let d0 = if signed_start { start + 1 } else { start };
    if d0 >= n || !bytes[d0].is_ascii_digit() {
        return start + 1;
    }
    let mut d = d0;
    while d < n && bytes[d].is_ascii_digit() {
        d += 1;
    }
    let count = d - d0;
    if !signed_start && count == 4 && bytes.get(d) == Some(&b'-') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    if count == 2 && bytes.get(d) == Some(&b':') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    let end = number_end(bytes, d0);
    end.max(start + 1)
}

fn lex_toml(ctx: &mut Ctx<'_>, state: LineState) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;

    // Continue a multi-line string from the previous line.
    match state.ml {
        MlStr::TomlBasic => {
            let (end, closed) = scan_triple_body(bytes, 0, b'"', true);
            ctx.push(0, end, TokenKind::String);
            if !closed {
                return LineState {
                    ml: MlStr::TomlBasic,
                    ..Default::default()
                };
            }
            i = end;
        }
        MlStr::TomlLiteral => {
            let (end, closed) = scan_triple_body(bytes, 0, b'\'', false);
            ctx.push(0, end, TokenKind::String);
            if !closed {
                return LineState {
                    ml: MlStr::TomlLiteral,
                    ..Default::default()
                };
            }
            i = end;
        }
        _ => {}
    }

    let mut st = LineState::default();
    let mut line_start = i == 0;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        let was_line_start = std::mem::take(&mut line_start);

        if b == b'#' {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }

        // `[table]` / `[[array]]` header at the start of the line.
        if was_line_start && b == b'[' {
            let double = bytes.get(i + 1) == Some(&b'[');
            let (search_from, close): (usize, &[u8]) = if double {
                (i + 2, b"]]")
            } else {
                (i + 1, b"]")
            };
            if let Some(pos) = find_seq(bytes, search_from, close) {
                let end = pos + close.len();
                ctx.push(i, end, TokenKind::Type);
                i = end;
                continue;
            }
            ctx.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
            continue;
        }

        if b == b'"' {
            if ctx.starts_with(i, b"\"\"\"") {
                let (end, closed) = scan_triple_body(bytes, i + 3, b'"', true);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = MlStr::TomlBasic;
                    break;
                }
                continue;
            }
            let end = scan_quoted(bytes, i, b'"');
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b'=') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'\'' {
            if ctx.starts_with(i, b"'''") {
                let (end, closed) = scan_triple_body(bytes, i + 3, b'\'', false);
                ctx.push(i, end, TokenKind::String);
                i = end;
                if !closed {
                    st.ml = MlStr::TomlLiteral;
                    break;
                }
                continue;
            }
            let end = scan_quoted_plain(bytes, i, b'\'');
            let kind = if next_non_ws(bytes, end).is_some_and(|j| bytes[j] == b'=') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }

        // Bare key (single or dotted), otherwise a bare value word.
        if is_ident_start(b) {
            if let Some(key_end) = toml_key_chain_end(bytes, i) {
                ctx.push(i, key_end, TokenKind::Property);
                i = key_end;
                continue;
            }
            let end = scan_toml_word(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = if is_toml_literal(word) {
                TokenKind::Constant
            } else {
                TokenKind::Plain
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }

        if b.is_ascii_digit()
            || (matches!(b, b'+' | b'-')
                && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
        {
            let end = toml_number_or_date_end(bytes, i).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }

        if b >= 0x80 {
            let width = utf8_width(b).min(n - i).max(1);
            ctx.push(i, i + width, TokenKind::Plain);
            i += width;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        i += 1;
    }
    st
}

// ---------------------------------------------------------------------------
// YAML
// ---------------------------------------------------------------------------

/// Scan a YAML plain word (bare key or scalar). Stops at whitespace and at the
/// ASCII characters that start YAML indicators or flow collections; `-` and `.`
/// and `/` are allowed inside so keys like `my-key` stay one token.
fn scan_yaml_word(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        let b = bytes[i];
        if b == b' '
            || b == b'\t'
            || b == b'\r'
            || matches!(
                b,
                b':' | b','
                    | b'['
                    | b']'
                    | b'{'
                    | b'}'
                    | b'#'
                    | b'&'
                    | b'*'
                    | b'!'
                    | b'|'
                    | b'>'
                    | b'"'
                    | b'\''
                    | b'%'
                    | b'@'
                    | b'`'
                    | b'?'
            )
        {
            break;
        }
        i += 1;
    }
    i
}

/// `true` when the token ending at `end` is followed by `:` and something that
/// makes it a mapping key (`key:`, `key: value`, `{key: value}`).
fn yaml_is_key_end(bytes: &[u8], end: usize) -> bool {
    let j = skip_ws(bytes, end);
    if bytes.get(j) != Some(&b':') {
        return false;
    }
    matches!(
        bytes.get(j + 1).copied(),
        None | Some(b' ' | b'\t' | b'\r' | b',' | b']' | b'}' | b'#')
    )
}

/// YAML single-quoted scalar (`''` escapes a quote).
fn scan_yaml_single(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    n
}

/// Scan a YAML number, date or time literal.
fn yaml_number_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let signed = matches!(bytes.get(start).copied(), Some(b'+' | b'-'));
    let d0 = if signed { start + 1 } else { start };
    if d0 >= n || !bytes[d0].is_ascii_digit() {
        return start + 1;
    }
    let mut d = d0;
    while d < n && bytes[d].is_ascii_digit() {
        d += 1;
    }
    let count = d - d0;
    if !signed && count == 4 && bytes.get(d) == Some(&b'-') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    if count == 2 && bytes.get(d) == Some(&b':') {
        let mut k = d;
        while k < n {
            let c = bytes[k];
            if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b':' | b'.') {
                k += 1;
            } else {
                break;
            }
        }
        return k;
    }
    let end = number_end(bytes, d0);
    end.max(start + 1)
}

fn lex_yaml(ctx: &mut Ctx<'_>) -> LineState {
    let bytes = ctx.bytes;
    let line = ctx.line;
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') {
            let s = i;
            i = skip_ws(bytes, i);
            ctx.push(s, i, TokenKind::Plain);
            continue;
        }
        // `#` starts a comment only at the start of a line or after whitespace.
        if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t')) {
            ctx.push(i, n, TokenKind::Comment);
            break;
        }
        if b == b'"' {
            let end = scan_quoted(bytes, i, b'"');
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b == b'\'' {
            let end = scan_yaml_single(bytes, i);
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        // Document markers `---` / `...`.
        if b == b'-' || b == b'.' {
            let prefix_ws = bytes[..i].iter().all(|&c| c == b' ' || c == b'\t');
            if prefix_ws && (ctx.starts_with(i, b"---") || ctx.starts_with(i, b"...")) {
                ctx.push(i, i + 3, TokenKind::Keyword);
                i += 3;
                continue;
            }
        }
        // Anchors, aliases and tags: `&name`, `*name`, `!tag`, `!!str`.
        if matches!(b, b'&' | b'*' | b'!') {
            let mut j = i + 1;
            while j < n {
                let c = bytes[j];
                if c.is_ascii_alphanumeric()
                    || matches!(c, b'_' | b'-' | b'.' | b':' | b'/' | b'!' | b'<' | b'>')
                    || c >= 0x80
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if j > i + 1 {
                ctx.push(i, j, TokenKind::Keyword);
                i = j;
                continue;
            }
        }
        // `~` is YAML's null literal when it stands alone.
        if b == b'~' {
            let after = bytes.get(i + 1).copied();
            if after.is_none() || matches!(after, Some(b' ' | b'\t' | b'\r' | b',' | b']' | b'}')) {
                ctx.push(i, i + 1, TokenKind::Constant);
                i += 1;
                continue;
            }
        }
        if b.is_ascii_digit()
            || (matches!(b, b'+' | b'-')
                && matches!(bytes.get(i + 1).copied(), Some(c) if c.is_ascii_digit()))
        {
            let end = yaml_number_end(bytes, i).max(i + 1);
            ctx.push(i, end, TokenKind::Number);
            i = end;
            continue;
        }
        // Plain scalar or bare mapping key.
        if is_ident_start(b) {
            let end = scan_yaml_word(bytes, i).max(i + 1);
            let word = &line[i..end];
            let kind = if yaml_is_key_end(bytes, end) {
                TokenKind::Property
            } else if is_yaml_literal(word) || is_const_name(word) {
                TokenKind::Constant
            } else {
                TokenKind::Plain
            };
            ctx.push(i, end, kind);
            i = end;
            continue;
        }
        if b >= 0x80 {
            let width = utf8_width(b).min(n - i).max(1);
            ctx.push(i, i + width, TokenKind::Plain);
            i += width;
            continue;
        }
        ctx.push(i, i + 1, classify_symbol(b));
        i += 1;
    }
    LineState::default()
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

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

fn lex_shell(ctx: &mut Ctx<'_>) -> LineState {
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Verify the span contract: sorted, contiguous, non-overlapping, no empty
    /// spans, everything on UTF-8 char boundaries, covering the whole line,
    /// adjacent kinds merged, and an empty line producing no spans.
    fn assert_spans(line: &str, spans: &[TokenSpan]) {
        if line.is_empty() {
            assert!(
                spans.is_empty(),
                "empty line must produce no spans, got {spans:?}"
            );
            return;
        }
        assert!(
            !spans.is_empty(),
            "non-empty line {line:?} produced no spans"
        );
        let mut cursor = 0usize;
        for (idx, span) in spans.iter().enumerate() {
            assert!(span.start < span.end, "zero-length span at {idx}: {span:?}");
            assert_eq!(
                span.start, cursor,
                "span {idx} is not contiguous: {spans:?} for {line:?}"
            );
            assert!(
                span.end <= line.len(),
                "span past end of line: {span:?} in {line:?}"
            );
            assert!(
                line.is_char_boundary(span.start),
                "span start is not a char boundary: {span:?} in {line:?}"
            );
            assert!(
                line.is_char_boundary(span.end),
                "span end is not a char boundary: {span:?} in {line:?}"
            );
            cursor = span.end;
        }
        assert_eq!(
            cursor,
            line.len(),
            "spans do not cover the whole line: {spans:?} for {line:?}"
        );
        for pair in spans.windows(2) {
            assert_ne!(
                pair[0].kind, pair[1].kind,
                "adjacent spans of the same kind were not merged: {spans:?}"
            );
        }
    }

    /// Kind of the span whose text equals `text` exactly (all occurrences must
    /// share the same kind).
    fn exact(line: &str, spans: &[TokenSpan], text: &str) -> TokenKind {
        let mut found: Option<TokenKind> = None;
        for span in spans {
            if &line[span.start..span.end] == text {
                if let Some(previous) = found {
                    assert_eq!(
                        previous, span.kind,
                        "same text {text:?} has different kinds in {line:?}: {spans:?}"
                    );
                }
                found = Some(span.kind);
            }
        }
        match found {
            Some(kind) => kind,
            None => panic!("no span equal to {text:?} in line {line:?}; spans: {spans:?}"),
        }
    }

    fn assert_exact(line: &str, spans: &[TokenSpan], text: &str, kind: TokenKind) {
        assert_eq!(
            exact(line, spans, text),
            kind,
            "unexpected kind for {text:?} in line {line:?}; spans: {spans:?}"
        );
    }

    /// Assert that `needle` occurs as plain text: some occurrence of `needle`
    /// (bounded by non-identifier characters when it starts/ends with one)
    /// lies inside a [`TokenKind::Plain`] span. Plain whitespace, identifiers
    /// and unknown symbols are merged into single spans, so exact span matching
    /// is not appropriate for them.
    fn assert_plain(line: &str, spans: &[TokenSpan], needle: &str) {
        let bytes = line.as_bytes();
        let first_word = needle.as_bytes().first().is_some_and(|&b| is_ident_cont(b));
        let last_word = needle.as_bytes().last().is_some_and(|&b| is_ident_cont(b));
        let mut search = 0usize;
        while search <= line.len() {
            let Some(rel) = line[search..].find(needle) else {
                break;
            };
            let start = search + rel;
            let end = start + needle.len();
            let before_ok = !first_word || start == 0 || !is_ident_cont(bytes[start - 1]);
            let after_ok = !last_word || end == line.len() || !is_ident_cont(bytes[end]);
            if before_ok && after_ok {
                for span in spans {
                    if span.start <= start && end <= span.end && span.kind == TokenKind::Plain {
                        return;
                    }
                }
            }
            let mut next = start + 1;
            while next < line.len() && !line.is_char_boundary(next) {
                next += 1;
            }
            if next <= search {
                next = search + 1;
            }
            search = next;
        }
        panic!("no Plain token {needle:?} in line {line:?}; spans: {spans:?}");
    }

    /// Run `lines` through the highlighter threading state, checking every
    /// line's span invariants.
    fn highlight_lines(hl: &Highlighter, lines: &[&str]) -> Vec<Vec<TokenSpan>> {
        let mut state = LineState::default();
        let mut out = Vec::with_capacity(lines.len());
        for &line in lines {
            let (spans, next) = hl.highlight_line(line, state);
            assert_spans(line, &spans);
            out.push(spans);
            state = next;
        }
        out
    }

    /// Highlight a single line from the default state.
    fn one(hl: &Highlighter, line: &str) -> Vec<TokenSpan> {
        let (spans, _) = hl.highlight_line(line, LineState::default());
        assert_spans(line, &spans);
        spans
    }

    // ----- API -----

    #[test]
    fn detects_language_from_extension_case_insensitively() {
        let cases: &[(&str, Language)] = &[
            ("main.rs", Language::Rust),
            ("SRC/MAIN.RS", Language::Rust),
            ("app.js", Language::JavaScript),
            ("mod.mjs", Language::JavaScript),
            ("x.jsx", Language::JavaScript),
            ("app.ts", Language::TypeScript),
            ("types.d.ts", Language::TypeScript),
            ("view.tsx", Language::TypeScript),
            ("data.json", Language::Json),
            ("script.py", Language::Python),
            ("index.html", Language::Html),
            ("page.HTM", Language::Html),
            ("icon.svg", Language::Html),
            ("style.css", Language::Css),
            ("theme.SCSS", Language::Css),
            ("README.md", Language::Markdown),
            ("doc.markdown", Language::Markdown),
            ("Cargo.toml", Language::Toml),
            ("config.yaml", Language::Yaml),
            ("ci.YML", Language::Yaml),
            ("main.c", Language::CLike),
            ("main.cpp", Language::CLike),
            ("main.CC", Language::CLike),
            ("lib.h", Language::CLike),
            ("lib.hpp", Language::CLike),
            ("App.java", Language::CLike),
            ("Program.cs", Language::CLike),
            ("main.go", Language::CLike),
            ("Main.kt", Language::CLike),
            ("App.swift", Language::CLike),
            ("main.zig", Language::CLike),
            ("run.sh", Language::Shell),
            ("deploy.BASH", Language::Shell),
            ("x.zsh", Language::Shell),
            ("notes.txt", Language::PlainText),
            ("noext", Language::PlainText),
            ("data.unknown", Language::PlainText),
            ("", Language::PlainText),
        ];
        for (path, expected) in cases {
            assert_eq!(
                Language::from_path(Path::new(path)),
                *expected,
                "path {path:?}"
            );
        }
    }

    #[test]
    fn detects_language_from_well_known_names() {
        let cases: &[(&str, Language)] = &[
            ("Makefile", Language::Shell),
            ("makefile", Language::Shell),
            ("Dockerfile", Language::Shell),
            ("dockerfile.dev", Language::Shell),
            ("Cargo.lock", Language::Toml),
            (".bashrc", Language::Shell),
            (".zshrc", Language::Shell),
            (".gitconfig", Language::Toml),
            ("README", Language::Markdown),
            ("CMakeLists.txt", Language::Shell),
            ("LICENSE", Language::PlainText),
        ];
        for (name, expected) in cases {
            assert_eq!(
                Language::from_path(Path::new(name)),
                *expected,
                "file name {name:?}"
            );
        }
    }

    #[test]
    fn labels_and_all_are_consistent() {
        let expected = [
            (Language::Rust, "Rust"),
            (Language::JavaScript, "JavaScript"),
            (Language::TypeScript, "TypeScript"),
            (Language::Json, "JSON"),
            (Language::Python, "Python"),
            (Language::Html, "HTML"),
            (Language::Css, "CSS"),
            (Language::Markdown, "Markdown"),
            (Language::Toml, "TOML"),
            (Language::Yaml, "YAML"),
            (Language::CLike, "C / C++ / Java"),
            (Language::Shell, "Shell"),
            (Language::PlainText, "Plain Text"),
        ];
        assert_eq!(Language::all().len(), expected.len());
        for (lang, label) in expected {
            assert_eq!(lang.label(), label);
            assert!(Language::all().contains(&lang), "all() is missing {lang:?}");
        }
        let mut seen = std::collections::HashSet::new();
        for lang in Language::all() {
            assert!(seen.insert(*lang), "all() contains {lang:?} twice");
        }
    }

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

    // ----- General contracts -----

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

    // ----- JSON -----

    #[test]
    fn json_keys_literals_and_numbers() {
        let hl = Highlighter::new(Language::Json);
        let line = r#"{"key": "value", "num": 12, "neg": -3.5, "exp": 1e10, "ok": true, "no": null, "arr": [1, 2]}"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""key""#, TokenKind::Property);
        assert_exact(line, &spans, r#""value""#, TokenKind::String);
        assert_exact(line, &spans, r#""num""#, TokenKind::Property);
        assert_exact(line, &spans, "12", TokenKind::Number);
        assert_exact(line, &spans, r#""neg""#, TokenKind::Property);
        assert_exact(line, &spans, "-3.5", TokenKind::Number);
        assert_exact(line, &spans, r#""exp""#, TokenKind::Property);
        assert_exact(line, &spans, "1e10", TokenKind::Number);
        assert_exact(line, &spans, r#""ok""#, TokenKind::Property);
        assert_exact(line, &spans, "true", TokenKind::Constant);
        assert_exact(line, &spans, r#""no""#, TokenKind::Property);
        assert_exact(line, &spans, "null", TokenKind::Constant);
        assert_exact(line, &spans, r#""arr""#, TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_exact(line, &spans, "2", TokenKind::Number);

        let line = r#"["a", "b"]"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""a""#, TokenKind::String);
        assert_exact(line, &spans, r#""b""#, TokenKind::String);

        let line = r#"{"nested": {"inner": [true, false, null]}}"#;
        let spans = one(&hl, line);
        assert_exact(line, &spans, r#""nested""#, TokenKind::Property);
        assert_exact(line, &spans, r#""inner""#, TokenKind::Property);
        assert_exact(line, &spans, "true", TokenKind::Constant);
        assert_exact(line, &spans, "false", TokenKind::Constant);
        assert_exact(line, &spans, "null", TokenKind::Constant);
    }

    // ----- TOML -----

    #[test]
    fn toml_tables_keys_strings_and_numbers() {
        let hl = Highlighter::new(Language::Toml);
        let lines = [
            "[package]",
            "name = \"snow\" # comment",
            "version = \"0.1.0\"",
            "enabled = true",
            "count = 42",
            "dotted.key = 1.5",
            "\"quoted key\" = 'literal \\n'",
            "when = 1979-05-27T07:32:00Z",
            "multi = \"\"\"line one",
            "still string\"\"\"",
            "[[bin]]",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_exact(lines[0], &spans[0], "[package]", TokenKind::Type);
        assert_exact(lines[1], &spans[1], "name", TokenKind::Property);
        assert_exact(lines[1], &spans[1], "=", TokenKind::Operator);
        assert_exact(lines[1], &spans[1], "\"snow\"", TokenKind::String);
        assert_exact(lines[1], &spans[1], "# comment", TokenKind::Comment);
        assert_exact(lines[2], &spans[2], "version", TokenKind::Property);
        assert_exact(lines[2], &spans[2], "\"0.1.0\"", TokenKind::String);
        assert_exact(lines[3], &spans[3], "enabled", TokenKind::Property);
        assert_exact(lines[3], &spans[3], "true", TokenKind::Constant);
        assert_exact(lines[4], &spans[4], "count", TokenKind::Property);
        assert_exact(lines[4], &spans[4], "42", TokenKind::Number);
        assert_exact(lines[5], &spans[5], "dotted.key", TokenKind::Property);
        assert_exact(lines[5], &spans[5], "=", TokenKind::Operator);
        assert_exact(lines[5], &spans[5], "1.5", TokenKind::Number);
        assert_exact(lines[6], &spans[6], "\"quoted key\"", TokenKind::Property);
        assert_exact(lines[6], &spans[6], "=", TokenKind::Operator);
        assert_exact(lines[6], &spans[6], "'literal \\n'", TokenKind::String);
        assert_exact(lines[7], &spans[7], "when", TokenKind::Property);
        assert_exact(
            lines[7],
            &spans[7],
            "1979-05-27T07:32:00Z",
            TokenKind::Number,
        );
        assert_exact(lines[8], &spans[8], "multi", TokenKind::Property);
        assert_exact(lines[8], &spans[8], "\"\"\"line one", TokenKind::String);
        assert_exact(lines[9], &spans[9], "still string\"\"\"", TokenKind::String);
        assert_exact(lines[10], &spans[10], "[[bin]]", TokenKind::Type);
    }

    #[test]
    fn toml_multiline_state_and_inline_tables() {
        let hl = Highlighter::new(Language::Toml);
        let (spans, state) = hl.highlight_line("a = \"\"\"open", LineState::default());
        assert_spans("a = \"\"\"open", &spans);
        assert_eq!(state.ml, MlStr::TomlBasic);
        let line = "close\"\"\"";
        let (spans, state) = hl.highlight_line(line, state);
        assert_spans(line, &spans);
        assert_eq!(state, LineState::default());
        assert_exact(line, &spans, "close\"\"\"", TokenKind::String);

        let line = "point = { x = 1, y = 2 }";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "point", TokenKind::Property);
        assert_exact(line, &spans, "x", TokenKind::Property);
        assert_exact(line, &spans, "y", TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_exact(line, &spans, "2", TokenKind::Number);

        // `[` in a value is punctuation, not a table header.
        let line = "list = [1, 2, 3]";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "list", TokenKind::Property);
        assert_exact(line, &spans, "1", TokenKind::Number);
        assert_eq!(exact(line, &spans, "["), TokenKind::Punctuation);
    }

    // ----- YAML -----

    #[test]
    fn yaml_keys_values_and_markers() {
        let hl = Highlighter::new(Language::Yaml);
        let lines = [
            "---",
            "# top comment",
            "name: SnowEditor",
            "nested:",
            "  - item-one",
            "  - key: value",
            "count: 42",
            "enabled: true",
            "nothing: null",
            "quoted: \"a value\"",
            "single: 'it''s fine'",
            "anchor: &base",
            "alias: *base",
            "url: https://example.com # comment",
        ];
        let spans = highlight_lines(&hl, &lines);

        assert_exact(lines[0], &spans[0], "---", TokenKind::Keyword);
        assert_eq!(spans[1].len(), 1);
        assert_exact(lines[1], &spans[1], "# top comment", TokenKind::Comment);
        assert_exact(lines[2], &spans[2], "name", TokenKind::Property);
        assert_plain(lines[2], &spans[2], "SnowEditor");
        assert_exact(lines[3], &spans[3], "nested", TokenKind::Property);
        assert_exact(lines[4], &spans[4], "-", TokenKind::Operator);
        assert_plain(lines[4], &spans[4], "item-one");
        assert_exact(lines[5], &spans[5], "-", TokenKind::Operator);
        assert_exact(lines[5], &spans[5], "key", TokenKind::Property);
        assert_plain(lines[5], &spans[5], "value");
        assert_exact(lines[6], &spans[6], "count", TokenKind::Property);
        assert_exact(lines[6], &spans[6], "42", TokenKind::Number);
        assert_exact(lines[7], &spans[7], "enabled", TokenKind::Property);
        assert_exact(lines[7], &spans[7], "true", TokenKind::Constant);
        assert_exact(lines[8], &spans[8], "nothing", TokenKind::Property);
        assert_exact(lines[8], &spans[8], "null", TokenKind::Constant);
        assert_exact(lines[9], &spans[9], "quoted", TokenKind::Property);
        assert_exact(lines[9], &spans[9], "\"a value\"", TokenKind::String);
        assert_exact(lines[10], &spans[10], "single", TokenKind::Property);
        assert_exact(lines[10], &spans[10], "'it''s fine'", TokenKind::String);
        assert_exact(lines[11], &spans[11], "anchor", TokenKind::Property);
        assert_exact(lines[11], &spans[11], "&base", TokenKind::Keyword);
        assert_exact(lines[12], &spans[12], "alias", TokenKind::Property);
        assert_exact(lines[12], &spans[12], "*base", TokenKind::Keyword);
        assert_exact(lines[13], &spans[13], "url", TokenKind::Property);
        assert_plain(lines[13], &spans[13], "https");
        assert_exact(lines[13], &spans[13], "//", TokenKind::Operator);
        assert_plain(lines[13], &spans[13], "example.com");
        assert_exact(lines[13], &spans[13], "# comment", TokenKind::Comment);

        // Quoted key followed by a colon is a property.
        let line = "\"quoted key\": value";
        let spans = one(&hl, line);
        assert_exact(line, &spans, "\"quoted key\"", TokenKind::Property);
        assert_plain(line, &spans, "value");
    }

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

    // ----- Unicode and state isolation -----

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
