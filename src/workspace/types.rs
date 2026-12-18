//! Shared workspace types: tree snapshots, entries, errors, scan limits and the
//! fuzzy-match result.
//!
//! These are the data carriers passed between the workspace submodules and the
//! application. Search- and replacement-specific types live with the code that owns
//! them (`search.rs`, `replace.rs`); this module only holds what several workspace
//! modules genuinely share, so `mod.rs` stays a façade instead of a type dumping
//! ground.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Upper bound on indexed files before the scan is cut short.
pub(super) const MAX_SCAN_FILES: usize = 50_000;
/// Upper bound on scanned directories (the root counts as one).
pub(super) const MAX_SCAN_DIRS: usize = 4_000;
/// Deepest directory level traversed below the root (the root itself is depth 0).
pub(super) const MAX_SCAN_DEPTH: usize = 64;

/// Limits that stop a workspace scan before it becomes unreasonable.
///
/// Production code uses [`ScanLimits::DEFAULT`]; unit tests lower individual limits
/// to exercise truncation without building tens of thousands of files.
#[derive(Clone, Copy, Debug)]
pub(super) struct ScanLimits {
    pub(super) max_files: usize,
    pub(super) max_dirs: usize,
    pub(super) max_depth: usize,
}

impl ScanLimits {
    /// The limits used by [`crate::workspace::scan_workspace`].
    pub(super) const DEFAULT: Self = Self {
        max_files: MAX_SCAN_FILES,
        max_dirs: MAX_SCAN_DIRS,
        max_depth: MAX_SCAN_DEPTH,
    };
}

// ---------------------------------------------------------------------------
// Index types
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

/// A snapshot of the workspace tree produced by [`crate::workspace::scan_workspace`].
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
///
/// Shared with the index's deterministic file ordering so the sorted order matches
/// the relative paths shown to the user.
pub(super) fn forward_slash_path(path: &Path) -> String {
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
// Fuzzy matching result
// ---------------------------------------------------------------------------

/// Result of a successful [`crate::workspace::fuzzy_match`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher is better. Ranks e.g. the query `"main"` as `src/main.rs > src/domain.rs`.
    pub score: i32,
    /// Byte offsets in `target` of the matched chars, ascending; one per query char.
    pub indices: Vec<usize>,
}

#[cfg(test)]
mod tests;
