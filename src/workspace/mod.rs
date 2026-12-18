//! Workspace indexing, fuzzy matching, project-wide search and safe file operations.
//!
//! The module is UI-agnostic: it never touches egui or Win32, so every behaviour can
//! be exercised from unit tests. Filesystem operations resolve the workspace root to
//! its canonical form and re-resolve the target's parent directory before mutating
//! anything, so neither `..` components nor symlinks/junctions can move an operation
//! outside the workspace.
//!
//! # Scan consistency
//!
//! [`WorkspaceIndex::dirs`] holds an entry for every directory whose contents were
//! actually read (the root included). A directory entry can still appear in its
//! parent's child list without being scanned: it was listed, but the scan stopped
//! before reading it (truncation limit, depth cap, or an entry-count cut-off in the
//! middle of a listing). [`WorkspaceIndex::children`] returns an empty slice for such
//! directories. Unreadable subdirectories are listed but skipped silently and do not
//! set [`WorkspaceIndex::truncated`]; the truncation limits do. `files` only ever
//! contains files that were also listed in some directory's children, so the tree and
//! the search index never disagree about which files exist.

pub mod watch;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use regex::{NoExpand, RegexBuilder};

/// Directory names that are never indexed or descended into.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".idea",
    ".vscode",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
    ".pytest_cache",
    ".mypy_cache",
    ".gradle",
    "out",
    "coverage",
];

/// File names that are never indexed.
const IGNORED_FILES: &[&str] = &[".DS_Store", "Thumbs.db"];

/// Upper bound on indexed files before the scan is cut short.
const MAX_SCAN_FILES: usize = 50_000;
/// Upper bound on scanned directories (the root counts as one).
const MAX_SCAN_DIRS: usize = 4_000;
/// Deepest directory level traversed below the root (the root itself is depth 0).
const MAX_SCAN_DEPTH: usize = 64;

/// Files larger than this are never searched.
const MAX_SEARCH_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// A NUL byte within this many leading bytes marks a file as binary.
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Maximum number of characters in a search hit's excerpt.
const EXCERPT_MAX_CHARS: usize = 240;
/// Characters of context kept before a match in an excerpt.
const EXCERPT_LEAD_CHARS: usize = 60;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Something went wrong while scanning or mutating the workspace.
#[derive(Debug)]
pub enum WorkspaceError {
    /// An underlying filesystem operation failed.
    Io {
        /// What was being attempted, e.g. `"read directory"`.
        action: &'static str,
        /// The path the operation acted on.
        path: PathBuf,
        /// The error reported by the operating system.
        source: std::io::Error,
    },
    /// The path exists but is not a directory.
    NotADirectory(PathBuf),
    /// A path failed lexical validation (empty, absolute, traversal, ...).
    InvalidPath {
        /// The path that was rejected.
        path: PathBuf,
        /// Why it was rejected.
        reason: String,
    },
    /// A path resolves outside the workspace root (for example through a symlink).
    OutsideWorkspace(PathBuf),
    /// The destination of a create or rename already exists.
    AlreadyExists(PathBuf),
    /// The path does not exist.
    NotFound(PathBuf),
    /// The operation would modify or delete the workspace root itself.
    ProtectedRoot(PathBuf),
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                action,
                path,
                source,
            } => write!(f, "failed to {action} `{}`: {source}", path.display()),
            Self::NotADirectory(path) => write!(f, "`{}` is not a directory", path.display()),
            Self::InvalidPath { path, reason } => {
                write!(f, "invalid path `{}`: {reason}", path.display())
            }
            Self::OutsideWorkspace(path) => {
                write!(f, "`{}` resolves outside the workspace", path.display())
            }
            Self::AlreadyExists(path) => write!(f, "`{}` already exists", path.display()),
            Self::NotFound(path) => write!(f, "`{}` does not exist", path.display()),
            Self::ProtectedRoot(path) => {
                write!(
                    f,
                    "refusing to modify the workspace root `{}`",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for WorkspaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Index
// ---------------------------------------------------------------------------

/// One child entry of an indexed directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Absolute path of the entry (built from the canonical workspace root).
    pub path: PathBuf,
    /// Final name of the entry, lossily decoded when it is not valid UTF-8.
    pub name: String,
    /// Whether the entry is a directory.
    pub is_dir: bool,
}

/// A snapshot of the workspace tree produced by [`scan_workspace`].
#[derive(Clone, Debug, Default)]
pub struct WorkspaceIndex {
    /// Canonical (absolute) root of the workspace.
    pub root: PathBuf,
    /// Final component of [`Self::root`] (lossy for non-UTF-8 roots).
    pub root_name: String,
    /// Children for each indexed directory (root included), sorted directories-first
    /// and then by case-insensitive name.
    pub dirs: BTreeMap<PathBuf, Vec<FileEntry>>,
    /// All indexed file paths, sorted case-insensitively by relative display path.
    pub files: Vec<PathBuf>,
    /// True if an entry limit (files, directories or depth) cut the scan short.
    pub truncated: bool,
}

impl WorkspaceIndex {
    /// Children of `dir`, or an empty slice when `dir` is not an indexed directory
    /// (including directories that were listed but never scanned).
    pub fn children(&self, dir: &Path) -> &[FileEntry] {
        self.dirs.get(dir).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Forward-slash path relative to the workspace root (`""` if `path == root`).
    ///
    /// Non-UTF-8 components are replaced with the Unicode replacement character. A
    /// path that is not under the root is returned lossily in full (with `\`
    /// separators converted to `/`).
    pub fn relative(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rest) => forward_slash_path(rest),
            Err(_) => path.to_string_lossy().replace('\\', "/"),
        }
    }

    /// Number of indexed files.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }
}

/// Join the normal components of `path` with `/`.
fn forward_slash_path(path: &Path) -> String {
    let mut out = String::new();
    for component in path.components() {
        let text = match component {
            Component::Normal(part) => part.to_string_lossy(),
            Component::ParentDir => std::borrow::Cow::Borrowed(".."),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => continue,
        };
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&text);
    }
    out
}

/// Limits that stop a scan before it becomes unreasonable.
#[derive(Clone, Copy, Debug)]
struct ScanLimits {
    max_files: usize,
    max_dirs: usize,
    max_depth: usize,
}

const DEFAULT_SCAN_LIMITS: ScanLimits = ScanLimits {
    max_files: MAX_SCAN_FILES,
    max_dirs: MAX_SCAN_DIRS,
    max_depth: MAX_SCAN_DEPTH,
};

/// Scan a folder tree on the calling thread.
///
/// The root is canonicalized first. Returns [`WorkspaceError::NotFound`] when the
/// root does not exist, [`WorkspaceError::NotADirectory`] when it is not a directory
/// and [`WorkspaceError::Io`] when it cannot be read. Ignored directories/files,
/// symlinks/junctions and special entries are skipped; unreadable subdirectories are
/// skipped silently. The tree is walked iteratively (no recursion), so deeply nested
/// folders cannot overflow the stack.
pub fn scan_workspace(root: &Path) -> Result<WorkspaceIndex, WorkspaceError> {
    scan_workspace_with_limits(root, DEFAULT_SCAN_LIMITS)
}

fn scan_workspace_with_limits(
    root: &Path,
    limits: ScanLimits,
) -> Result<WorkspaceIndex, WorkspaceError> {
    let canonical_root = canonicalize_root(root)?;
    match fs::metadata(&canonical_root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(WorkspaceError::NotADirectory(root.to_path_buf())),
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect",
                path: root.to_path_buf(),
                source,
            });
        }
    }
    let root_name = canonical_root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| canonical_root.to_string_lossy().into_owned());

    let max_dirs = limits.max_dirs.max(1);
    let max_files = limits.max_files;

    let mut dirs: BTreeMap<PathBuf, Vec<FileEntry>> = BTreeMap::new();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut truncated = false;
    let mut stop = false;
    // Explicit stack of (directory, depth). Children are pushed in reverse sorted
    // order so the stack pops them in sorted order, making the DFS deterministic.
    let mut stack: Vec<(PathBuf, usize)> = vec![(canonical_root.clone(), 0)];

    loop {
        let Some((dir, depth)) = stack.pop() else {
            break;
        };
        if dirs.len() >= max_dirs {
            // The queued directory stays listed in its parent but is never scanned.
            truncated = true;
            break;
        }
        let read_dir = match fs::read_dir(&dir) {
            Ok(read_dir) => read_dir,
            Err(source) => {
                if depth == 0 {
                    return Err(WorkspaceError::Io {
                        action: "read directory",
                        path: dir,
                        source,
                    });
                }
                // Unreadable subdirectory: skipped silently. It stays listed in its
                // parent and `children()` reports no children for it.
                continue;
            }
        };

        // Collect the raw entries first so sorting (and therefore the order in which
        // limits are hit) is independent of the order the OS enumerates them in.
        let mut raw: Vec<(OsString, PathBuf, fs::FileType)> = Vec::new();
        for entry in read_dir {
            let Ok(entry) = entry else { continue };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            raw.push((entry.file_name(), entry.path(), file_type));
        }
        raw.sort_by_cached_key(|(name, _, file_type)| {
            let name = name.to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            (!file_type.is_dir(), lower, name)
        });

        let mut entries: Vec<FileEntry> = Vec::new();
        let mut subdirs: Vec<(PathBuf, usize)> = Vec::new();
        for (name, path, file_type) in raw {
            if stop {
                break;
            }
            // Never follow symlinks or junctions: they can escape the workspace or
            // form cycles. Only regular files and real directories are indexed.
            if file_type.is_symlink() {
                continue;
            }
            let name = name.to_string_lossy().into_owned();
            if file_type.is_dir() {
                if IGNORED_DIRS.contains(&name.as_str()) {
                    continue;
                }
                entries.push(FileEntry {
                    path: path.clone(),
                    name,
                    is_dir: true,
                });
                if depth + 1 > limits.max_depth {
                    // Listed, but too deep to scan without risking the stack.
                    truncated = true;
                } else {
                    subdirs.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                if IGNORED_FILES.contains(&name.as_str()) {
                    continue;
                }
                if files.len() >= max_files {
                    // Stop cleanly: the entry that would exceed the limit and
                    // everything after it is left out of both `files` and `dirs`.
                    truncated = true;
                    stop = true;
                    break;
                }
                files.push(path.clone());
                entries.push(FileEntry {
                    path,
                    name,
                    is_dir: false,
                });
            }
            // Other entry types (devices, sockets, ...) are ignored.
        }

        dirs.insert(dir, entries);
        if stop {
            break;
        }
        for (subdir, child_depth) in subdirs.into_iter().rev() {
            stack.push((subdir, child_depth));
        }
    }

    files.sort_by_cached_key(|path| {
        let relative = forward_slash_path(path.strip_prefix(&canonical_root).unwrap_or(path));
        let lower = relative.to_lowercase();
        (lower, relative)
    });

    Ok(WorkspaceIndex {
        root: canonical_root,
        root_name,
        dirs,
        files,
        truncated,
    })
}

