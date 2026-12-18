//! Sidebar explorer: file tree, project-wide search and replace, the entry
//! context menu, and the sidebar settings segment.
//!
//! `SnowApp` renders one sidebar segment at a time (`Activity`); the shared
//! shell lives in [`sidebar`], and each responsibility has its own submodule:
//!
//! - `sidebar`: project row, quick-jump field and Files/Search/Git/Settings tabs.
//! - `tree`: flattened file-tree rows and the empty-workspace placeholder.
//! - `context_menu`: right-click menu for tree entries and its file actions.
//! - `search`: search/replace panel and rendered result rows.
//! - `search_jobs`: background search/replace workers, polling and completion.
//! - `settings_panel`: the sidebar's Settings segment.
//!
//! Background scans/searches report through channels polled in `SnowApp::update`,
//! so the UI thread never blocks on disk I/O. The state types (`ContextMenuState`
//! and `ProjectSearchState`) stay in this façade because `SnowApp` owns them and
//! sibling modules read/write their public fields directly.

mod context_menu;
mod search;
mod search_jobs;
mod settings_panel;
mod sidebar;
mod tree;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use eframe::egui::Pos2;

use crate::workspace::{ReplaceReport, SearchError, SearchResult};

/// Target of the explorer's right-click menu. Kept on `SnowApp` so clicks,
/// shortcuts or file actions elsewhere can dismiss the menu.
pub struct ContextMenuState {
    pub pos: Pos2,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Identity of a project-search request. A finished worker result is only
/// applied while its key still matches the current query, options and workspace.
#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    query: String,
    case_sensitive: bool,
    use_regex: bool,
    workspace_generation: u64,
}

struct SearchJob {
    rx: Receiver<Result<SearchResult, SearchError>>,
    key: SearchKey,
}

struct ReplaceJob {
    rx: Receiver<Result<ReplaceReport, SearchError>>,
    generation: u64,
}

/// Project search input, options, results and background job handles.
#[derive(Default)]
pub struct ProjectSearchState {
    pub query: String,
    pub replace_query: String,
    pub replace_open: bool,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub result: Option<SearchResult>,
    pub error: Option<String>,
    pub collapsed: HashSet<PathBuf>,
    pub needs_focus: bool,
    pub replace_needs_focus: bool,
    job: Option<SearchJob>,
    replace_job: Option<ReplaceJob>,
    result_key: Option<SearchKey>,
    last_edited: Option<Instant>,
}

impl ProjectSearchState {
    pub fn on_workspace_changed(&mut self) {
        self.result = None;
        self.error = None;
        self.result_key = None;
        self.job = None;
        self.replace_job = None;
        self.last_edited = Some(Instant::now());
    }

    /// Mark the on-disk result set stale (for example after a save) so the
    /// next frame re-runs the current query after the normal debounce.
    pub fn invalidate_results(&mut self) {
        self.result_key = None;
        self.last_edited = Some(Instant::now());
    }
}
