//! Workspace indexing, fuzzy matching, project-wide search/replace and safe file
//! operations.
//!
//! The module is UI-agnostic: it never touches egui, and it only reads or writes the
//! filesystem through the standard library. It exposes data and operations; the
//! application decides how to present them. That boundary keeps scanning, search and
//! replacement testable in isolation and ready to run on background threads.
//!
//! # Module map
//!
//! - `types`: shared data carriers (`FileEntry`, `WorkspaceIndex`, `FuzzyMatch`),
//!   the typed `WorkspaceError`, and scan limits.
//! - `index`: directory traversal, ignore rules, scan consistency, `scan_workspace`,
//!   background `spawn_scan` and fuzzy path matching.
//! - `search`: search options/results, literal and regex matching, excerpts and the
//!   shared file skip rules.
//! - `replace`: project-wide replacement and the atomic-write strategy that keeps the
//!   original file intact on failure.
//! - `operations`: `safe_join`, create file/dir, rename and delete with workspace
//!   confinement (also handles symlinks and junctions safely).
//! - `watch`: polling file stamps and external-change decisions.
//!
//! The public API is re-exported below so callers keep using `crate::workspace::*`
//! (and `crate::workspace::watch::*`); types live in the submodule that owns them
//! instead of accumulating in this façade.

pub mod watch;

mod index;
mod operations;
mod replace;
mod search;
mod types;

#[cfg(test)]
mod test_support;

pub use index::{fuzzy_match, scan_workspace, spawn_scan};
pub use operations::{create_dir, create_file, delete_path, rename_path, safe_join};
pub use replace::{ReplaceReport, replace_workspace};
pub use search::{SearchError, SearchHit, SearchOptions, SearchResult, search_workspace};
pub use types::{FileEntry, FuzzyMatch, WorkspaceError, WorkspaceIndex};