/// Spawn [`scan_workspace`] on a background thread and return the result channel.
///
/// The channel always yields exactly one result unless the worker panics; a failure
/// to spawn the thread is delivered as [`WorkspaceError::Io`] through the channel.
pub fn spawn_scan(root: &Path) -> Receiver<Result<WorkspaceIndex, WorkspaceError>> {
    let (sender, receiver) = mpsc::channel();
    let thread_root = root.to_path_buf();
    let thread_sender = sender.clone();
    let spawned = thread::Builder::new()
        .name("snow-workspace-scan".to_string())
        .spawn(move || {
            let result = scan_workspace(&thread_root);
            // The receiver may already be gone; the scan result is then simply dropped.
            let _ = thread_sender.send(result);
        });
    if let Err(source) = spawned {
        let _ = sender.send(Err(WorkspaceError::Io {
            action: "spawn scan thread",
            path: root.to_path_buf(),
            source,
        }));
    }
    receiver
}

/// Resolve `root` to its canonical absolute form.
fn canonicalize_root(root: &Path) -> Result<PathBuf, WorkspaceError> {
    match fs::canonicalize(root) {
        Ok(path) => Ok(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Err(WorkspaceError::NotFound(root.to_path_buf()))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "canonicalize",
            path: root.to_path_buf(),
            source,
        }),
    }
}

// ---------------------------------------------------------------------------
// Fuzzy matching
// ---------------------------------------------------------------------------

/// Result of a successful [`fuzzy_match`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher is better. Ranks e.g. the query `"main"` as `src/main.rs > src/domain.rs`.
    pub score: i32,
    /// Byte offsets in `target` of the matched chars, ascending; one per query char.
    pub indices: Vec<usize>,
}

/// Per matched character.
const FUZZY_MATCH_SCORE: i32 = 16;
/// Added for every matched character that directly continues the previous match.
const FUZZY_CONTIGUOUS_BONUS: i32 = 18;
/// Added when a match starts a word or path component (or camelCase hump).
const FUZZY_BOUNDARY_BONUS: i32 = 24;
/// Added per matched character that falls inside the file name (last component).
const FUZZY_FILENAME_BONUS: i32 = 10;
/// Subtracted per character before the first match.
const FUZZY_LEADING_PENALTY: i32 = 1;
/// Subtracted per character skipped between two matches.
const FUZZY_GAP_PENALTY: i32 = 6;
/// Extra subtraction for opening a new gap between two matches.
const FUZZY_GAP_OPEN_PENALTY: i32 = 4;

/// Case-insensitive subsequence fuzzy match of `query` against `target`.
///
/// Matching works on characters: `indices` are the byte offsets in `target` of the
/// matched characters (one per query character, ascending). An empty query never
/// matches, nor does a query that is not a subsequence of `target`.
///
/// The target is expected to be a forward-slash path, so a `/` in the query consumes
/// a `/` (or `\`) in the target. Scoring rewards contiguous runs, matches at
/// word/path boundaries and matches inside the file name, and penalizes leading and
/// skipped characters. After the greedy forward pass the match is tightened from the
/// right so later, denser runs win (e.g. `"main"` lights up the trailing contiguous
/// `main` in `m_a_i_n_main`).
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let query_chars: Vec<char> = query.chars().collect();
    if query_chars.is_empty() {
        return None;
    }
    let target_chars: Vec<(usize, char)> = target.char_indices().collect();
    if target_chars.is_empty() {
        return None;
    }

    // Greedy forward pass: earliest possible match for every query character.
    let mut positions: Vec<usize> = Vec::with_capacity(query_chars.len());
    let mut next_query = 0usize;
    for (index, &(_, target_char)) in target_chars.iter().enumerate() {
        if next_query < query_chars.len()
            && fuzzy_char_matches(query_chars[next_query], target_char)
        {
            positions.push(index);
            next_query += 1;
            if next_query == query_chars.len() {
                break;
            }
        }
    }
    if next_query < query_chars.len() {
        return None;
    }

    // Backward tightening pass: move every match as far right as possible without
    // crossing the following match. Each position still matches its query char and
    // the positions stay strictly ascending.
    let mut limit = target_chars.len();
    for query_index in (0..query_chars.len()).rev() {
        let mut best = positions[query_index];
        for candidate in (best + 1..limit).rev() {
            if fuzzy_char_matches(query_chars[query_index], target_chars[candidate].1) {
                best = candidate;
                break;
            }
        }
        positions[query_index] = best;
        limit = best;
    }

    // The file name starts after the last path separator (the whole target when the
    // target has no separator).
    let file_name_start = target_chars
        .iter()
        .rposition(|&(_, c)| is_path_separator(c))
        .map_or(0, |separator| separator + 1);

    let first_position = positions[0];
    let mut score = -(first_position as i32) * FUZZY_LEADING_PENALTY;
    let mut indices = Vec::with_capacity(positions.len());
    let mut previous_match: Option<usize> = None;
    for &position in &positions {
        let (byte_offset, target_char) = target_chars[position];
        indices.push(byte_offset);
        score += FUZZY_MATCH_SCORE;
        let before = position
            .checked_sub(1)
            .map(|previous_index| target_chars[previous_index].1);
        if is_word_boundary(before, target_char) {
            score += FUZZY_BOUNDARY_BONUS;
        }
        if position >= file_name_start {
            score += FUZZY_FILENAME_BONUS;
        }
        match previous_match {
            Some(previous) if position == previous + 1 => score += FUZZY_CONTIGUOUS_BONUS,
            Some(previous) => {
                let gap = position - previous - 1;
                score -= gap as i32 * FUZZY_GAP_PENALTY + FUZZY_GAP_OPEN_PENALTY;
            }
            None => {}
        }
        previous_match = Some(position);
    }

    Some(FuzzyMatch { score, indices })
}

/// Does the query character `query` match the target character `target`?
///
/// `/` and `\` in the query consume either path separator in the target. Everything
/// else is compared for single-character case-insensitive equality.
fn fuzzy_char_matches(query: char, target: char) -> bool {
    if is_path_separator(query) {
        is_path_separator(target)
    } else {
        chars_equal_ignore_case(query, target)
    }
}

/// Single-character, case-insensitive equality.
///
/// Characters whose lowercase mapping expands to several characters (such as `İ`) do
/// not participate in that expansion, so the match stays one query character per one
/// target character and `indices` always has one entry per query character.
fn chars_equal_ignore_case(a: char, b: char) -> bool {
    if a == b {
        return true;
    }
    let mut a_lower = a.to_lowercase();
    let mut b_lower = b.to_lowercase();
    match (a_lower.next(), b_lower.next()) {
        (Some(a_char), Some(b_char)) => {
            a_char == b_char && a_lower.next().is_none() && b_lower.next().is_none()
        }
        _ => false,
    }
}

fn is_path_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

fn is_word_separator(c: char) -> bool {
    is_path_separator(c)
        || matches!(
            c,
            '.' | '_'
                | '-'
                | ' '
                | ':'
                | '@'
                | '+'
                | '~'
                | '('
                | ')'
                | '['
                | ']'
                | ','
                | ';'
                | '='
                | '&'
        )
}

/// A match starts a new word when it is at the start of the target, right after a
/// separator, or at a camelCase hump (`lower` followed by `Upper`).
fn is_word_boundary(previous: Option<char>, current: char) -> bool {
    match previous {
        None => true,
        Some(previous) => {
            is_word_separator(previous) || (previous.is_lowercase() && current.is_uppercase())
        }
    }
}

// ---------------------------------------------------------------------------
// Project-wide search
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

    let pattern = if options.use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let matcher = RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|error| {
            SearchError::InvalidPattern(format!(
                "`{query}` is not a valid regular expression: {error}"
            ))
        })?;
    let max_results = options.max_results.max(1);

    'files: for path in &index.files {
        // Per-file problems are never fatal: skip the file and keep going.
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        // Re-check after reading in case the file grew between the metadata call and the read.
        if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
        if bytes[..sniff_len].contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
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

/// Summary of a project-wide replacement run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplaceReport {
    /// Files whose content was read and searched.
    pub files_scanned: usize,
    /// Files that were rewritten on disk.
    pub files_changed: Vec<PathBuf>,
    /// Total match occurrences replaced in rewritten files.
    pub replacements: usize,
    /// Files skipped because they have unsaved editor changes.
    pub skipped_unsaved: usize,
    /// Files that could not be written, with their error messages.
    pub failed: Vec<(PathBuf, String)>,
}

/// Replace every match of `query` in `index.files` with `replacement`.
///
/// Matching uses the same per-line, case and regex rules as
/// [`search_workspace`]. Files listed in `unsaved_paths` are not modified and
/// reported in `skipped_unsaved` when they contain a match. Literal mode treats
/// `replacement` literally (including `$`); regex mode expands `$1`/`${name}`
/// capture references. Line endings are preserved. Files that are unreadable,
/// binary, oversized or not valid UTF-8 are skipped just like in search.
pub fn replace_workspace(
    index: &WorkspaceIndex,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    unsaved_paths: &[PathBuf],
) -> Result<ReplaceReport, SearchError> {
    let mut report = ReplaceReport::default();
    if query.is_empty() {
        return Ok(report);
    }
    let pattern = if options.use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let matcher = RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|error| {
            SearchError::InvalidPattern(format!(
                "`{query}` is not a valid regular expression: {error}"
            ))
        })?;
    let unsaved_paths: Vec<PathBuf> = unsaved_paths
        .iter()
        .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
        .collect();
    for path in &index.files {
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
        if bytes[..sniff_len].contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        report.files_scanned += 1;
        let (updated, replacements) =
            replace_in_text(&text, &matcher, replacement, !options.use_regex);
        if replacements == 0 || updated == text {
            continue;
        }
        if unsaved_paths.iter().any(|unsaved| unsaved == path) {
            report.skipped_unsaved += 1;
            continue;
        }
        match fs::write(path, updated.as_bytes()) {
            Ok(()) => {
                report.files_changed.push(path.clone());
                report.replacements += replacements;
            }
            Err(error) => report.failed.push((path.clone(), error.to_string())),
        }
    }
    Ok(report)
}

fn replace_in_text(
    text: &str,
    matcher: &regex::Regex,
    replacement: &str,
    literal: bool,
) -> (String, usize) {
    let mut output = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut rest = text;
    while let Some(newline) = rest.find('\n') {
        let segment = &rest[..=newline];
        let (line, ending) = if let Some(stripped) = segment.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else {
            (&segment[..segment.len() - 1], "\n")
        };
        let (replaced, replaced_count) = replace_line(line, matcher, replacement, literal);
        output.push_str(&replaced);
        output.push_str(ending);
        count += replaced_count;
        rest = &rest[newline + 1..];
    }
    if !rest.is_empty() {
        let (replaced, replaced_count) = replace_line(rest, matcher, replacement, literal);
        output.push_str(&replaced);
        count += replaced_count;
    }
    (output, count)
}

