//! Project-wide search: options, per-line matching, excerpts and result types.
//!
//! Matching is intentionally line-oriented so `^`/`$` anchor to line boundaries and
//! every hit maps directly to the editor's line/column coordinates. Search is a pure
//! function over the file list of a [`WorkspaceIndex`] snapshot, so it stays
//! independent of egui and of the application's UI state and can run on a worker
//! thread.
//!
//! The regex builder and the text-file reader are shared with `replace.rs`, so search
//! and replace can never drift apart on case sensitivity, regex handling or the
//! skip rules for binary, oversized and non-UTF-8 files.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};

use super::types::WorkspaceIndex;

/// Files larger than this are never searched.
pub(super) const MAX_SEARCH_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// A NUL byte within this many leading bytes marks a file as binary.
pub(super) const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Maximum number of characters in a search hit's excerpt.
const EXCERPT_MAX_CHARS: usize = 240;
/// Characters of context kept before a match in an excerpt.
const EXCERPT_LEAD_CHARS: usize = 60;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Options controlling [`search_workspace`].
#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// Match case when true; case-insensitive when false.
    pub case_sensitive: bool,
    /// Treat the query as a regular expression instead of a literal string.
    pub use_regex: bool,
    /// Maximum number of hits to collect (clamped to at least 1).
    pub max_results: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            use_regex: false,
            max_results: 500,
        }
    }
}

/// One match inside a workspace file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// Absolute path of the file containing the match.
    pub path: PathBuf,
    /// 0-based line number in the file.
    pub line: usize,
    /// 0-based char column of the match start on the full line.
    pub column: usize,
    /// Display excerpt of the line (at most 240 chars, without line terminator).
    pub line_text: String,
    /// Char offset of the match start within `line_text`.
    pub start: usize,
    /// Char offset of the match end within `line_text`.
    pub end: usize,
}

/// Aggregate result of [`search_workspace`].
#[derive(Clone, Debug, Default)]
pub struct SearchResult {
    /// Matches in file order ([`WorkspaceIndex::files`]), then line and column order.
    pub hits: Vec<SearchHit>,
    /// Number of files whose content was read and searched.
    pub files_searched: usize,
    /// True when more matches existed beyond the configured maximum.
    pub truncated: bool,
}

/// Why a project-wide search could not run.
#[derive(Debug)]
pub enum SearchError {
    /// The query is not a valid regular expression (`use_regex` mode only).
    InvalidPattern(String),
    /// Reading a file failed. Currently per-file errors are skipped instead, so this
    /// variant is reserved for future use and for API completeness.
    Io {
        /// The file that could not be read.
        path: PathBuf,
        /// The error reported by the operating system.
        source: std::io::Error,
    },
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPattern(message) => write!(f, "invalid search pattern: {message}"),
            Self::Io { path, source } => write!(f, "failed to read `{}`: {source}", path.display()),
        }
    }
}

impl std::error::Error for SearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared matching and file-reading rules
// ---------------------------------------------------------------------------

/// Build the per-line matcher shared by search and replace.
///
/// Literal mode escapes the query so regex metacharacters are matched verbatim;
/// regex mode passes the query through and reports invalid patterns as
/// [`SearchError::InvalidPattern`]. Case-insensitivity applies to both modes.
/// Callers apply the matcher one line at a time, so `^`/`$` anchor per line.
pub(super) fn build_matcher(query: &str, options: &SearchOptions) -> Result<Regex, SearchError> {
    let pattern = if options.use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|error| {
            SearchError::InvalidPattern(format!(
                "`{query}` is not a valid regular expression: {error}"
            ))
        })
}

/// Read a file as UTF-8 text when it is searchable, applying the shared skip rules.
///
/// Search and replace both use this so they skip exactly the same files: missing,
/// unreadable or non-regular files, files larger than [`MAX_SEARCH_FILE_BYTES`],
/// files containing a NUL byte in their first [`BINARY_SNIFF_BYTES`] (binary), and
/// files that are not valid UTF-8. The size is re-checked after reading in case the
/// file grew between the metadata call and the read.
pub(super) fn read_searchable_text(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SEARCH_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES {
        return None;
    }
    let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
    if bytes[..sniff_len].contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Search every indexed file in `index.files`.
///
/// The query is applied to each line separately, so matches never span lines and `^`
/// / `$` anchor to line boundaries. Literal mode escapes the query, so regex
/// metacharacters are matched verbatim; regex mode reports invalid patterns as
/// [`SearchError::InvalidPattern`]. Case-insensitivity applies to both modes.
///
/// Files that are unreadable, are not regular files, are larger than 8 MiB, contain
/// a NUL byte in their first 8 KiB, or are not valid UTF-8 are skipped silently and
/// do not count towards `files_searched`. Every non-overlapping match on a line is
/// reported (up to `max_results`); when another match exists past the limit,
/// `truncated` is set and the search stops immediately.
///
/// An empty query returns an empty result without touching the filesystem.
pub fn search_workspace(
    index: &WorkspaceIndex,
    query: &str,
    options: &SearchOptions,
) -> Result<SearchResult, SearchError> {
    let mut result = SearchResult::default();
    if query.is_empty() {
        return Ok(result);
    }

    let matcher = build_matcher(query, options)?;
    let max_results = options.max_results.max(1);

    'files: for path in &index.files {
        // Per-file problems are never fatal: skip the file and keep going.
        let Some(text) = read_searchable_text(path) else {
            continue;
        };

        result.files_searched += 1;
        for (line_number, line) in text.lines().enumerate() {
            let mut line_chars: Option<Vec<char>> = None;
            for found in matcher.find_iter(line) {
                if result.hits.len() >= max_results {
                    result.truncated = true;
                    break 'files;
                }
                let match_start = line[..found.start()].chars().count();
                let match_end = match_start + line[found.start()..found.end()].chars().count();
                let chars = line_chars.get_or_insert_with(|| line.chars().collect());
                let (line_text, start, end) = make_excerpt(chars, match_start, match_end);
                result.hits.push(SearchHit {
                    path: path.clone(),
                    line: line_number,
                    column: match_start,
                    line_text,
                    start,
                    end,
                });
            }
        }
    }

    Ok(result)
}

/// Build the excerpt window for a match on one line.
///
/// Returns `(line_text, start, end)`: the excerpt (at most [`EXCERPT_MAX_CHARS`]
/// characters), and the match's `[start, end)` char offsets relative to the excerpt.
/// `match_start` and `match_end` are char offsets into the full line. The window
/// starts [`EXCERPT_LEAD_CHARS`] characters before the match and is shortened when
/// the line ends sooner, so the excerpt never runs past the end of the line.
fn make_excerpt(
    line_chars: &[char],
    match_start: usize,
    match_end: usize,
) -> (String, usize, usize) {
    let line_len = line_chars.len();
    let window_start = match_start.saturating_sub(EXCERPT_LEAD_CHARS);
    let window_end = (window_start + EXCERPT_MAX_CHARS).min(line_len);
    let excerpt: String = line_chars[window_start..window_end].iter().collect();
    let excerpt_len = window_end - window_start;
    let start = (match_start - window_start).min(excerpt_len);
    let end = (match_end - window_start).min(excerpt_len).max(start);
    (excerpt, start, end)
}

#[cfg(test)]
mod tests;
