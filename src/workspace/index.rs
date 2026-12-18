//! Workspace scanning, directory traversal and fuzzy path matching.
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
//!
//! Fuzzy matching for quick-open path queries lives at the bottom of this module: it
//! ranks the same relative path strings the index produces and is a pure function
//! with no filesystem access. It shares the module because both concerns are about
//! turning a workspace tree into user-selectable file paths.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use super::operations::canonicalize_root;
use super::types::{
    FileEntry, FuzzyMatch, ScanLimits, WorkspaceError, WorkspaceIndex, forward_slash_path,
};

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

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

/// Scan a folder tree on the calling thread.
///
/// The root is canonicalized first. Returns [`WorkspaceError::NotFound`] when the
/// root does not exist, [`WorkspaceError::NotADirectory`] when it is not a directory
/// and [`WorkspaceError::Io`] when it cannot be read. Ignored directories/files,
/// symlinks/junctions and special entries are skipped; unreadable subdirectories are
/// skipped silently. The tree is walked iteratively (no recursion), so deeply nested
/// folders cannot overflow the stack.
pub fn scan_workspace(root: &Path) -> Result<WorkspaceIndex, WorkspaceError> {
    scan_workspace_with_limits(root, ScanLimits::DEFAULT)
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

// ---------------------------------------------------------------------------
// Fuzzy matching
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests;