fn replace_line(
    line: &str,
    matcher: &regex::Regex,
    replacement: &str,
    literal: bool,
) -> (String, usize) {
    let count = matcher.find_iter(line).count();
    if count == 0 {
        return (line.to_owned(), 0);
    }
    let replaced = if literal {
        matcher
            .replace_all(line, NoExpand(replacement))
            .into_owned()
    } else {
        matcher.replace_all(line, replacement).into_owned()
    };
    (replaced, count)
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

// ---------------------------------------------------------------------------
// Safe path handling
// ---------------------------------------------------------------------------

/// Validate and join a workspace-relative path.
///
/// Rejects empty paths, absolute paths, any `ParentDir`/`RootDir`/`Prefix`
/// component (including Windows drive and UNC prefixes), and NUL characters.
/// `CurDir` components are accepted and dropped, so `./a/./b` becomes `<root>/a/b`
/// and `.` resolves to `root` itself. The result is purely lexical: no filesystem
/// access happens here, and because only normal components can be appended to `root`
/// the joined path is always lexically inside it.
pub fn safe_join(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    if relative.as_os_str().is_empty() {
        return Err(WorkspaceError::InvalidPath {
            path: relative.to_path_buf(),
            reason: "path is empty".to_string(),
        });
    }
    let mut cleaned = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                if contains_nul(part) {
                    return Err(WorkspaceError::InvalidPath {
                        path: relative.to_path_buf(),
                        reason: "path contains a NUL character".to_string(),
                    });
                }
                cleaned.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: "`..` components are not allowed".to_string(),
                });
            }
            Component::RootDir => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: "absolute paths are not allowed".to_string(),
                });
            }
            Component::Prefix(prefix) => {
                return Err(WorkspaceError::InvalidPath {
                    path: relative.to_path_buf(),
                    reason: format!(
                        "paths with a drive or prefix (`{}`) are not allowed",
                        prefix.as_os_str().to_string_lossy()
                    ),
                });
            }
        }
    }
    let joined = if cleaned.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(&cleaned)
    };
    if !joined.starts_with(root) {
        return Err(WorkspaceError::OutsideWorkspace(joined));
    }
    Ok(joined)
}

/// Does this OS string contain a NUL character?
fn contains_nul(text: &OsStr) -> bool {
    text.as_encoded_bytes().contains(&0)
}

/// Canonicalize the root and join `relative` onto it, refusing the root itself.
///
/// Returns `(canonical_root, joined)` where `joined` is lexically inside the root and
/// strictly below it. Rejects traversal and the root with [`WorkspaceError::ProtectedRoot`].
fn resolve_workspace_target(
    root: &Path,
    relative: &Path,
) -> Result<(PathBuf, PathBuf), WorkspaceError> {
    let canonical_root = canonicalize_root(root)?;
    let joined = safe_join(&canonical_root, relative)?;
    if joined == canonical_root {
        return Err(WorkspaceError::ProtectedRoot(root.to_path_buf()));
    }
    Ok((canonical_root, joined))
}

/// Validate the parent directory of `joined` and resolve symlinks in it.
///
/// The parent must exist and be a directory; its canonical form must still lie
/// inside `canonical_root` (this is what stops `create_file(root, "link/out.txt")`
/// from writing through a directory symlink or junction that points elsewhere).
/// Returns the canonical parent and the final entry name.
fn resolve_parent(
    canonical_root: &Path,
    joined: &Path,
) -> Result<(PathBuf, OsString), WorkspaceError> {
    let (Some(parent), Some(name)) = (joined.parent(), joined.file_name()) else {
        return Err(WorkspaceError::InvalidPath {
            path: joined.to_path_buf(),
            reason: "path has no parent directory".to_string(),
        });
    };
    match fs::metadata(parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(WorkspaceError::NotADirectory(parent.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(WorkspaceError::NotFound(parent.to_path_buf()));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect parent directory",
                path: parent.to_path_buf(),
                source,
            });
        }
    }
    let canonical_parent = fs::canonicalize(parent).map_err(|source| WorkspaceError::Io {
        action: "canonicalize parent directory",
        path: parent.to_path_buf(),
        source,
    })?;
    if !canonical_parent.starts_with(canonical_root) {
        return Err(WorkspaceError::OutsideWorkspace(joined.to_path_buf()));
    }
    Ok((canonical_parent, name.to_os_string()))
}

/// Fail with [`WorkspaceError::AlreadyExists`] when anything (including a dangling
/// symlink) is present at `target`.
fn ensure_absent(target: &Path) -> Result<(), WorkspaceError> {
    match fs::symlink_metadata(target) {
        Ok(_) => Err(WorkspaceError::AlreadyExists(target.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::Io {
            action: "inspect",
            path: target.to_path_buf(),
            source,
        }),
    }
}

/// Validate a replacement name for [`rename_path`]: a single normal path component.
fn validate_new_name(new_name: &str) -> Result<&OsStr, WorkspaceError> {
    let invalid = |reason: &str| WorkspaceError::InvalidPath {
        path: PathBuf::from(new_name),
        reason: reason.to_string(),
    };
    if new_name.is_empty() {
        return Err(invalid("new name is empty"));
    }
    if new_name.contains(['/', '\\']) {
        return Err(invalid("new name must not contain path separators"));
    }
    if new_name.contains('\0') {
        return Err(invalid("new name must not contain a NUL character"));
    }
    let candidate = Path::new(new_name);
    let mut components = candidate.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == candidate.as_os_str() => Ok(part),
        (Some(Component::Prefix(_)), _) => {
            Err(invalid("new name must not contain a drive or root prefix"))
        }
        (Some(Component::RootDir), _) => Err(invalid("new name must not be an absolute path")),
        (Some(Component::ParentDir), _) => Err(invalid("new name must not be `..`")),
        (Some(Component::CurDir), _) => Err(invalid("new name must not be `.`")),
        _ => Err(invalid("new name must be a single normal file name")),
    }
}

/// Create a new empty file inside the workspace.
///
/// `relative` must name a new entry (its parent directory must already exist);
/// `.`-style paths that resolve to the workspace root are refused with
/// [`WorkspaceError::ProtectedRoot`]. The destination must not exist
/// ([`WorkspaceError::AlreadyExists`]), including dangling symlinks. Returns the
/// absolute path of the new file.
pub fn create_file(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, name) = resolve_parent(&canonical_root, &joined)?;
    let target = parent.join(name);
    ensure_absent(&target)?;
    match fs::File::create_new(&target) {
        Ok(_file) => Ok(target),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            Err(WorkspaceError::AlreadyExists(target))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "create file",
            path: target,
            source,
        }),
    }
}

/// Create a single new directory inside the workspace.
///
/// The parent directory must already exist; missing intermediate directories are not
/// created. Errors with [`WorkspaceError::AlreadyExists`] when anything already
/// exists at the destination and with [`WorkspaceError::ProtectedRoot`] when the
/// path resolves to the workspace root. Returns the absolute path of the new directory.
pub fn create_dir(root: &Path, relative: &Path) -> Result<PathBuf, WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, name) = resolve_parent(&canonical_root, &joined)?;
    let target = parent.join(name);
    ensure_absent(&target)?;
    match fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            Err(WorkspaceError::AlreadyExists(target))
        }
        Err(source) => Err(WorkspaceError::Io {
            action: "create directory",
            path: target,
            source,
        }),
    }
}

/// Rename an existing workspace entry to `new_name` in the same directory.
///
/// `new_name` must be a single normal file name: path separators, `.`, `..`, drive
/// prefixes and NUL characters are rejected with [`WorkspaceError::InvalidPath`].
/// Renaming to the identical current name is a no-op that returns the current path;
/// any other name that already exists at the destination fails with
/// [`WorkspaceError::AlreadyExists`] (this includes case-only renames on
/// case-insensitive filesystems). Symlinks are renamed as links, leaving their
/// targets untouched. Returns the new absolute path.
pub fn rename_path(
    root: &Path,
    relative: &Path,
    new_name: &str,
) -> Result<PathBuf, WorkspaceError> {
    let new_component = validate_new_name(new_name)?;
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (parent, current_name) = resolve_parent(&canonical_root, &joined)?;
    let current = parent.join(&current_name);
    match fs::symlink_metadata(&current) {
        Ok(_) => {}
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect",
                path: current,
                source,
            });
        }
    }
    if current_name.as_os_str() == new_component {
        return Ok(current);
    }
    let destination = parent.join(new_component);
    ensure_absent(&destination)?;
    match fs::rename(&current, &destination) {
        Ok(()) => Ok(destination),
        Err(source) => Err(WorkspaceError::Io {
            action: "rename",
            path: current,
            source,
        }),
    }
}

/// Delete a workspace file, symlink or directory tree.
///
/// Refuses the workspace root itself ([`WorkspaceError::ProtectedRoot`]), rejects
/// lexical traversal ([`WorkspaceError::InvalidPath`]) and refuses anything whose
/// parent directory resolves outside the workspace, including through symlinks or
/// junctions ([`WorkspaceError::OutsideWorkspace`]). Deleting a symlink or junction
/// removes only the link, never its target. Missing targets are reported as
/// [`WorkspaceError::NotFound`]. Real directory trees are removed recursively;
/// links encountered inside such a tree are unlinked without following them.
pub fn delete_path(root: &Path, relative: &Path) -> Result<(), WorkspaceError> {
    let (canonical_root, joined) = resolve_workspace_target(root, relative)?;
    let (Some(parent), Some(name)) = (joined.parent(), joined.file_name()) else {
        return Err(WorkspaceError::InvalidPath {
            path: joined,
            reason: "path has no parent directory".to_string(),
        });
    };
    // Resolve the parent through symlinks first; this is what keeps a deletion from
    // escaping the workspace via a linked directory.
    let canonical_parent = match fs::canonicalize(parent) {
        Ok(path) => path,
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "canonicalize parent directory",
                path: parent.to_path_buf(),
                source,
            });
        }
    };
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(WorkspaceError::OutsideWorkspace(joined));
    }
    // A file in the middle of the relative path means the target cannot exist.
    match fs::metadata(&canonical_parent) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(WorkspaceError::NotFound(joined)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect parent directory",
                path: canonical_parent,
                source,
            });
        }
    }
    let target = canonical_parent.join(name);
    // `symlink_metadata` does not follow links, so a symlink is detected as a link.
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(source)
            if source.kind() == io::ErrorKind::NotFound
                || source.kind() == io::ErrorKind::NotADirectory =>
        {
            return Err(WorkspaceError::NotFound(joined));
        }
        Err(source) => {
            return Err(WorkspaceError::Io {
                action: "inspect",
                path: target,
                source,
            });
        }
    };
    let file_type = metadata.file_type();
    let result = if file_type.is_symlink() {
        // Symlinks and junctions (which Rust also reports as symlinks) are removed
        // as links; their targets are never touched.
        remove_symlink(&target)
    } else if file_type.is_dir() {
        fs::remove_dir_all(&target)
    } else {
        fs::remove_file(&target)
    };
    result.map_err(|source| WorkspaceError::Io {
        action: "delete",
        path: target,
        source,
    })
}

/// Remove a symlink or junction itself, leaving the target alone.
///
/// File symlinks are removed with `remove_file`. Directory symlinks and junctions
/// are removed with `remove_dir`, which deletes the reparse point without touching
/// the directory it points at.
fn remove_symlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(file_error) => match fs::remove_dir(path) {
            Ok(()) => Ok(()),
            Err(_) => Err(file_error),
        },
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Create a scratch directory under `target/test-tmp`.
    ///
    /// The compiled test binaries are only allowed to write beneath the project's
    /// `target` directory in this environment, so the system temp directory cannot
    /// be used for `tempfile::tempdir()`.
    fn test_dir() -> TempDir {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
        fs::create_dir_all(&base).unwrap();
        tempfile::tempdir_in(base).unwrap()
    }

    /// Write `content` to `root/relative`, creating parent directories as needed.
    fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        path
    }

    fn relative_files(index: &WorkspaceIndex) -> Vec<String> {
        index.files.iter().map(|p| index.relative(p)).collect()
    }

    fn child_names(index: &WorkspaceIndex, dir: &Path) -> Vec<String> {
        index.children(dir).iter().map(|e| e.name.clone()).collect()
    }

    /// Try to create a file symlink; returns false when the platform refuses (for
    /// example Windows without Developer Mode or administrator rights).
    fn try_symlink_file(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    /// Try to create a directory symlink; returns false when the platform refuses.
    fn try_symlink_dir(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link).is_ok()
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    /// Try to create a directory junction (Windows, no privilege required).
    #[cfg(windows)]
    fn try_junction(target: &Path, link: &Path) -> bool {
        matches!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status(),
            Ok(status) if status.success()
        )
    }

    /// Try to create a directory link: a real symlink when the platform allows it,
    /// otherwise (on Windows without the symlink privilege) a junction. Both are
    /// reparse points that Rust reports through `FileType::is_symlink`, so the same
    /// safety rules apply to either.
    fn try_dir_link(target: &Path, link: &Path) -> bool {
        if try_symlink_dir(target, link) {
            return true;
        }
        #[cfg(windows)]
        {
            try_junction(target, link)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    // ----- scan_workspace ---------------------------------------------------

    #[test]
    fn scan_indexes_tree_sorts_dirs_first_and_skips_ignored() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "zeta.txt", "z");
        write_file(root, "alpha.txt", "a");
        write_file(root, "Beta.txt", "b");
        write_file(root, "sub/child.txt", "c");
        write_file(root, "sub/nested/deep.txt", "d");
        write_file(root, ".DS_Store", "junk");
        write_file(root, "Thumbs.db", "junk");
        write_file(root, "sub/.DS_Store", "junk");
        for ignored in [
            ".git",
            ".hg",
            ".svn",
            "node_modules",
            "target",
            "dist",
            "build",
            ".next",
            ".nuxt",
            ".idea",
            ".vscode",
            "__pycache__",
            ".venv",
            "venv",
            ".cache",
            ".pytest_cache",
            ".mypy_cache",
            ".gradle",
            "out",
            "coverage",
        ] {
            write_file(root, &format!("{ignored}/inside.txt"), "ignored");
        }
        fs::create_dir_all(root.join("empty_dir")).unwrap();

        let index = scan_workspace(root).unwrap();
        let canonical = fs::canonicalize(root).unwrap();

        assert_eq!(index.root, canonical);
        assert_eq!(
            index.root_name,
            canonical.file_name().unwrap().to_string_lossy()
        );
        assert!(!index.truncated);
        assert_eq!(index.file_count(), 5);
        assert_eq!(
            relative_files(&index),
            vec![
                "alpha.txt",
                "Beta.txt",
                "sub/child.txt",
                "sub/nested/deep.txt",
                "zeta.txt"
            ]
        );

        // Directories first, then files; each group sorted case-insensitively.
        assert_eq!(
            child_names(&index, &canonical),
            vec!["empty_dir", "sub", "alpha.txt", "Beta.txt", "zeta.txt"]
        );
        assert_eq!(
            child_names(&index, &canonical.join("sub")),
            vec!["nested", "child.txt"]
        );
        assert_eq!(
            relative_files(&index).len(),
            index
                .dirs
                .values()
                .flat_map(|entries| entries.iter())
                .filter(|entry| !entry.is_dir)
                .count()
        );

        // Entry metadata matches the directory it was listed under.
        let sub_entry = index
            .children(&canonical)
            .iter()
            .find(|entry| entry.name == "sub")
            .unwrap();
        assert!(sub_entry.is_dir);
        assert_eq!(sub_entry.path, canonical.join("sub"));

        // Ignored directories were not indexed at all.
        for ignored in [".git", "node_modules", "target", ".vscode", "coverage"] {
            assert!(!index.dirs.contains_key(&canonical.join(ignored)));
            assert!(
                index
                    .children(&canonical)
                    .iter()
                    .all(|entry| entry.name != ignored)
            );
        }
        // Dirs map holds exactly the scanned directories.
        let mut keys: Vec<String> = index.dirs.keys().map(|path| index.relative(path)).collect();
        keys.sort();
        assert_eq!(keys, vec!["", "empty_dir", "sub", "sub/nested"]);
        assert!(index.children(&canonical.join("empty_dir")).is_empty());
        assert!(index.children(&canonical.join("does_not_exist")).is_empty());
    }

    #[test]
    fn scan_empty_workspace_has_root_but_no_entries() {
        let dir = test_dir();
        let index = scan_workspace(dir.path()).unwrap();
        assert!(index.files.is_empty());
        assert_eq!(index.file_count(), 0);
        assert!(index.children(&index.root).is_empty());
        assert!(index.dirs.contains_key(&index.root));
        assert_eq!(index.dirs.len(), 1);
        assert!(!index.truncated);
        assert!(!index.root_name.is_empty());
    }

    #[test]
    fn scan_root_errors() {
        let dir = test_dir();
        let missing = dir.path().join("missing");
        assert!(matches!(
            scan_workspace(&missing),
            Err(WorkspaceError::NotFound(_))
        ));

        let file = write_file(dir.path(), "plain.txt", "not a directory");
        assert!(matches!(
            scan_workspace(&file),
            Err(WorkspaceError::NotADirectory(_))
        ));
    }

    #[test]
    fn scan_with_file_limit_stops_cleanly_and_consistently() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "a.txt", "a");
        write_file(root, "b.txt", "b");
        write_file(root, "c.txt", "c");
        write_file(root, "sub/d.txt", "d");

        let index = scan_workspace_with_limits(
            root,
            ScanLimits {
                max_files: 2,
                max_dirs: MAX_SCAN_DIRS,
                max_depth: MAX_SCAN_DEPTH,
            },
        )
        .unwrap();

        assert!(index.truncated);
        let canonical = fs::canonicalize(root).unwrap();
        assert_eq!(relative_files(&index), vec!["a.txt", "b.txt"]);
        // "sub" is listed but never scanned because the scan stopped.
        assert_eq!(
            child_names(&index, &canonical),
            vec!["sub", "a.txt", "b.txt"]
        );
        assert!(index.children(&canonical.join("sub")).is_empty());
        assert!(!index.dirs.contains_key(&canonical.join("sub")));
        // Every file listed in the tree is also in the search index.
        for entries in index.dirs.values() {
            for entry in entries.iter().filter(|entry| !entry.is_dir) {
                assert!(index.files.contains(&entry.path));
            }
        }
    }

    #[test]
    fn scan_with_exact_file_limit_is_not_truncated() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "a.txt", "a");
        write_file(root, "b.txt", "b");

        let index = scan_workspace_with_limits(
            root,
            ScanLimits {
                max_files: 2,
                max_dirs: MAX_SCAN_DIRS,
                max_depth: MAX_SCAN_DEPTH,
            },
        )
        .unwrap();

        assert!(!index.truncated);
        assert_eq!(relative_files(&index), vec!["a.txt", "b.txt"]);
    }

    #[test]
    fn scan_with_dir_limit_lists_but_does_not_scan_extra_dirs() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "sub1/f1.txt", "1");
        write_file(root, "sub2/f2.txt", "2");
        write_file(root, "sub3/f3.txt", "3");

        let index = scan_workspace_with_limits(
            root,
            ScanLimits {
                max_files: MAX_SCAN_FILES,
                max_dirs: 2,
                max_depth: MAX_SCAN_DEPTH,
            },
        )
        .unwrap();

        assert!(index.truncated);
        let canonical = fs::canonicalize(root).unwrap();
        // Root plus the first subdirectory in sorted order.
        assert_eq!(index.dirs.len(), 2);
        assert_eq!(relative_files(&index), vec!["sub1/f1.txt"]);
        assert_eq!(
            child_names(&index, &canonical),
            vec!["sub1", "sub2", "sub3"]
        );
        assert_eq!(child_names(&index, &canonical.join("sub1")), vec!["f1.txt"]);
        assert!(index.children(&canonical.join("sub2")).is_empty());
        assert!(index.children(&canonical.join("sub3")).is_empty());
    }

    #[test]
    fn scan_with_depth_limit_lists_deep_dirs_without_descending() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "top.txt", "top");
        write_file(root, "sub/mid.txt", "mid");
        write_file(root, "sub/grand/great/deep.txt", "deep");

        let index = scan_workspace_with_limits(
            root,
            ScanLimits {
                max_files: MAX_SCAN_FILES,
                max_dirs: MAX_SCAN_DIRS,
                max_depth: 1,
            },
        )
        .unwrap();

        assert!(index.truncated);
        let canonical = fs::canonicalize(root).unwrap();
        assert_eq!(relative_files(&index), vec!["sub/mid.txt", "top.txt"]);
        assert_eq!(child_names(&index, &canonical), vec!["sub", "top.txt"]);
        assert_eq!(
            child_names(&index, &canonical.join("sub")),
            vec!["grand", "mid.txt"]
        );
        assert!(
            !index
                .dirs
                .contains_key(&canonical.join("sub").join("grand"))
        );
        assert!(
            index
                .children(&canonical.join("sub").join("grand"))
                .is_empty()
        );
    }

    #[test]
    fn scan_skips_symlinks_and_never_follows_them() {
        let dir = test_dir();
        let root = dir.path();
        let outside = test_dir();
        write_file(root, "real.txt", "real");
        write_file(root, "sub/child.txt", "child");
        write_file(outside.path(), "outside.txt", "outside");

        // File symlinks need a privilege that is not always available; directory links
        // fall back to junctions, which never need one.
        let file_link_ok =
            try_symlink_file(&outside.path().join("outside.txt"), &root.join("link.txt"));
        let dir_link_ok = try_dir_link(outside.path(), &root.join("dirlink"));
        if !file_link_ok && !dir_link_ok {
            eprintln!("skipping symlink scan test: cannot create any links here");
            return;
        }

        let index = scan_workspace(root).unwrap();
        assert_eq!(relative_files(&index), vec!["real.txt", "sub/child.txt"]);
        assert_eq!(child_names(&index, &index.root), vec!["sub", "real.txt"]);
        assert!(!index.truncated);
        if file_link_ok {
            assert!(
                index
                    .files
                    .iter()
                    .all(|path| path.file_name().unwrap() != "link.txt")
            );
        }
        if dir_link_ok {
            // The linked directory is neither listed nor descended into.
            assert!(!index.dirs.contains_key(&index.root.join("dirlink")));
            assert!(
                index
                    .children(&index.root)
                    .iter()
                    .all(|entry| entry.name != "dirlink")
            );
            assert!(index.files.iter().all(|p| !p.ends_with("outside.txt")));
        }
    }

    #[test]
    fn spawn_scan_delivers_the_same_index() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "a.txt", "a");
        write_file(root, "sub/b.txt", "b");

        let direct = scan_workspace(root).unwrap();
        let received = spawn_scan(root).recv().unwrap().unwrap();

        assert_eq!(received.root, direct.root);
        assert_eq!(received.root_name, direct.root_name);
        assert_eq!(received.files, direct.files);
        assert_eq!(received.truncated, direct.truncated);
        assert_eq!(received.dirs.len(), direct.dirs.len());
        for (path, entries) in &direct.dirs {
            assert_eq!(received.children(path), entries.as_slice());
        }
    }

    #[test]
    fn spawn_scan_reports_errors_through_the_channel() {
        let dir = test_dir();
        let missing = dir.path().join("missing");
        let result = spawn_scan(&missing).recv().unwrap();
        assert!(matches!(result, Err(WorkspaceError::NotFound(_))));
    }

    #[test]
    fn relative_uses_forward_slashes_and_lossy_decoding() {
        let root = PathBuf::from("C:\\proj");
        let index = WorkspaceIndex {
            root: root.clone(),
            root_name: "proj".to_string(),
            dirs: BTreeMap::new(),
            files: Vec::new(),
            truncated: false,
        };

        assert_eq!(index.relative(&root), "");
        assert_eq!(
            index.relative(&root.join("src").join("main.rs")),
            "src/main.rs"
        );
        assert_eq!(
            index.relative(&root.join("sub").join("nested")),
            "sub/nested"
        );
        // Paths outside the root are returned lossily with forward slashes.
        assert_eq!(
            index.relative(Path::new("C:\\elsewhere\\file.txt")),
            "C:/elsewhere/file.txt"
        );

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            // Unpaired surrogate: valid in an NTFS name, not valid Unicode.
            let weird = OsString::from_wide(&[0x0061, 0xD800, 0x0062]);
            assert_eq!(index.relative(&root.join(&weird)), "a\u{FFFD}b");
        }
    }

    // ----- fuzzy_match ------------------------------------------------------

    #[test]
    fn fuzzy_ranks_filename_matches_above_mid_word_matches() {
        let main = fuzzy_match("main", "src/main.rs").unwrap();
        let domain = fuzzy_match("main", "src/domain.rs").unwrap();

        assert!(
            main.score > domain.score,
            "main={} domain={}",
            main.score,
            domain.score
        );
        assert_eq!(main.indices, vec![4, 5, 6, 7]);
        assert_eq!(domain.indices, vec![6, 7, 8, 9]);
        // Both are contiguous, so the boundary + file-name bonuses decide.
        assert!(fuzzy_match("main", "main.rs").unwrap().score > main.score);
    }

    #[test]
    fn fuzzy_is_case_insensitive() {
        let upper = fuzzy_match("MAIN", "src/Main.rs").unwrap();
        let lower = fuzzy_match("main", "src/Main.rs").unwrap();
        assert_eq!(upper.score, lower.score);
        assert_eq!(upper.indices, vec![4, 5, 6, 7]);
        assert_eq!(
            fuzzy_match("MaIn", "src/main.rs").unwrap().indices,
            vec![4, 5, 6, 7]
        );
        // ASCII case folding never shifts byte offsets.
        assert_eq!(
            fuzzy_match("SRC", "src/main.rs").unwrap().indices,
            vec![0, 1, 2]
        );
    }

    #[test]
    fn fuzzy_handles_unicode_and_byte_offsets() {
        // 'é' is two bytes in UTF-8; the index must be a byte offset into `target`.
        let accented = fuzzy_match("café", "src/café.rs").unwrap();
        assert_eq!(accented.indices, vec![4, 5, 6, 7]);
        assert_eq!(&"src/café.rs"[7..9], "é");

        // Unicode case-insensitivity, including a match that starts after a multi-byte char.
        let upper = fuzzy_match("CAFÉ", "src/café.rs").unwrap();
        assert_eq!(upper.indices, vec![4, 5, 6, 7]);
        // "src/Дом.rs": each Cyrillic letter is two UTF-8 bytes (offsets 4, 6, 8).
        let cyrillic = fuzzy_match("ДОМ", "src/Дом.rs").unwrap();
        assert_eq!(cyrillic.indices, vec![4, 6, 8]);

        // A query that starts with a multi-byte char: offsets stay byte based.
        let starts_accented = fuzzy_match("é", "Éclair").unwrap();
        assert_eq!(starts_accented.indices, vec![0]);
    }

    #[test]
    fn fuzzy_rejects_empty_or_unmatched_queries() {
        assert_eq!(fuzzy_match("", "src/main.rs"), None);
        assert_eq!(fuzzy_match("", ""), None);
        assert_eq!(fuzzy_match("main", ""), None);
        assert_eq!(fuzzy_match("xyz", "src/main.rs"), None);
        // Order matters: every query char must appear after the previous one.
        assert_eq!(fuzzy_match("niam", "main.rs"), None);
        assert_eq!(fuzzy_match("mainx", "main.rs"), None);
    }

    #[test]
    fn fuzzy_matches_path_queries_and_gaps() {
        let path = fuzzy_match("src/main", "src/main.rs").unwrap();
        assert_eq!(path.indices, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(fuzzy_match("src/main", "domain.rs").is_none());

        // A query may skip the separator entirely.
        let gapped = fuzzy_match("srcmain", "src/main.rs").unwrap();
        assert_eq!(gapped.indices, vec![0, 1, 2, 4, 5, 6, 7]);
        assert!(
            gapped.score < path.score,
            "gapped={} path={}",
            gapped.score,
            path.score
        );

        // A '/' in the query consumes a '\' separator in the target, too.
        let backslash = fuzzy_match("src/main", "src\\main.rs").unwrap();
        assert_eq!(backslash.indices, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(fuzzy_match("src/main", "srcxmain.rs").is_none());

        // Contiguous runs beat scattered matches of the same query.
        let contiguous = fuzzy_match("abc", "abc_x").unwrap();
        let scattered = fuzzy_match("abc", "a_b_c_x").unwrap();
        assert!(contiguous.score > scattered.score);
        assert_eq!(contiguous.indices, vec![0, 1, 2]);
        assert_eq!(scattered.indices, vec![0, 2, 4]);

        // Every query char is highlighted exactly once, in ascending byte order.
        for (query, target) in [
            ("main", "src/main.rs"),
            ("srs", "src/main.rs"),
            ("ws", "workspace.rs"),
            ("mv", "MainView.ts"),
            ("srcmain", "src/main.rs"),
        ] {
            let matched = fuzzy_match(query, target).unwrap();
            assert_eq!(
                matched.indices.len(),
                query.chars().count(),
                "{query} in {target}"
            );
            assert!(
                matched.indices.windows(2).all(|w| w[0] < w[1]),
                "{query} in {target}"
            );
            for (query_char, &offset) in query.chars().zip(matched.indices.iter()) {
                let target_char = target[offset..].chars().next().unwrap();
                assert!(fuzzy_char_matches(query_char, target_char));
            }
        }
    }

    #[test]
    fn fuzzy_backward_pass_prefers_later_contiguous_runs() {
        // The greedy match would pick m@0, a@2, i@4, n@6; the tightened match is the
        // trailing contiguous "main".
        let matched = fuzzy_match("main", "m_a_i_n_main").unwrap();
        assert_eq!(matched.indices, vec![8, 9, 10, 11]);

        // CamelCase humps count as boundaries: "mv" matches M and V.
        let camel = fuzzy_match("mv", "MainView.ts").unwrap();
        assert_eq!(camel.indices, vec![0, 4]);
    }

    // ----- search_workspace -------------------------------------------------

    #[test]
    fn search_literal_is_case_insensitive_by_default() {
        let dir = test_dir();
        write_file(dir.path(), "Case.txt", "Hello\nhello\nHELLO\n");
        let index = scan_workspace(dir.path()).unwrap();

        let insensitive = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
        assert_eq!(insensitive.files_searched, 1);
        assert!(!insensitive.truncated);
        assert_eq!(
            insensitive
                .hits
                .iter()
                .map(|hit| hit.line)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        for hit in &insensitive.hits {
            assert_eq!(hit.column, 0);
            assert_eq!(hit.start, 0);
            assert_eq!(hit.end, 5);
            assert_eq!(hit.line_text.chars().count(), 5);
            assert_eq!(hit.path, index.files[0]);
        }

        let sensitive = search_workspace(
            &index,
            "hello",
            &SearchOptions {
                case_sensitive: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(sensitive.hits.len(), 1);
        assert_eq!(sensitive.hits[0].line, 1);
        assert_eq!(sensitive.hits[0].line_text, "hello");

        let upper = search_workspace(
            &index,
            "HELLO",
            &SearchOptions {
                case_sensitive: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(upper.hits.len(), 1);
        assert_eq!(upper.hits[0].line, 2);
        assert_eq!(upper.hits[0].line_text, "HELLO");
    }

    #[test]
    fn search_literal_escapes_regex_metacharacters() {
        let dir = test_dir();
        write_file(
            dir.path(),
            "literal.txt",
            "abc\na.c\nabc123\ncall (foo) now\n",
        );
        let index = scan_workspace(dir.path()).unwrap();

        // Literal: "a.c" only matches the line that really contains "a.c".
        let literal = search_workspace(&index, "a.c", &SearchOptions::default()).unwrap();
        assert_eq!(literal.hits.len(), 1);
        assert_eq!(literal.hits[0].line, 1);
        assert_eq!(literal.hits[0].line_text, "a.c");
        assert_eq!(literal.hits[0].start, 0);
        assert_eq!(literal.hits[0].end, 3);

        // Literal parentheses are not a regex group and never an InvalidPattern.
        let parens = search_workspace(&index, "(foo)", &SearchOptions::default()).unwrap();
        assert_eq!(parens.hits.len(), 1);
        assert_eq!(parens.hits[0].line, 3);
        assert_eq!(parens.hits[0].column, 5);
        assert_eq!(parens.hits[0].start, 5);
        assert_eq!(parens.hits[0].end, 10);
        assert_eq!(parens.hits[0].line_text, "call (foo) now");

        // The same query as a regex matches every line with a single char between a and c.
        let regex = search_workspace(
            &index,
            "a.c",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            regex.hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn search_regex_mode_and_invalid_patterns() {
        let dir = test_dir();
        write_file(dir.path(), "regex.txt", "alpha\nbeta\nGAMMA\n");
        let index = scan_workspace(dir.path()).unwrap();

        // Anchors apply per line; case_sensitive keeps GAMMA out.
        let anchored = search_workspace(
            &index,
            "^[a-z]+a$",
            &SearchOptions {
                case_sensitive: true,
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            anchored.hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(anchored.hits[0].line_text, "alpha");
        assert_eq!(anchored.hits[0].start, 0);
        assert_eq!(anchored.hits[0].end, 5);
        assert_eq!(anchored.hits[1].line_text, "beta");
        assert_eq!(anchored.hits[1].end, 4);

        // Regex mode is case-insensitive unless asked otherwise.
        let insensitive = search_workspace(
            &index,
            "gamma",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(insensitive.hits.len(), 1);
        assert_eq!(insensitive.hits[0].line, 2);
        assert_eq!(insensitive.hits[0].end, 5);

        // An invalid pattern is reported clearly and does not touch the filesystem.
        let err = search_workspace(
            &index,
            "(",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap_err();
        match &err {
            SearchError::InvalidPattern(message) => {
                assert!(message.contains("`(`"), "message: {message}");
                assert!(
                    message.contains("not a valid regular expression"),
                    "message: {message}"
                );
            }
            other => panic!("expected InvalidPattern, got {other:?}"),
        }
        assert!(err.to_string().starts_with("invalid search pattern: "));

        // The same query in literal mode is fine.
        assert!(
            search_workspace(&index, "(", &SearchOptions::default())
                .unwrap()
                .hits
                .is_empty()
        );
    }

    #[test]
    fn search_reports_every_non_overlapping_match_on_a_line() {
        let dir = test_dir();
        write_file(dir.path(), "multi.txt", "hello hello hello\n");
        let index = scan_workspace(dir.path()).unwrap();

        let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
        assert_eq!(result.hits.len(), 3);
        assert!(!result.truncated);
        assert_eq!(result.files_searched, 1);

        let columns: Vec<usize> = result.hits.iter().map(|hit| hit.column).collect();
        let starts: Vec<usize> = result.hits.iter().map(|hit| hit.start).collect();
        let ends: Vec<usize> = result.hits.iter().map(|hit| hit.end).collect();
        assert_eq!(columns, vec![0, 6, 12]);
        assert_eq!(starts, vec![0, 6, 12]);
        assert_eq!(ends, vec![5, 11, 17]);
        for hit in &result.hits {
            assert_eq!(hit.line, 0);
            assert_eq!(hit.line_text, "hello hello hello");
            assert_eq!(hit.path, index.files[0]);
        }

        // Regex find_iter is non-overlapping: "aa" in "aaaa" yields two matches.
        write_file(dir.path(), "repeat.txt", "aaaa\n");
        let index = scan_workspace(dir.path()).unwrap();
        let repeated = search_workspace(
            &index,
            "aa",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        let columns: Vec<usize> = repeated
            .hits
            .iter()
            .filter(|hit| hit.path.ends_with("repeat.txt"))
            .map(|hit| hit.column)
            .collect();
        assert_eq!(columns, vec![0, 2]);
    }

    #[test]
    fn search_strips_line_terminators() {
        let dir = test_dir();
        write_file(
            dir.path(),
            "crlf.txt",
            "first hello\r\nsecond hello\r\nthird\r\n",
        );
        let index = scan_workspace(dir.path()).unwrap();

        let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
        assert_eq!(result.hits.len(), 2);
        assert_eq!(result.hits[0].line, 0);
        assert_eq!(result.hits[0].line_text, "first hello");
        assert_eq!(result.hits[0].column, 6);
        assert_eq!(result.hits[0].start, 6);
        assert_eq!(result.hits[0].end, 11);
        assert_eq!(result.hits[1].line, 1);
        assert_eq!(result.hits[1].line_text, "second hello");
        for hit in &result.hits {
            assert!(!hit.line_text.contains('\r'));
            assert!(!hit.line_text.contains('\n'));
        }
    }

    #[test]
    fn search_excerpt_window_keeps_context_and_clamps_to_the_line() {
        let dir = test_dir();
        let line0 = format!("{}NEEDLE{}", "a".repeat(300), "b".repeat(200));
        let line1 = String::from("short NEEDLE line");
        let line2 = format!("{}NEEDLE", "c".repeat(400));
        write_file(
            dir.path(),
            "long.txt",
            &format!("{line0}\n{line1}\n{line2}\n"),
        );
        let index = scan_workspace(dir.path()).unwrap();

        let result = search_workspace(&index, "NEEDLE", &SearchOptions::default()).unwrap();
        assert_eq!(result.hits.len(), 3);

        // Match in the middle of a long line: 60 chars of lead, 240-char window.
        let mid = &result.hits[0];
        assert_eq!(mid.line, 0);
        assert_eq!(mid.column, 300);
        assert_eq!(mid.line_text.chars().count(), 240);
        let expected_start = 300 - 60;
        let expected_window: String = line0
            .chars()
            .skip(expected_start)
            .take(240)
            .collect::<String>();
        assert_eq!(mid.line_text, expected_window);
        assert_eq!(mid.start, 60);
        assert_eq!(mid.end, 66);
        assert!(mid.line_text[mid.start..mid.end].eq("NEEDLE"));
        assert_eq!(mid.column, expected_start + mid.start);

        // Short line: the excerpt is the whole line, offsets equal full-line offsets.
        let short = &result.hits[1];
        assert_eq!(short.line, 1);
        assert_eq!(short.column, 6);
        assert_eq!(short.line_text, "short NEEDLE line");
        assert_eq!(short.start, 6);
        assert_eq!(short.end, 12);
        assert_eq!(short.end, short.start + 6);

        // Match near the end of a long line: the window shrinks so it never runs past it.
        let tail = &result.hits[2];
        assert_eq!(tail.line, 2);
        assert_eq!(tail.column, 400);
        let expected_tail: String = format!("{}NEEDLE", "c".repeat(60));
        assert_eq!(tail.line_text, expected_tail);
        assert_eq!(tail.line_text.chars().count(), 66);
        assert!(tail.line_text.chars().count() <= 240);
        assert_eq!(tail.start, 60);
        assert_eq!(tail.end, 66);
        assert_eq!(tail.column, 400);

        // The raw excerpt rule: starts 60 chars before the match, max 240 chars, clamped to the line.
        let chars: Vec<char> = line0.chars().collect();
        assert_eq!(make_excerpt(&chars, 300, 306).1, 60);
        assert_eq!(make_excerpt(&chars, 300, 306).2, 66);
        let chars: Vec<char> = line2.chars().collect();
        let (excerpt, start, end) = make_excerpt(&chars, 400, 406);
        assert_eq!((excerpt.chars().count(), start, end), (66, 60, 66));
    }

    #[test]
    fn search_respects_max_results_and_sets_truncated() {
        let dir = test_dir();
        write_file(dir.path(), "many.txt", "he he he he he\n");
        let index = scan_workspace(dir.path()).unwrap();

        let two = search_workspace(
            &index,
            "he",
            &SearchOptions {
                max_results: 2,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(two.hits.len(), 2);
        assert!(two.truncated);
        assert_eq!(two.files_searched, 1);
        assert_eq!(
            two.hits.iter().map(|hit| hit.column).collect::<Vec<_>>(),
            vec![0, 3]
        );

        // Exactly as many matches as allowed: everything was found, not truncated.
        let five = search_workspace(
            &index,
            "he",
            &SearchOptions {
                max_results: 5,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(five.hits.len(), 5);
        assert!(!five.truncated);
        assert_eq!(five.files_searched, 1);

        // max_results is clamped to at least 1.
        let zero = search_workspace(
            &index,
            "he",
            &SearchOptions {
                max_results: 0,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(zero.hits.len(), 1);
        assert!(zero.truncated);
        assert_eq!(zero.hits[0].column, 0);

        // The default limit is 500.
        assert_eq!(SearchOptions::default().max_results, 500);
        assert!(!SearchOptions::default().case_sensitive);
        assert!(!SearchOptions::default().use_regex);
    }

    #[test]
    fn search_truncation_stops_across_files_in_index_order() {
        let dir = test_dir();
        write_file(dir.path(), "a.txt", "needle\n");
        write_file(dir.path(), "b.txt", "needle\n");
        write_file(dir.path(), "c.txt", "needle\n");
        let index = scan_workspace(dir.path()).unwrap();

        let result = search_workspace(
            &index,
            "needle",
            &SearchOptions {
                max_results: 2,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(result.hits.len(), 2);
        assert!(result.truncated);
        // The third file had to be read to discover that more matches existed.
        assert_eq!(result.files_searched, 3);
        let names: Vec<String> = result
            .hits
            .iter()
            .map(|hit| hit.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.txt", "b.txt"]);

        // With room for all three matches nothing is truncated.
        let all = search_workspace(
            &index,
            "needle",
            &SearchOptions {
                max_results: 3,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(all.hits.len(), 3);
        assert!(!all.truncated);
        assert_eq!(all.files_searched, 3);
    }

    #[test]
    fn search_skips_binary_large_and_invalid_utf8_files() {
        let dir = test_dir();
        let root = dir.path();
        write_file(
            root,
            "src/main.rs",
            "fn main() {\n    println!(\"hello world\");\n}\n",
        );
        write_file(root, "src/lib.rs", "pub fn hello() {}\n");
        // NUL byte in the first 8 KiB: binary.
        fs::write(root.join("binary.bin"), b"hello\0world").unwrap();
        // Not valid UTF-8.
        fs::write(
            root.join("invalid.txt"),
            [0x66u8, 0x6f, 0xff, 0xfe, b'h', b'e', b'l', b'l', b'o'],
        )
        .unwrap();
        // Larger than 8 MiB, even though the match is at the very beginning.
        let mut big = vec![b'a'; 8 * 1024 * 1024 + 1];
        big[..5].copy_from_slice(b"hello");
        fs::write(root.join("big.txt"), &big).unwrap();
        let index = scan_workspace(root).unwrap();
        assert_eq!(index.file_count(), 5);

        let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
        assert_eq!(result.files_searched, 2);
        assert!(!result.truncated);
        let paths: Vec<String> = result
            .hits
            .iter()
            .map(|hit| index.relative(&hit.path))
            .collect();
        assert_eq!(paths, vec!["src/lib.rs", "src/main.rs"]);

        let lib_hit = &result.hits[0];
        assert_eq!(lib_hit.line, 0);
        assert_eq!(lib_hit.column, 7);
        assert_eq!(lib_hit.line_text, "pub fn hello() {}");
        assert_eq!(lib_hit.start, 7);
        assert_eq!(lib_hit.end, 12);

        let main_hit = &result.hits[1];
        assert_eq!(main_hit.line, 1);
        assert_eq!(main_hit.column, 14);
        assert_eq!(main_hit.line_text, "    println!(\"hello world\");");
        assert_eq!(main_hit.start, 14);
        assert_eq!(main_hit.end, 19);
    }

    #[test]
    fn search_binary_sniff_covers_exactly_the_first_8_kib() {
        let dir = test_dir();
        let root = dir.path();
        // NUL at byte index 8191: inside the first 8 KiB -> binary.
        let mut inside = String::from("hello");
        inside.push_str(&"a".repeat(8186));
        inside.push('\0');
        assert_eq!(inside.find('\0'), Some(8191));
        fs::write(root.join("inside.txt"), &inside).unwrap();
        // NUL at byte index 8192: just past the sniff window -> searched.
        let mut outside = String::from("hello");
        outside.push_str(&"a".repeat(8187));
        outside.push('\0');
        assert_eq!(outside.find('\0'), Some(8192));
        fs::write(root.join("outside.txt"), &outside).unwrap();

        let index = scan_workspace(root).unwrap();
        let result = search_workspace(&index, "hello", &SearchOptions::default()).unwrap();
        assert_eq!(result.files_searched, 1);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(
            result.hits[0].path.file_name().unwrap().to_string_lossy(),
            "outside.txt"
        );
        assert_eq!(result.hits[0].column, 0);
    }

    #[test]
    fn search_counts_files_read_and_handles_empty_query_and_missing_files() {
        let dir = test_dir();
        write_file(dir.path(), "one.txt", "alpha\n");
        write_file(dir.path(), "two.txt", "beta\n");
        let index = scan_workspace(dir.path()).unwrap();

        // No matches, but both text files were read and searched.
        let none = search_workspace(&index, "zzz", &SearchOptions::default()).unwrap();
        assert!(none.hits.is_empty());
        assert_eq!(none.files_searched, 2);
        assert!(!none.truncated);

        // Empty query: empty result, nothing read, even with an invalid-regex-looking mode.
        let empty = search_workspace(
            &index,
            "",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert!(empty.hits.is_empty());
        assert_eq!(empty.files_searched, 0);
        assert!(!empty.truncated);

        // Per-file read errors (here: a vanished file) are skipped, not fatal.
        let stale = WorkspaceIndex {
            root: dir.path().to_path_buf(),
            root_name: "stale".to_string(),
            dirs: BTreeMap::new(),
            files: vec![
                dir.path().join("gone.txt"),
                dir.path().join("one.txt"),
                dir.path().join("two.txt"),
            ],
            truncated: false,
        };
        let recovered = search_workspace(&stale, "alpha", &SearchOptions::default()).unwrap();
        assert_eq!(recovered.files_searched, 2);
        assert_eq!(recovered.hits.len(), 1);
        assert_eq!(recovered.hits[0].line_text, "alpha");
    }

    // ----- safe_join --------------------------------------------------------

    #[test]
    fn safe_join_accepts_nested_and_curdir_components() {
        let root = Path::new("C:\\proj");
        assert_eq!(
            safe_join(root, Path::new("a/b/c")).unwrap(),
            PathBuf::from("C:\\proj\\a\\b\\c")
        );
        assert_eq!(
            safe_join(root, Path::new("a")).unwrap(),
            PathBuf::from("C:\\proj\\a")
        );
        // `.` resolves to the root itself; `./a/./b` collapses to `a/b`.
        assert_eq!(
            safe_join(root, Path::new(".")).unwrap(),
            PathBuf::from("C:\\proj")
        );
        assert_eq!(
            safe_join(root, Path::new("./a/./b")).unwrap(),
            PathBuf::from("C:\\proj\\a\\b")
        );
        assert_eq!(
            safe_join(root, Path::new("src\\main.rs")).unwrap(),
            PathBuf::from("C:\\proj\\src\\main.rs")
        );
    }

    #[test]
    fn safe_join_rejects_traversal_absolute_and_empty_paths() {
        let root = Path::new("C:\\proj");
        for bad in [
            "",
            "..",
            "../escape",
            "a/../../b",
            "a/../b",
            "a/..",
            "/absolute",
            "/",
            "//server/share/file",
        ] {
            let result = safe_join(root, Path::new(bad));
            assert!(
                matches!(result, Err(WorkspaceError::InvalidPath { .. })),
                "expected InvalidPath for {bad:?}, got {result:?}"
            );
        }

        #[cfg(windows)]
        {
            for bad in [
                "C:\\Windows\\System32",
                "C:/Windows",
                "C:relative",
                "\\\\?\\C:\\x",
                "\\rooted",
            ] {
                let result = safe_join(root, Path::new(bad));
                assert!(
                    matches!(result, Err(WorkspaceError::InvalidPath { .. })),
                    "expected InvalidPath for {bad:?}, got {result:?}"
                );
            }
        }

        // NUL characters cannot be smuggled through a normal component.
        assert!(matches!(
            safe_join(root, Path::new("bad\0name.txt")),
            Err(WorkspaceError::InvalidPath { .. })
        ));
    }

    // ----- create_file / create_dir ----------------------------------------

    #[test]
    fn create_file_succeeds_and_reports_rich_errors() {
        let dir = test_dir();
        let root = dir.path();
        let canonical = fs::canonicalize(root).unwrap();
        fs::create_dir(root.join("sub")).unwrap();

        let created = create_file(root, Path::new("hello.txt")).unwrap();
        assert_eq!(created, canonical.join("hello.txt"));
        assert!(created.is_file());
        assert_eq!(fs::read(&created).unwrap().len(), 0);

        let nested = create_file(root, Path::new("sub/nested.txt")).unwrap();
        assert_eq!(nested, canonical.join("sub").join("nested.txt"));
        assert!(nested.is_file());

        // CurDir components are allowed.
        let dotted = create_file(root, Path::new("./sub/./dotted.txt")).unwrap();
        assert_eq!(dotted, canonical.join("sub").join("dotted.txt"));
        assert!(dotted.is_file());

        // Already exists (file or directory).
        assert!(matches!(
            create_file(root, Path::new("hello.txt")),
            Err(WorkspaceError::AlreadyExists(path)) if path == canonical.join("hello.txt")
        ));
        assert!(matches!(
            create_file(root, Path::new("sub")),
            Err(WorkspaceError::AlreadyExists(_))
        ));

        // Missing parent.
        let err = create_file(root, Path::new("missing/child.txt")).unwrap_err();
        assert!(
            matches!(&err, WorkspaceError::NotFound(path) if path.ends_with("missing")),
            "unexpected: {err:?}"
        );

        // Parent is a regular file.
        let err = create_file(root, Path::new("hello.txt/child.txt")).unwrap_err();
        assert!(
            matches!(&err, WorkspaceError::NotADirectory(path) if path == &canonical.join("hello.txt")),
            "unexpected: {err:?}"
        );

        // Root protection and lexical rejections.
        assert!(matches!(
            create_file(root, Path::new(".")),
            Err(WorkspaceError::ProtectedRoot(_))
        ));
        assert!(matches!(
            create_file(root, Path::new("")),
            Err(WorkspaceError::InvalidPath { .. })
        ));
        assert!(matches!(
            create_file(root, Path::new("../escape.txt")),
            Err(WorkspaceError::InvalidPath { .. })
        ));

        // A missing workspace root is reported as NotFound.
        assert!(matches!(
            create_file(&root.join("no-such-root"), Path::new("a.txt")),
            Err(WorkspaceError::NotFound(_))
        ));
    }

    #[test]
    fn create_dir_succeeds_and_reports_rich_errors() {
        let dir = test_dir();
        let root = dir.path();
        let canonical = fs::canonicalize(root).unwrap();

        let new_dir = create_dir(root, Path::new("newdir")).unwrap();
        assert_eq!(new_dir, canonical.join("newdir"));
        assert!(new_dir.is_dir());

        let child = create_dir(root, Path::new("newdir/child")).unwrap();
        assert_eq!(child, canonical.join("newdir").join("child"));
        assert!(child.is_dir());

        assert!(matches!(
            create_dir(root, Path::new("newdir")),
            Err(WorkspaceError::AlreadyExists(path)) if path == new_dir
        ));
        assert!(matches!(
            create_dir(root, Path::new("missing/child")),
            Err(WorkspaceError::NotFound(_))
        ));
        assert!(matches!(
            create_dir(root, Path::new(".")),
            Err(WorkspaceError::ProtectedRoot(_))
        ));
        assert!(matches!(
            create_dir(root, Path::new("a/../b")),
            Err(WorkspaceError::InvalidPath { .. })
        ));

        // Creating over an existing file is an AlreadyExists, not an overwrite.
        fs::write(root.join("file.txt"), "x").unwrap();
        assert!(matches!(
            create_dir(root, Path::new("file.txt")),
            Err(WorkspaceError::AlreadyExists(_))
        ));
        assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), "x");

        // Parent is a file.
        assert!(matches!(
            create_dir(root, Path::new("file.txt/child")),
            Err(WorkspaceError::NotADirectory(_))
        ));
    }

    #[test]
    fn create_refuses_symlinked_parent_outside_workspace() {
        let workspace = test_dir();
        let outside = test_dir();
        let root = workspace.path();
        if !try_dir_link(outside.path(), &root.join("escape")) {
            eprintln!("skipping linked-parent create test: cannot create directory links");
            return;
        }

        let err = create_file(root, Path::new("escape/evil.txt")).unwrap_err();
        assert!(
            matches!(err, WorkspaceError::OutsideWorkspace(_)),
            "unexpected: {err:?}"
        );
        assert!(!outside.path().join("evil.txt").exists());

        let err = create_dir(root, Path::new("escape/evil_dir")).unwrap_err();
        assert!(
            matches!(err, WorkspaceError::OutsideWorkspace(_)),
            "unexpected: {err:?}"
        );
        assert!(!outside.path().join("evil_dir").exists());
    }

    // ----- rename_path ------------------------------------------------------

    #[test]
    fn rename_path_succeeds_for_files_and_directories() {
        let dir = test_dir();
        let root = dir.path();
        let canonical = fs::canonicalize(root).unwrap();
        fs::write(root.join("old.txt"), "hello").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("child.txt"), "child").unwrap();
        fs::create_dir_all(root.join("dir1")).unwrap();

        let renamed = rename_path(root, Path::new("old.txt"), "new.txt").unwrap();
        assert_eq!(renamed, canonical.join("new.txt"));
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "hello");
        assert!(fs::symlink_metadata(root.join("old.txt")).is_err());

        let nested = rename_path(root, Path::new("sub/child.txt"), "renamed.txt").unwrap();
        assert_eq!(nested, canonical.join("sub").join("renamed.txt"));
        assert!(nested.is_file());
        assert!(fs::symlink_metadata(root.join("sub").join("child.txt")).is_err());

        let renamed_dir = rename_path(root, Path::new("dir1"), "dir2").unwrap();
        assert_eq!(renamed_dir, canonical.join("dir2"));
        assert!(renamed_dir.is_dir());
        assert!(fs::symlink_metadata(root.join("dir1")).is_err());

        // Renaming to the identical name is a clean no-op.
        let same = rename_path(root, Path::new("new.txt"), "new.txt").unwrap();
        assert_eq!(same, renamed);
        assert!(root.join("new.txt").exists());
    }

    #[test]
    fn rename_path_reports_errors_and_rejects_bad_names() {
        let dir = test_dir();
        let root = dir.path();
        fs::write(root.join("source.txt"), "source").unwrap();
        fs::write(root.join("taken.txt"), "taken").unwrap();

        // Destination exists (file or directory).
        assert!(matches!(
            rename_path(root, Path::new("source.txt"), "taken.txt"),
            Err(WorkspaceError::AlreadyExists(_))
        ));
        fs::create_dir(root.join("filled")).unwrap();
        assert!(matches!(
            rename_path(root, Path::new("source.txt"), "filled"),
            Err(WorkspaceError::AlreadyExists(_))
        ));

        // Source missing, or its parent missing.
        assert!(matches!(
            rename_path(root, Path::new("missing.txt"), "other.txt"),
            Err(WorkspaceError::NotFound(_))
        ));
        assert!(matches!(
            rename_path(root, Path::new("missing/child.txt"), "other.txt"),
            Err(WorkspaceError::NotFound(_))
        ));

        // Root protection and lexical rejections for the source.
        assert!(matches!(
            rename_path(root, Path::new("."), "x.txt"),
            Err(WorkspaceError::ProtectedRoot(_))
        ));
        assert!(matches!(
            rename_path(root, Path::new("../source.txt"), "x.txt"),
            Err(WorkspaceError::InvalidPath { .. })
        ));

        // The replacement name must be a single normal file name.
        for bad in [
            "",
            ".",
            "..",
            "sub/other.txt",
            "sub\\other.txt",
            "a/../b",
            "nested/name",
            "C:\\evil.txt",
            "nul\0name",
            "../escape.txt",
        ] {
            let result = rename_path(root, Path::new("source.txt"), bad);
            assert!(
                matches!(result, Err(WorkspaceError::InvalidPath { .. })),
                "new name {bad:?} should be rejected, got {result:?}"
            );
        }
        #[cfg(windows)]
        assert!(matches!(
            rename_path(root, Path::new("source.txt"), "C:evil.txt"),
            Err(WorkspaceError::InvalidPath { .. })
        ));

        // Nothing was renamed or lost along the way.
        assert_eq!(
            fs::read_to_string(root.join("source.txt")).unwrap(),
            "source"
        );
        assert_eq!(fs::read_to_string(root.join("taken.txt")).unwrap(), "taken");
        assert!(!root.join("other.txt").exists());
    }

    // ----- delete_path ------------------------------------------------------

    #[test]
    fn delete_path_removes_files_and_directory_trees() {
        let dir = test_dir();
        let root = dir.path();
        fs::write(root.join("file.txt"), "x").unwrap();
        write_file(root, "tree/a.txt", "a");
        write_file(root, "tree/nested/b.txt", "b");
        write_file(root, "tree/nested/deeper/c.txt", "c");

        delete_path(root, Path::new("file.txt")).unwrap();
        assert!(fs::symlink_metadata(root.join("file.txt")).is_err());

        delete_path(root, Path::new("tree")).unwrap();
        assert!(fs::symlink_metadata(root.join("tree")).is_err());

        // Deleting again reports NotFound.
        assert!(matches!(
            delete_path(root, Path::new("file.txt")),
            Err(WorkspaceError::NotFound(_))
        ));
        assert!(matches!(
            delete_path(root, Path::new("tree")),
            Err(WorkspaceError::NotFound(_))
        ));
    }

    #[test]
    fn delete_path_protects_root_and_rejects_traversal() {
        let dir = test_dir();
        let root = dir.path();
        write_file(root, "keep/file.txt", "keep");
        fs::write(root.join("plain.txt"), "plain").unwrap();

        assert!(matches!(
            delete_path(root, Path::new(".")),
            Err(WorkspaceError::ProtectedRoot(_))
        ));
        for bad in [
            "",
            "..",
            "../outside.txt",
            "keep/../../outside.txt",
            "/absolute",
        ] {
            assert!(
                matches!(
                    delete_path(root, Path::new(bad)),
                    Err(WorkspaceError::InvalidPath { .. })
                ),
                "expected InvalidPath for {bad:?}"
            );
        }

        // A missing target (including one whose parent is missing) is NotFound.
        assert!(matches!(
            delete_path(root, Path::new("missing.txt")),
            Err(WorkspaceError::NotFound(_))
        ));
        assert!(matches!(
            delete_path(root, Path::new("missing/child.txt")),
            Err(WorkspaceError::NotFound(_))
        ));

        // A regular file in the middle of the path means the target cannot exist.
        assert!(matches!(
            delete_path(root, Path::new("plain.txt/child.txt")),
            Err(WorkspaceError::NotFound(_))
        ));

        // Nothing was removed.
        assert!(root.join("plain.txt").is_file());
        assert!(root.join("keep").join("file.txt").is_file());
        assert!(root.is_dir());
    }

    #[test]
    fn delete_path_unlinks_symlinks_without_touching_targets() {
        let workspace = test_dir();
        let outside = test_dir();
        let root = workspace.path();
        fs::write(outside.path().join("target.txt"), "target").unwrap();
        write_file(outside.path(), "dir/deep.txt", "deep");

        // File symlinks need a privilege that is not always available; directory links
        // fall back to junctions, which never need one.
        let file_link_ok = try_symlink_file(
            &outside.path().join("target.txt"),
            &root.join("file_link.txt"),
        );
        let dir_link_ok = try_dir_link(&outside.path().join("dir"), &root.join("dir_link"));
        if !file_link_ok && !dir_link_ok {
            eprintln!("skipping link delete test: cannot create any links here");
            return;
        }

        if file_link_ok {
            delete_path(root, Path::new("file_link.txt")).unwrap();
            assert!(fs::symlink_metadata(root.join("file_link.txt")).is_err());
            assert_eq!(
                fs::read_to_string(outside.path().join("target.txt")).unwrap(),
                "target"
            );
        }
        if !dir_link_ok {
            eprintln!("skipping directory link assertions: cannot create directory links");
            return;
        }

        // Deleting through a symlinked parent must not escape the workspace.
        let err = delete_path(root, Path::new("dir_link/deep.txt")).unwrap_err();
        assert!(
            matches!(err, WorkspaceError::OutsideWorkspace(_)),
            "unexpected: {err:?}"
        );
        assert!(outside.path().join("dir").join("deep.txt").is_file());

        // Deleting the link itself removes only the link.
        delete_path(root, Path::new("dir_link")).unwrap();
        assert!(fs::symlink_metadata(root.join("dir_link")).is_err());
        assert!(outside.path().join("dir").join("deep.txt").is_file());
    }

    // ----- error messages ---------------------------------------------------

    #[test]
    fn error_messages_are_descriptive() {
        let io_error = WorkspaceError::Io {
            action: "read directory",
            path: PathBuf::from("C:\\x"),
            source: io::Error::new(io::ErrorKind::PermissionDenied, "access denied"),
        };
        assert_eq!(
            io_error.to_string(),
            "failed to read directory `C:\\x`: access denied"
        );
        assert!(std::error::Error::source(&io_error).is_some());

        assert_eq!(
            WorkspaceError::NotADirectory(PathBuf::from("C:\\a")).to_string(),
            "`C:\\a` is not a directory"
        );
        assert_eq!(
            WorkspaceError::InvalidPath {
                path: PathBuf::from("../x"),
                reason: "`..` components are not allowed".to_string(),
            }
            .to_string(),
            "invalid path `../x`: `..` components are not allowed"
        );
        assert_eq!(
            WorkspaceError::OutsideWorkspace(PathBuf::from("C:\\out")).to_string(),
            "`C:\\out` resolves outside the workspace"
        );
        assert_eq!(
            WorkspaceError::AlreadyExists(PathBuf::from("C:\\a")).to_string(),
            "`C:\\a` already exists"
        );
        assert_eq!(
            WorkspaceError::NotFound(PathBuf::from("C:\\a")).to_string(),
            "`C:\\a` does not exist"
        );
        assert_eq!(
            WorkspaceError::ProtectedRoot(PathBuf::from("C:\\a")).to_string(),
            "refusing to modify the workspace root `C:\\a`"
        );

        let search_invalid = SearchError::InvalidPattern("bad".to_string());
        assert_eq!(search_invalid.to_string(), "invalid search pattern: bad");
        assert!(std::error::Error::source(&search_invalid).is_none());

        let search_io = SearchError::Io {
            path: PathBuf::from("C:\\f"),
            source: io::Error::other("boom"),
        };
        assert_eq!(search_io.to_string(), "failed to read `C:\\f`: boom");
        assert!(std::error::Error::source(&search_io).is_some());
    }

    // ----- replace_workspace ------------------------------------------------

    #[test]
    fn replace_literal_preserves_endings_and_skips_unsaved_files() {
        let dir = test_dir();
        let first = write_file(
            dir.path(),
            "a.txt",
            "Hello world\r\nhello again\r\nnothing here\r\n",
        );
        let second = write_file(dir.path(), "b.txt", "HELLO\n");
        let index = scan_workspace(dir.path()).unwrap();

        let report = replace_workspace(
            &index,
            "hello",
            "$1 world",
            &SearchOptions::default(),
            std::slice::from_ref(&second),
        )
        .unwrap();
        assert_eq!(report.files_scanned, 2);
        assert_eq!(
            report.files_changed,
            vec![fs::canonicalize(&first).unwrap()]
        );
        assert_eq!(report.replacements, 2);
        assert_eq!(report.skipped_unsaved, 1);
        assert!(report.failed.is_empty());
        // Literal mode treats `$1` literally and preserves CRLF endings.
        assert_eq!(
            fs::read_to_string(&first).unwrap(),
            "$1 world world\r\n$1 world again\r\nnothing here\r\n"
        );
        // The unsaved file was left untouched.
        assert_eq!(fs::read_to_string(&second).unwrap(), "HELLO\n");

        // Case-sensitive replacement only touches the exact match.
        let report = replace_workspace(
            &index,
            "HELLO",
            "hi",
            &SearchOptions {
                case_sensitive: true,
                ..SearchOptions::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(
            report.files_changed,
            vec![fs::canonicalize(&second).unwrap()]
        );
        assert_eq!(fs::read_to_string(&second).unwrap(), "hi\n");
    }

    #[test]
    fn replace_regex_expands_captures_per_line() {
        let dir = test_dir();
        let file = write_file(dir.path(), "code.rs", "let width = 10;\nlet height = 20;\n");
        let index = scan_workspace(dir.path()).unwrap();
        let report = replace_workspace(
            &index,
            r"let (\w+) = (\d+);",
            "$1: $2",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(report.replacements, 2);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "width: 10\nheight: 20\n"
        );

        // Anchors apply to lines, matching search semantics.
        let anchored = replace_workspace(
            &index,
            "^width",
            "WIDTH",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(anchored.replacements, 1);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "WIDTH: 10\nheight: 20\n"
        );
    }

    #[test]
    fn replace_handles_binary_files_and_invalid_patterns() {
        let dir = test_dir();
        let binary = dir.path().join("blob.bin");
        fs::write(&binary, b"hello\0hello").unwrap();
        let text = write_file(dir.path(), "notes.txt", "hello\n");
        let index = scan_workspace(dir.path()).unwrap();
        let report =
            replace_workspace(&index, "hello", "bye", &SearchOptions::default(), &[]).unwrap();
        assert_eq!(report.files_changed, vec![fs::canonicalize(&text).unwrap()]);
        assert_eq!(fs::read_to_string(&text).unwrap(), "bye\n");
        assert_eq!(fs::read(binary).unwrap(), b"hello\0hello");

        let error = replace_workspace(
            &index,
            "(",
            "x",
            &SearchOptions {
                use_regex: true,
                ..SearchOptions::default()
            },
            &[],
        )
        .unwrap_err();
        assert!(matches!(error, SearchError::InvalidPattern(_)));
        let empty = replace_workspace(&index, "", "x", &SearchOptions::default(), &[]).unwrap();
        assert!(empty.files_changed.is_empty());
        assert_eq!(empty.replacements, 0);
    }
}
