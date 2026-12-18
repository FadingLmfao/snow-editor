//! SnowEditor application shell.
//!
//! `SnowApp` owns all long-lived state (workspace index, tabs, overlays,
//! dialogs, toasts) and wires keyboard shortcuts to commands. Painting lives in
//! sibling modules (`chrome`, `explorer`, `editor_view`, `palette`) so state
//! transitions stay in one place and the visual code stays focused on layout.

#![allow(clippy::field_reassign_with_default)]

mod chrome;
mod commands;
mod diff_view;
mod editor_view;
mod explorer;
#[cfg(debug_assertions)]
mod fixture;
mod git_view;
mod output;
mod palette;
mod widgets;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context, Frame, Rect, ViewportCommand};

use crate::config::drafts;
use crate::config::{MAX_FONT_SIZE, MIN_FONT_SIZE, Settings};
use crate::editor::{Document, Position};
use crate::syntax::{Highlighter, Language};
use crate::tasks::config::{self, TaskConfig};
use crate::ui::theme::{Palette, ThemeKind, apply_theme, install_fonts};
use crate::workspace::watch::{self, FileStamp, WatchAction};
use crate::workspace::{self, WorkspaceError, WorkspaceIndex};

use commands::CommandId;
use diff_view::DiffView;
use editor_view::{FindState, HighlightCache};
use explorer::{ContextMenuState, ProjectSearchState};
use git_view::GitState;
use output::TaskPanel;
use palette::{Dialog, PaletteMode, PaletteState};

#[derive(Default)]
pub(super) struct ShortcutEditorState {
    pub capture: Option<CommandId>,
    pub message: Option<String>,
}

#[cfg(debug_assertions)]
use fixture::FixtureScreenshot;

pub const TITLEBAR_HEIGHT: f32 = 44.0;
pub const CONTENT_MARGIN: f32 = 12.0;
pub const PANEL_GAP: f32 = 10.0;
pub const PANEL_RADIUS: u8 = 12;
pub const SIDEBAR_WIDTH: f32 = 292.0;
pub const EDITOR_HEADER_HEIGHT: f32 = 50.0;
pub const TAB_STRIP_HEIGHT: f32 = 38.0;

const STATUS_LIFETIME: Duration = Duration::from_millis(3600);
const TOAST_LIFETIME: Duration = Duration::from_millis(4200);
const TOAST_ERROR_LIFETIME: Duration = Duration::from_millis(7000);

/// What to open when the process starts.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub path: Option<PathBuf>,
    /// Restore the most recently used workspace. Disabled by `--no-restore`.
    pub restore: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Explorer,
    Search,
    Git,
    Settings,
}

#[derive(Clone, Debug)]
pub struct WorkspaceState {
    /// Shared with background project-search workers; cloning the `Arc` is cheap.
    pub index: Arc<WorkspaceIndex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanKind {
    Open,
    Refresh,
}

pub struct ScanJob {
    rx: Receiver<Result<WorkspaceIndex, WorkspaceError>>,
    kind: ScanKind,
    requested: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingClose {
    Tab(u64),
    App,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created: Instant,
}

impl Toast {
    fn lifetime(&self) -> Duration {
        match self.kind {
            ToastKind::Warning | ToastKind::Error => TOAST_ERROR_LIFETIME,
            _ => TOAST_LIFETIME,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Error,
}

pub struct StatusMessage {
    pub text: String,
    pub kind: StatusKind,
    pub created: Instant,
}

/// Everything that belongs to one editor tab, including per-document render
/// caches and find state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketCache {
    pub version: u64,
    pub cursor: Position,
    pub pair: Option<(Position, Position)>,
}

pub struct Tab {
    pub id: u64,
    pub doc: Document,
    pub title: String,
    pub language: Language,
    pub highlighter: Highlighter,
    pub highlight: HighlightCache,
    pub find: FindState,
    pub reveal_cursor: bool,
    pub blink_reset: Instant,
    /// Cached maximum display columns, recomputed when the document changes.
    pub max_display_cols: usize,
    pub max_cols_version: u64,
    /// Cached matching-bracket pair for (document version, cursor).
    pub bracket_cache: Option<BracketCache>,
    /// Last known on-disk fingerprint for this document.
    pub disk_stamp: Option<FileStamp>,
    /// Set when the file changed on disk while the buffer has unsaved edits.
    pub disk_conflict: bool,
}

impl Tab {
    fn new(id: u64, mut doc: Document, title: String, settings: &Settings) -> Self {
        let language = doc
            .path()
            .map(Language::from_path)
            .unwrap_or(Language::PlainText);
        apply_editor_settings(&mut doc, language, settings);
        let disk_stamp = doc.path().and_then(FileStamp::read);
        Self {
            id,
            doc,
            title,
            language,
            highlighter: Highlighter::new(language),
            highlight: HighlightCache::default(),
            find: FindState::default(),
            reveal_cursor: false,
            blink_reset: Instant::now(),
            max_display_cols: 0,
            max_cols_version: u64::MAX,
            bracket_cache: None,
            disk_stamp,
            disk_conflict: false,
        }
    }

    /// Recompute the title, language and highlighter after the file path
    /// changes (Save As, rename). The content is untouched.
    pub fn sync_after_path_change(&mut self, path: &Path, settings: &Settings) {
        self.title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let language = Language::from_path(path);
        if language != self.language {
            self.language = language;
            self.highlighter.set_language(language);
            self.highlight.clear();
        }
        apply_editor_settings(&mut self.doc, language, settings);
    }
}

pub struct SnowApp {
    settings: Settings,
    applied_theme: ThemeKind,
    workspace: Option<WorkspaceState>,
    expanded_dirs: HashSet<PathBuf>,
    scan_job: Option<ScanJob>,
    /// A refresh requested while an Open scan was still running; it runs once
    /// the Open completes so the new folder is not left stale.
    refresh_after_open: bool,
    workspace_generation: u64,
    active_activity: Activity,
    sidebar_visible: bool,
    selected_entry: Option<PathBuf>,
    context_menu: Option<ContextMenuState>,
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    next_tab_id: u64,
    next_untitled: u32,
    palette_overlay: Option<PaletteState>,
    dialog: Option<Dialog>,
    diff_view: Option<DiffView>,
    search: ProjectSearchState,
    git: GitState,
    task: TaskPanel,
    task_config: TaskConfig,
    shortcut_editor: ShortcutEditorState,
    toasts: Vec<Toast>,
    status: Option<StatusMessage>,
    pending_close: Option<PendingClose>,
    discard_on_close: HashSet<u64>,
    closing_now: bool,
    window_maximized: bool,
    /// Rectangle of the editor canvas in screen coordinates, used to anchor
    /// the floating find widget.
    editor_rect: Rect,
    suppress_editor_input: bool,
    last_title: String,
    last_disk_poll: Instant,
    tree_watch: Vec<(PathBuf, FileStamp)>,
    last_tree_poll: Instant,
    auto_save_last: Instant,
    draft_recovery: bool,
    saved_drafts: Vec<drafts::Draft>,
    last_draft_flush: Instant,
    draft_write_failed: bool,
    #[cfg(debug_assertions)]
    fixture_screenshot: Option<FixtureScreenshot>,
}

impl SnowApp {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> Self {
        install_fonts(&cc.egui_ctx);
        let outcome = Settings::load();
        let settings = outcome.settings;
        apply_theme(&cc.egui_ctx, settings.theme.palette());
        let mut app = Self {
            applied_theme: settings.theme,
            settings,
            workspace: None,
            expanded_dirs: HashSet::new(),
            scan_job: None,
            refresh_after_open: false,
            workspace_generation: 0,
            active_activity: Activity::Explorer,
            sidebar_visible: true,
            selected_entry: None,
            context_menu: None,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            next_untitled: 1,
            palette_overlay: None,
            dialog: None,
            diff_view: None,
            search: ProjectSearchState::default(),
            git: GitState::default(),
            task: TaskPanel::default(),
            task_config: TaskConfig::default(),
            shortcut_editor: ShortcutEditorState::default(),
            toasts: Vec::new(),
            status: None,
            pending_close: None,
            discard_on_close: HashSet::new(),
            closing_now: false,
            window_maximized: false,
            editor_rect: Rect::NOTHING,
            suppress_editor_input: false,
            last_title: String::new(),
            last_disk_poll: Instant::now(),
            tree_watch: Vec::new(),
            last_tree_poll: Instant::now(),
            auto_save_last: Instant::now(),
            draft_recovery: launch.restore,
            saved_drafts: Vec::new(),
            last_draft_flush: Instant::now(),
            draft_write_failed: false,
            #[cfg(debug_assertions)]
            fixture_screenshot: None,
        };
        if let Some(warning) = outcome.warning {
            app.push_toast(ToastKind::Warning, warning);
        }
        #[cfg(debug_assertions)]
        {
            if let Ok(fixture) = std::env::var("SNOW_UI_FIXTURE")
                && !fixture.trim().is_empty()
            {
                if let Some(path) = std::env::var_os("SNOW_SCREENSHOT") {
                    let delay_ms = std::env::var("SNOW_SCREENSHOT_DELAY_MS")
                        .ok()
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(1200);
                    app.fixture_screenshot = Some(FixtureScreenshot {
                        path: PathBuf::from(path),
                        deadline: Instant::now() + Duration::from_millis(delay_ms),
                        requested: false,
                    });
                }
                app.apply_ui_fixture(launch.path.as_deref(), &fixture, &cc.egui_ctx);
                return app;
            }
        }
        if let Some(path) = launch.path {
            if path.is_dir() {
                app.start_open_folder(path);
            } else if path.is_file() {
                app.open_file(&path);
            } else {
                app.push_toast(
                    ToastKind::Error,
                    format!("The path `{}` does not exist.", path.display()),
                );
            }
        } else if launch.restore {
            if let Some(folder) = app.settings.last_folder().map(Path::to_path_buf)
                && folder.is_dir()
            {
                app.start_open_folder(folder);
            }
            let session_files = app.settings.session_files.clone();
            let active_file = app.settings.active_file.clone();
            for path in session_files {
                if path.is_file() {
                    app.open_file(&path);
                }
            }
            if let Some(active) = active_file
                && let Some(index) = app
                    .tabs
                    .iter()
                    .position(|tab| tab.doc.path() == Some(active.as_path()))
            {
                app.activate_tab(index);
            }
            app.persist_session();
        }
        if app.draft_recovery {
            app.restore_untitled_drafts();
        }
        app
    }

    pub(super) fn palette(&self) -> &'static Palette {
        self.settings.theme.palette()
    }

    pub(super) fn active_tab_ref(&self) -> Option<&Tab> {
        self.active_tab.and_then(|index| self.tabs.get(index))
    }

    pub(super) fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.active_tab.and_then(|index| self.tabs.get_mut(index))
    }

    pub(super) fn workspace_root(&self) -> Option<&Path> {
        self.workspace
            .as_ref()
            .map(|state| state.index.root.as_path())
    }

    // ---------------------------------------------------------------------
    // Messaging
    // ---------------------------------------------------------------------

    pub(super) fn push_toast(&mut self, kind: ToastKind, message: impl Into<String>) {
        let message = message.into();
        if self
            .toasts
            .iter()
            .any(|toast| toast.kind == kind && toast.message == message)
        {
            return;
        }
        self.toasts.push(Toast {
            message,
            kind,
            created: Instant::now(),
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn push_status(&mut self, message: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: message.into(),
            kind,
            created: Instant::now(),
        });
    }

    fn prune_transient(&mut self, ctx: &Context) {
        let now = Instant::now();
        self.toasts
            .retain(|toast| now.saturating_duration_since(toast.created) < toast.lifetime());
        let status_expired = self
            .status
            .as_ref()
            .is_some_and(|status| now.saturating_duration_since(status.created) >= STATUS_LIFETIME);
        if status_expired {
            self.status = None;
        }
        if let Some(earliest) = self
            .toasts
            .iter()
            .map(|toast| toast.created + toast.lifetime())
            .min()
        {
            ctx.request_repaint_after(earliest.saturating_duration_since(now));
        }
        if self.status.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    // ---------------------------------------------------------------------
    // Workspace lifecycle
    // ---------------------------------------------------------------------

    pub(super) fn start_open_folder(&mut self, root: PathBuf) {
        self.refresh_after_open = false;
        let rx = workspace::spawn_scan(&root);
        self.scan_job = Some(ScanJob {
            rx,
            kind: ScanKind::Open,
            requested: root,
        });
    }

    pub(super) fn start_refresh(&mut self) {
        if self
            .scan_job
            .as_ref()
            .is_some_and(|job| job.kind == ScanKind::Open)
        {
            // Never drop an in-flight Open job for a refresh of the old root.
            self.refresh_after_open = true;
            return;
        }
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            self.push_toast(ToastKind::Info, "No folder is open to reload.");
            return;
        };
        let rx = workspace::spawn_scan(&root);
        self.scan_job = Some(ScanJob {
            rx,
            kind: ScanKind::Refresh,
            requested: root,
        });
    }

    fn poll_workspace_scan(&mut self, ctx: &Context) {
        let Some(job) = &self.scan_job else {
            return;
        };
        match job.rx.try_recv() {
            Ok(result) => {
                let Some(job) = self.scan_job.take() else {
                    return;
                };
                let kind = job.kind;
                let succeeded = result.is_ok();
                match result {
                    Ok(index) => self.apply_workspace(index, job.kind),
                    Err(error) => {
                        if kind == ScanKind::Open {
                            self.refresh_after_open = false;
                        } else {
                            self.refresh_tree_watch_snapshot();
                        }
                        self.push_toast(
                            ToastKind::Error,
                            format!(
                                "Could not open `{}`: {error}",
                                displayable_path(&job.requested).display()
                            ),
                        );
                    }
                }
                if succeeded && kind == ScanKind::Open && self.refresh_after_open {
                    self.refresh_after_open = false;
                    self.start_refresh();
                }
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            Err(TryRecvError::Disconnected) => {
                let Some(job) = self.scan_job.take() else {
                    return;
                };
                if job.kind == ScanKind::Open {
                    self.refresh_after_open = false;
                } else {
                    self.refresh_tree_watch_snapshot();
                }
                self.push_toast(
                    ToastKind::Error,
                    format!(
                        "The folder scan for `{}` stopped unexpectedly.",
                        displayable_path(&job.requested).display()
                    ),
                );
            }
        }
    }

    fn apply_workspace(&mut self, index: WorkspaceIndex, kind: ScanKind) {
        let root = index.root.clone();
        let root_name = index.root_name.clone();
        match kind {
            ScanKind::Open => {
                self.expanded_dirs.clear();
                self.expanded_dirs.insert(root.clone());
                self.selected_entry = None;
                self.context_menu = None;
                self.workspace_generation = self.workspace_generation.wrapping_add(1);
                self.workspace = Some(WorkspaceState {
                    index: Arc::new(index),
                });
                self.active_activity = Activity::Explorer;
                self.sidebar_visible = true;
                self.settings.remember_folder(&displayable_path(&root));
                self.persist_settings();
                self.search.on_workspace_changed();
                if let Some(path) = self
                    .active_tab_ref()
                    .and_then(|tab| tab.doc.path().map(Path::to_path_buf))
                {
                    self.reveal_in_tree(&path);
                }
                self.push_status(format!("Opened {root_name}"), StatusKind::Success);
                self.reset_git();
                self.request_git_refresh();
            }
            ScanKind::Refresh => {
                let dirs: HashSet<PathBuf> = index.dirs.keys().cloned().collect();
                self.expanded_dirs.retain(|path| dirs.contains(path));
                self.expanded_dirs.insert(root.clone());
                self.workspace_generation = self.workspace_generation.wrapping_add(1);
                self.workspace = Some(WorkspaceState {
                    index: Arc::new(index),
                });
                self.search.on_workspace_changed();
                if let Some(path) = self
                    .active_tab_ref()
                    .and_then(|tab| tab.doc.path().map(Path::to_path_buf))
                {
                    self.reveal_in_tree(&path);
                }
                self.reset_git();
                self.request_git_refresh();
            }
        }
        self.refresh_tree_watch_snapshot();
        self.reload_workspace_tasks();
        self.last_tree_poll = Instant::now();
    }

    /// Expand every ancestor of `path` inside the workspace so the file is
    /// visible in the explorer.
    pub(super) fn reveal_in_tree(&mut self, path: &Path) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            return;
        };
        if !path.starts_with(&root) {
            return;
        }
        let mut current = path.parent();
        while let Some(directory) = current {
            if !directory.starts_with(&root) {
                break;
            }
            self.expanded_dirs.insert(directory.to_path_buf());
            if directory == root {
                break;
            }
            current = directory.parent();
        }
        self.selected_entry = Some(path.to_path_buf());
    }

    /// Poll open files for external edits, auto-reloading clean buffers and
    /// flagging conflicts for dirty ones. Called once per frame.
    pub(super) fn advance_file_watch(&mut self, ctx: &Context) {
        let interval = Duration::from_millis(900);
        let elapsed = self.last_disk_poll.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.last_disk_poll = Instant::now();
        if !self.tabs.iter().any(|tab| tab.doc.path().is_some()) {
            return;
        }
        enum WatchEvent {
            Reloaded(String),
            Deleted(String),
            Conflict(String),
        }
        let mut events: Vec<WatchEvent> = Vec::new();
        let mut reload_errors: Vec<String> = Vec::new();
        let mut reloaded_any = false;
        for index in 0..self.tabs.len() {
            let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
                continue;
            };
            let current = FileStamp::read(&path);
            let previous = self.tabs[index].disk_stamp;
            let dirty = self.tabs[index].doc.is_dirty();
            match watch::decide(previous, current, dirty) {
                WatchAction::Unchanged => {}
                WatchAction::Reload => match self.reload_tab_preserving_cursor(index) {
                    Ok(()) => {
                        reloaded_any = true;
                        events.push(WatchEvent::Reloaded(self.tabs[index].title.clone()));
                    }
                    Err(error) => reload_errors.push(format!(
                        "Could not reload {}: {error}",
                        self.tabs[index].title
                    )),
                },
                WatchAction::Conflict => {
                    let tab = &mut self.tabs[index];
                    tab.disk_stamp = current;
                    if !tab.disk_conflict {
                        tab.disk_conflict = true;
                        events.push(WatchEvent::Conflict(tab.title.clone()));
                    }
                }
                WatchAction::Missing => {
                    let tab = &mut self.tabs[index];
                    tab.disk_stamp = None;
                    if tab.doc.is_dirty() {
                        if !tab.disk_conflict {
                            tab.disk_conflict = true;
                            events.push(WatchEvent::Conflict(tab.title.clone()));
                        }
                    } else {
                        events.push(WatchEvent::Deleted(tab.title.clone()));
                    }
                }
            }
        }
        for event in events {
            match event {
                WatchEvent::Reloaded(name) => {
                    self.push_status(
                        format!("Reloaded {name} (changed on disk)"),
                        StatusKind::Info,
                    );
                    self.push_toast(
                        ToastKind::Info,
                        format!("{name} changed on disk and was reloaded."),
                    );
                }
                WatchEvent::Deleted(name) => {
                    self.push_toast(ToastKind::Warning, format!("{name} was deleted from disk."));
                }
                WatchEvent::Conflict(name) => {
                    self.push_toast(
                        ToastKind::Warning,
                        format!(
                            "{name} changed on disk while you have unsaved edits. Saving will overwrite it; use Revert File from Disk to reload."
                        ),
                    );
                }
            }
        }
        for error in reload_errors {
            self.push_toast(ToastKind::Error, error);
        }
        if reloaded_any {
            self.search.invalidate_results();
            self.request_git_refresh();
        }
        if self.tabs.iter().any(|tab| tab.doc.path().is_some()) {
            ctx.request_repaint_after(interval);
        }
    }

    /// Record the current metadata of every indexed directory so the tree
    /// watcher can detect external creation, deletion and renaming.
    pub(super) fn refresh_tree_watch_snapshot(&mut self) {
        let dirs: Vec<PathBuf> = self
            .workspace
            .as_ref()
            .map(|state| state.index.dirs.keys().cloned().collect())
            .unwrap_or_default();
        self.tree_watch = watch::snapshot_dirs(&dirs);
    }

    /// Load workspace task definitions from `tasks.json` (or `.snow/tasks.json`).
    pub(super) fn reload_workspace_tasks(&mut self) {
        self.task_config = match self.workspace_root() {
            Some(root) => config::load(root),
            None => TaskConfig::default(),
        };
    }

    /// Atomic saves and Save As can touch a directory without changing its
    /// visible entries; update that directory's stamp so the tree watcher does
    /// not trigger a needless rescan.
    fn update_tree_watch_parent(&mut self, file_path: &Path) {
        let Some(parent) = file_path.parent() else {
            return;
        };
        if let Some((_, stamp)) = self.tree_watch.iter_mut().find(|(dir, _)| dir == parent)
            && let Some(current) = FileStamp::read(parent)
        {
            *stamp = current;
        }
    }

    /// Poll indexed directory metadata and refresh the file tree when entries
    /// are created, deleted or renamed outside SnowEditor.
    pub(super) fn advance_tree_watch(&mut self, ctx: &Context) {
        if self.workspace.is_none() {
            return;
        }
        let interval = Duration::from_millis(1200);
        let elapsed = self.last_tree_poll.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.last_tree_poll = Instant::now();
        if self.scan_job.is_none() && watch::dirs_changed(&self.tree_watch) {
            self.start_refresh();
        }
        ctx.request_repaint_after(interval);
    }

    /// Periodically save dirty documents that already have a file path.
    /// Tabs showing a disk-change conflict are skipped so auto-save never
    /// silently overwrites external edits.
    pub(super) fn advance_auto_save(&mut self, ctx: &Context) {
        if !self.settings.auto_save {
            return;
        }
        let has_candidate = self
            .tabs
            .iter()
            .any(|tab| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict);
        if !has_candidate {
            return;
        }
        let interval = Duration::from_millis(1200);
        let elapsed = self.auto_save_last.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.auto_save_last = Instant::now();
        let indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict)
            .map(|(index, _)| index)
            .collect();
        let mut saved = 0usize;
        let mut first_error: Option<String> = None;
        let mut saved_paths: Vec<PathBuf> = Vec::new();
        for index in indices {
            let Some(tab) = self.tabs.get_mut(index) else {
                continue;
            };
            match tab.doc.save() {
                Ok(()) => {
                    tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
                    tab.disk_conflict = false;
                    if let Some(path) = tab.doc.path() {
                        saved_paths.push(path.to_path_buf());
                    }
                    saved += 1;
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                }
            }
        }
        for path in saved_paths {
            self.update_tree_watch_parent(&path);
        }
        if saved > 0 {
            self.push_status(
                format!(
                    "Auto-saved {saved} file{}",
                    if saved == 1 { "" } else { "s" }
                ),
                StatusKind::Info,
            );
            self.search.invalidate_results();
            self.request_git_refresh();
        }
        if let Some(error) = first_error {
            self.push_toast(ToastKind::Error, format!("Auto-save failed: {error}"));
        }
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.path().is_some() && tab.doc.is_dirty() && !tab.disk_conflict)
        {
            ctx.request_repaint_after(interval);
        }
    }

    fn current_drafts(&self) -> Vec<drafts::Draft> {
        self.tabs
            .iter()
            .filter(|tab| !self.discard_on_close.contains(&tab.id))
            .filter(|tab| tab.doc.path().is_none())
            .filter(|tab| tab.doc.is_dirty() || !tab.doc.text().is_empty())
            .map(|tab| {
                let cursor = tab.doc.cursor();
                drafts::Draft {
                    title: tab.title.clone(),
                    content: tab.doc.text().to_owned(),
                    cursor_line: cursor.line,
                    cursor_column: cursor.column,
                }
            })
            .collect()
    }

    /// Write the current Untitled drafts to disk (or remove the drafts file
    /// when none remain). Does nothing when recovery is disabled.
    pub(super) fn flush_drafts_now(&mut self) {
        if !self.draft_recovery {
            return;
        }
        let current = self.current_drafts();
        if current == self.saved_drafts {
            return;
        }
        let result = if current.is_empty() {
            drafts::clear()
        } else {
            drafts::save(&current)
        };
        match result {
            Ok(()) => {
                self.saved_drafts = current;
                self.draft_write_failed = false;
            }
            Err(error) => {
                if !self.draft_write_failed {
                    self.draft_write_failed = true;
                    self.push_toast(
                        ToastKind::Error,
                        format!("Could not save recovery drafts: {error}"),
                    );
                }
            }
        }
    }

    /// Debounced (~500 ms) snapshot of Untitled buffers for crash recovery.
    pub(super) fn advance_draft_recovery(&mut self, ctx: &Context) {
        if !self.draft_recovery {
            return;
        }
        if self.current_drafts() == self.saved_drafts {
            return;
        }
        let interval = Duration::from_millis(500);
        let elapsed = self.last_draft_flush.elapsed();
        if elapsed < interval {
            ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.last_draft_flush = Instant::now();
        self.flush_drafts_now();
    }

    fn restore_untitled_drafts(&mut self) {
        let loaded = drafts::load();
        if loaded.is_empty() {
            return;
        }
        let mut max_untitled = 0u32;
        for draft in &loaded {
            if let Some(number) = draft
                .title
                .strip_prefix("Untitled-")
                .and_then(|value| value.parse::<u32>().ok())
            {
                max_untitled = max_untitled.max(number);
            }
        }
        self.next_untitled = self.next_untitled.max(max_untitled.saturating_add(1));
        let mut created = Vec::new();
        for draft in &loaded {
            let mut document = Document::from_recovered_text(&draft.content);
            let line = draft
                .cursor_line
                .min(document.line_count().saturating_sub(1));
            let column = draft.cursor_column.min(document.line(line).chars().count());
            document.set_cursor(Position::new(line, column), false);
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            let mut tab = Tab::new(id, document, draft.title.clone(), &self.settings);
            tab.reveal_cursor = false;
            self.tabs.push(tab);
            created.push(self.tabs.len() - 1);
        }
        if self.active_tab.is_none()
            && let Some(index) = created.last().copied()
        {
            self.active_tab = Some(index);
        }
        let count = created.len();
        self.saved_drafts = loaded;
        self.push_status(
            format!(
                "Recovered {count} unsaved draft{}",
                if count == 1 { "" } else { "s" }
            ),
            StatusKind::Info,
        );
        self.push_toast(
            ToastKind::Info,
            format!(
                "Recovered {count} unsaved draft{} from the previous session.",
                if count == 1 { "" } else { "s" }
            ),
        );
    }

    fn persist_settings(&mut self) {
        if let Err(error) = self.settings.save() {
            self.push_toast(
                ToastKind::Error,
                format!("Could not save preferences: {error}"),
            );
        }
    }

    /// Remember the open documents for the next launch. Only writes settings
    /// when the document set or active document actually changed.
    pub(super) fn persist_session(&mut self) {
        let files: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let active = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf));
        let previous_files = self.settings.session_files.clone();
        let previous_active = self.settings.active_file.clone();
        self.settings.remember_session(&files, active.as_deref());
        if previous_files != self.settings.session_files
            || previous_active != self.settings.active_file
        {
            self.persist_settings();
        }
    }

    // ---------------------------------------------------------------------
    // Tabs and files
    // ---------------------------------------------------------------------

    pub(super) fn activate_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.active_tab != Some(index) {
            self.active_tab = Some(index);
            self.tabs[index].blink_reset = Instant::now();
        }
        if let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) {
            self.reveal_in_tree(&path);
        }
        self.context_menu = None;
        self.persist_session();
        self.flush_drafts_now();
    }

    pub(super) fn new_untitled(&mut self) {
        let title = format!("Untitled-{}", self.next_untitled);
        self.next_untitled += 1;
        let doc = Document::from_text("");
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = Tab::new(id, doc, title.clone(), &self.settings);
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        self.active_tab = Some(index);
        self.tabs[index].reveal_cursor = true;
        self.suppress_editor_input = true;
        self.push_status(format!("Created {title}"), StatusKind::Info);
        self.persist_session();
    }

    pub(super) fn open_file(&mut self, path: &Path) {
        let canonical = match fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) => {
                self.push_toast(
                    ToastKind::Error,
                    format!(
                        "Could not open `{}`: {error}",
                        displayable_path(path).display()
                    ),
                );
                return;
            }
        };
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.doc.path() == Some(canonical.as_path()))
        {
            self.activate_tab(index);
            return;
        }
        match Document::from_path(&canonical) {
            Ok(doc) => {
                let title = canonical
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| displayable_path(&canonical).display().to_string());
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                let mut tab = Tab::new(id, doc, title, &self.settings);
                tab.reveal_cursor = true;
                self.tabs.push(tab);
                let index = self.tabs.len() - 1;
                self.active_tab = Some(index);
                self.reveal_in_tree(&canonical);
                self.suppress_editor_input = true;
                self.persist_session();
            }
            Err(error) => {
                self.push_toast(ToastKind::Error, format!("Could not open file: {error}"));
            }
        }
    }

    /// Close a tab without prompting. Callers must handle dirty-state prompts
    /// first (see [`Self::request_close_tab`]).
    pub(super) fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let was_active = self.active_tab == Some(index);
        self.tabs.remove(index);
        match self.active_tab {
            Some(active) if self.tabs.is_empty() => {
                self.active_tab = None;
                let _ = active;
            }
            Some(active) if active == index => {
                let next = index.min(self.tabs.len() - 1);
                self.active_tab = Some(next);
            }
            Some(active) if active > index => {
                self.active_tab = Some(active - 1);
            }
            _ => {}
        }
        if was_active {
            if let Some(path) = self
                .active_tab_ref()
                .and_then(|tab| tab.doc.path().map(Path::to_path_buf))
            {
                self.reveal_in_tree(&path);
            } else {
                self.selected_entry = None;
            }
        }
        self.context_menu = None;
        self.persist_session();
    }

    pub(super) fn close_tab_by_id(&mut self, id: u64) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            self.close_tab(index);
        }
    }

    pub(super) fn request_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.doc.is_dirty() {
            let id = tab.id;
            let name = tab.title.clone();
            self.pending_close = Some(PendingClose::Tab(id));
            self.dialog = Some(Dialog::unsaved(id, PendingClose::Tab(id), name));
            self.suppress_editor_input = true;
        } else {
            self.close_tab(index);
        }
    }

    pub(super) fn request_close_active_tab(&mut self) {
        if let Some(index) = self.active_tab {
            self.request_close_tab(index);
        }
    }

    pub(super) fn request_close_app(&mut self, ctx: &Context) {
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.is_dirty() && !self.discard_on_close.contains(&tab.id))
        {
            self.pending_close = Some(PendingClose::App);
            self.continue_app_close(ctx);
        } else {
            self.closing_now = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Show the unsaved-changes prompt for the next dirty tab, or close the
    /// window when none remain.
    pub(super) fn continue_app_close(&mut self, ctx: &Context) {
        self.palette_overlay = None;
        self.context_menu = None;
        self.discard_on_close
            .retain(|id| self.tabs.iter().any(|tab| tab.id == *id));
        let next = self
            .tabs
            .iter()
            .find(|tab| tab.doc.is_dirty() && !self.discard_on_close.contains(&tab.id))
            .map(|tab| (tab.id, tab.title.clone()));
        if let Some((tab_id, name)) = next {
            self.pending_close = Some(PendingClose::App);
            self.dialog = Some(Dialog::unsaved(tab_id, PendingClose::App, name));
            self.suppress_editor_input = true;
        } else {
            self.dialog = None;
            self.pending_close = None;
            self.closing_now = true;
            self.flush_drafts_now();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    pub(super) fn finish_saved_close(&mut self, tab_id: u64, pending: PendingClose, ctx: &Context) {
        match pending {
            PendingClose::Tab(_) => {
                self.dialog = None;
                self.pending_close = None;
                self.close_tab_by_id(tab_id);
                widgets::clear_text_focus(ctx);
            }
            PendingClose::App => {
                self.discard_on_close.remove(&tab_id);
                self.continue_app_close(ctx);
            }
        }
    }

    pub(super) fn finish_discarded_close(
        &mut self,
        tab_id: u64,
        pending: PendingClose,
        ctx: &Context,
    ) {
        match pending {
            PendingClose::Tab(_) => {
                self.dialog = None;
                self.pending_close = None;
                self.close_tab_by_id(tab_id);
                widgets::clear_text_focus(ctx);
            }
            PendingClose::App => {
                self.discard_on_close.insert(tab_id);
                self.continue_app_close(ctx);
            }
        }
    }

    pub(super) fn cancel_close_flow(&mut self, ctx: &Context) {
        if self.pending_close == Some(PendingClose::App) {
            self.discard_on_close.clear();
        }
        self.dialog = None;
        self.pending_close = None;
        widgets::clear_text_focus(ctx);
    }

    pub(super) fn save_tab(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(index) else {
            return Err("That editor tab is no longer open.".to_owned());
        };
        if tab.doc.path().is_none() {
            return Err("This file has not been saved yet.".to_owned());
        }
        match tab.doc.save() {
            Ok(()) => {
                let name = tab.title.clone();
                let saved_path = tab.doc.path().map(Path::to_path_buf);
                tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
                tab.disk_conflict = false;
                if let Some(path) = saved_path {
                    self.update_tree_watch_parent(&path);
                }
                self.push_status(format!("Saved {name}"), StatusKind::Success);
                // On-disk contents changed: any visible project-search hits are
                // now potentially stale, so let the worker re-run.
                self.search.invalidate_results();
                self.request_git_refresh();
                Ok(())
            }
            Err(error) => {
                let message = format!("Could not save: {error}");
                self.push_toast(ToastKind::Error, message.clone());
                Err(message)
            }
        }
    }

    pub(super) fn save_active(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status("No file is open to save", StatusKind::Info);
            return;
        };
        if self.tabs[index].doc.path().is_none() {
            let _ = self.save_as_dialog(index);
        } else {
            let _ = self.save_tab(index);
        }
    }

    pub(super) fn save_all(&mut self) {
        let dirty: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.doc.path().is_some() && tab.doc.is_dirty())
            .map(|(index, _)| index)
            .collect();
        if dirty.is_empty() {
            self.push_status("No unsaved changes to save", StatusKind::Info);
            return;
        }
        let mut saved = 0usize;
        let mut failed = 0usize;
        for index in dirty {
            match self.save_tab(index) {
                Ok(()) => saved += 1,
                Err(_) => failed += 1,
            }
        }
        let mut summary = format!("Saved {saved} file{}", if saved == 1 { "" } else { "s" });
        if failed > 0 {
            summary.push_str(&format!(" · {failed} failed"));
        }
        self.push_status(
            summary,
            if failed > 0 {
                StatusKind::Error
            } else {
                StatusKind::Success
            },
        );
    }

    pub(super) fn request_revert_active_file(&mut self) {
        let Some(tab) = self.active_tab_ref() else {
            self.push_status("No file is open to revert", StatusKind::Info);
            return;
        };
        if tab.doc.path().is_none() {
            self.push_status(
                "Save the untitled document before reverting",
                StatusKind::Info,
            );
            return;
        }
        let tab_id = tab.id;
        let name = tab.title.clone();
        self.dialog = Some(Dialog::Revert {
            tab_id,
            name,
            error: None,
        });
        self.suppress_editor_input = true;
    }

    /// Reload a tab from its on-disk file, discarding in-memory edits and
    /// resetting undo/highlight caches.
    pub(super) fn revert_tab(&mut self, tab_id: u64) -> Result<(), String> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return Err("That document is no longer open.".to_owned());
        };
        let path = self.tabs[index]
            .doc
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| "This document has never been saved.".to_owned())?;
        let mut document = Document::from_path(&path).map_err(|error| error.to_string())?;
        apply_editor_settings(&mut document, self.tabs[index].language, &self.settings);
        let title = self.tabs[index].title.clone();
        let tab = &mut self.tabs[index];
        tab.doc = document;
        tab.highlight.clear();
        tab.find.invalidate();
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        tab.max_cols_version = u64::MAX;
        tab.bracket_cache = None;
        tab.disk_stamp = tab.doc.path().and_then(FileStamp::read);
        tab.disk_conflict = false;
        self.push_status(format!("Reverted {title}"), StatusKind::Success);
        self.request_git_refresh();
        Ok(())
    }

    /// Reload a tab from disk while keeping its cursor near where it was.
    /// Used by external-change reloads and project-wide replace; clears
    /// highlight/find/bracket caches and leaves the undo history fresh.
    pub(super) fn reload_tab_preserving_cursor(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get(index) else {
            return Err("That document is no longer open.".to_owned());
        };
        let path = tab
            .doc
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| "This document has never been saved.".to_owned())?;
        let language = tab.language;
        let old_cursor = tab.doc.cursor();
        let mut document = Document::from_path(&path).map_err(|error| error.to_string())?;
        apply_editor_settings(&mut document, language, &self.settings);
        let line = old_cursor.line.min(document.line_count().saturating_sub(1));
        let column = old_cursor.column.min(document.line(line).chars().count());
        document.set_cursor(Position::new(line, column), false);
        let tab = &mut self.tabs[index];
        tab.doc = document;
        tab.highlight.clear();
        tab.find.invalidate();
        tab.blink_reset = Instant::now();
        tab.max_cols_version = u64::MAX;
        tab.bracket_cache = None;
        tab.disk_stamp = FileStamp::read(&path);
        tab.disk_conflict = false;
        Ok(())
    }

    pub(super) fn save_as_dialog(&mut self, index: usize) -> SaveOutcome {
        let Some(tab) = self.tabs.get(index) else {
            return SaveOutcome::Failed;
        };
        let suggested = tab.title.clone();
        let start = tab
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(displayable_path)
            .or_else(|| self.workspace_root().map(displayable_path));

        if !cfg!(windows) {
            self.dialog = Some(Dialog::path_prompt(
                palette::PathPurpose::SaveAsTab(index),
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
            return SaveOutcome::Cancelled;
        }

        match crate::ui::platform::pick_save_path(&suggested, start.as_deref()) {
            Some(path) => self.save_tab_as_path(index, &path),
            None => SaveOutcome::Cancelled,
        }
    }

    pub(super) fn save_tab_as_path(&mut self, index: usize, path: &Path) -> SaveOutcome {
        if index >= self.tabs.len() {
            return SaveOutcome::Failed;
        }
        let canonical = canonical_file_path(path);
        if self
            .tabs
            .iter()
            .enumerate()
            .any(|(other, tab)| other != index && tab.doc.path() == Some(canonical.as_path()))
        {
            let message = format!(
                "`{}` is already open in another tab. Close that tab before saving here.",
                displayable_path(&canonical).display()
            );
            self.push_toast(ToastKind::Error, message);
            return SaveOutcome::Failed;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            return SaveOutcome::Failed;
        };
        if let Err(error) = tab.doc.save_as(path) {
            let message = format!("Could not save: {error}");
            self.push_toast(ToastKind::Error, message);
            return SaveOutcome::Failed;
        }
        {
            let Some(tab) = self.tabs.get_mut(index) else {
                return SaveOutcome::Failed;
            };
            tab.doc.update_path(canonical.clone());
            tab.sync_after_path_change(&canonical, &self.settings);
            tab.disk_stamp = FileStamp::read(&canonical);
            tab.disk_conflict = false;
        }
        self.update_tree_watch_parent(&canonical);
        self.selected_entry = Some(canonical.clone());
        if self
            .workspace_root()
            .is_some_and(|root| canonical.starts_with(root))
        {
            self.reveal_in_tree(&canonical);
            self.start_refresh();
        }
        self.persist_session();
        self.flush_drafts_now();
        let name = self
            .tabs
            .get(index)
            .map(|tab| tab.title.clone())
            .unwrap_or_default();
        self.push_status(format!("Saved {name}"), StatusKind::Success);
        SaveOutcome::Saved
    }

    // ---------------------------------------------------------------------
    // Settings
    // ---------------------------------------------------------------------

    pub(super) fn toggle_theme(&mut self, ctx: &Context) {
        let next = match self.settings.theme {
            ThemeKind::GlacierNight => ThemeKind::PaperSnow,
            ThemeKind::PaperSnow => ThemeKind::GlacierNight,
        };
        self.set_theme(next, ctx);
    }

    pub(super) fn set_theme(&mut self, theme: ThemeKind, ctx: &Context) {
        if self.settings.theme != theme {
            self.settings.theme = theme;
            apply_theme(ctx, theme.palette());
            self.applied_theme = theme;
            self.persist_settings();
        }
    }

    pub(super) fn adjust_font_size(&mut self, delta: f32) {
        let next = (self.settings.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if (next - self.settings.font_size).abs() > f32::EPSILON {
            self.settings.font_size = next;
            self.persist_settings();
        }
    }

    pub(super) fn reset_font_size(&mut self) {
        if (self.settings.font_size - crate::config::DEFAULT_FONT_SIZE).abs() > f32::EPSILON {
            self.settings.font_size = crate::config::DEFAULT_FONT_SIZE;
            self.persist_settings();
        }
    }

    pub(super) fn set_tab_width(&mut self, width: usize) {
        let width = width.clamp(1, 8);
        if self.settings.tab_width != width {
            self.settings.tab_width = width;
            self.apply_indent_settings_to_tabs();
            self.persist_settings();
        }
    }

    pub(super) fn set_insert_spaces(&mut self, insert_spaces: bool) {
        if self.settings.insert_spaces != insert_spaces {
            self.settings.insert_spaces = insert_spaces;
            self.apply_indent_settings_to_tabs();
            self.persist_settings();
        }
    }

    pub(super) fn set_auto_save(&mut self, enabled: bool) {
        if self.settings.auto_save != enabled {
            self.settings.auto_save = enabled;
            self.auto_save_last = Instant::now();
            self.persist_settings();
            self.push_status(
                if enabled {
                    "Auto-save enabled"
                } else {
                    "Auto-save disabled"
                },
                StatusKind::Info,
            );
        }
    }

    pub(super) fn apply_indent_settings_to_tabs(&mut self) {
        for tab in &mut self.tabs {
            apply_editor_settings(&mut tab.doc, tab.language, &self.settings);
            tab.max_cols_version = u64::MAX;
        }
    }

    pub(super) fn toggle_sidebar(&mut self) {
        self.sidebar_visible = !self.sidebar_visible;
        if !self.sidebar_visible {
            self.context_menu = None;
        }
    }

    pub(super) fn open_settings(&mut self) {
        self.active_activity = Activity::Settings;
        self.sidebar_visible = true;
        self.context_menu = None;
    }

    // ---------------------------------------------------------------------
    // Keyboard shortcuts and commands
    // ---------------------------------------------------------------------

    pub(super) fn handle_shortcuts(&mut self, ctx: &Context) {
        if self.dialog.is_some()
            || self.palette_overlay.is_some()
            || self.context_menu.is_some()
            || self.diff_view.is_some()
        {
            return;
        }
        let bindings = commands::effective_shortcut_bindings(&self.settings.keybindings);
        let chosen = ctx.input_mut(|input| {
            for (modifiers, key, command) in &bindings {
                if input.consume_key(*modifiers, *key) {
                    return Some(*command);
                }
            }
            None
        });
        if let Some(id) = chosen {
            self.execute_command(id, ctx);
        }
    }

    pub(super) fn execute_command(&mut self, id: CommandId, ctx: &Context) {
        match id {
            CommandId::NewTextFile => {
                widgets::clear_text_focus(ctx);
                self.new_untitled();
            }
            CommandId::OpenFile => {
                widgets::clear_text_focus(ctx);
                self.open_file_dialog(ctx);
            }
            CommandId::OpenFolder => {
                widgets::clear_text_focus(ctx);
                self.open_folder_dialog(ctx);
            }
            CommandId::Save => self.save_active(),
            CommandId::SaveAs => {
                if let Some(index) = self.active_tab {
                    let _ = self.save_as_dialog(index);
                } else {
                    self.push_status("No file is open to save", StatusKind::Info);
                }
            }
            CommandId::SaveAll => self.save_all(),
            CommandId::RevertFile => self.request_revert_active_file(),
            CommandId::CloseTab => self.request_close_active_tab(),
            CommandId::QuickOpen => self.open_palette(PaletteMode::Files),
            CommandId::CommandPalette => self.open_palette(PaletteMode::Commands),
            CommandId::Find => self.open_find(false),
            CommandId::Replace => self.open_find(true),
            CommandId::GoToLine => self.open_go_to_line(),
            CommandId::ToggleSidebar => {
                widgets::clear_text_focus(ctx);
                self.toggle_sidebar();
            }
            CommandId::ToggleTheme => self.toggle_theme(ctx),
            CommandId::IncreaseFontSize => {
                self.adjust_font_size(1.0);
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::DecreaseFontSize => {
                self.adjust_font_size(-1.0);
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::ResetFontSize => {
                self.reset_font_size();
                self.push_status(
                    format!("Editor font size: {:.0} px", self.settings.font_size),
                    StatusKind::Info,
                );
            }
            CommandId::ShowExplorer => {
                widgets::clear_text_focus(ctx);
                self.active_activity = Activity::Explorer;
                self.sidebar_visible = true;
                self.context_menu = None;
            }
            CommandId::SearchInFiles => {
                self.active_activity = Activity::Search;
                self.sidebar_visible = true;
                self.search.needs_focus = true;
                self.context_menu = None;
                self.suppress_editor_input = true;
            }
            CommandId::OpenSettings => {
                widgets::clear_text_focus(ctx);
                self.open_settings();
            }
            CommandId::ReloadFolder => self.start_refresh(),
            CommandId::KeyboardShortcuts => {
                self.shortcut_editor = ShortcutEditorState::default();
                self.dialog = Some(Dialog::Shortcuts);
                self.suppress_editor_input = true;
            }
            CommandId::ToggleLineComment => self.toggle_line_comment(),
            CommandId::MoveLineUp => self.move_active_lines(true),
            CommandId::MoveLineDown => self.move_active_lines(false),
            CommandId::DuplicateLine => self.duplicate_active_lines(),
            CommandId::GoToSymbol => {
                if self.active_tab.is_some() {
                    self.open_palette(PaletteMode::Symbols);
                } else {
                    self.push_status("Open a file to jump to a symbol", StatusKind::Info);
                }
            }
            CommandId::RunDefaultTask => self.run_default_task(),
            CommandId::RunCargoCheck => self.run_task(crate::tasks::TaskKind::CargoCheck),
            CommandId::RunCargoTest => self.run_task(crate::tasks::TaskKind::CargoTest),
            CommandId::RunCargoRun => self.run_task(crate::tasks::TaskKind::CargoRun),
            CommandId::RunCurrentFile => self.run_task(crate::tasks::TaskKind::CurrentFile),
            CommandId::RunWorkspaceTask => {
                self.open_workspace_task_picker();
            }
            CommandId::StopTask => self.stop_task(),
            CommandId::ToggleOutput => self.toggle_output(),
            CommandId::OpenConsole => self.focus_console(),
            CommandId::ClearOutput => self.clear_output(),
            CommandId::ShowGit => {
                widgets::clear_text_focus(ctx);
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                self.context_menu = None;
                self.request_git_refresh();
            }
            CommandId::RefreshGit => {
                if self.workspace.is_some() {
                    self.request_git_refresh();
                    self.push_status("Refreshing Git status…", StatusKind::Info);
                } else {
                    self.push_status("Open a folder to refresh Git status", StatusKind::Info);
                }
            }
            CommandId::ShowDiff => self.show_active_file_diff(),
        }
    }

    pub(super) fn toggle_line_comment(&mut self) {
        let Some(index) = self.active_tab else {
            return;
        };
        let Some(token) = self
            .tabs
            .get(index)
            .and_then(|tab| tab.language.line_comment())
        else {
            self.push_status(
                "Line comments are not available for this language",
                StatusKind::Info,
            );
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.toggle_line_comments(token)
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    pub(super) fn move_active_lines(&mut self, up: bool) {
        let Some(index) = self.active_tab else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.move_lines(up)
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    pub(super) fn duplicate_active_lines(&mut self) {
        let Some(index) = self.active_tab else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(index)
            && tab.doc.duplicate_lines()
        {
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
        }
    }

    pub(super) fn open_file_dialog(&mut self, _ctx: &Context) {
        let start = self.workspace_root().map(displayable_path).or_else(|| {
            self.active_tab_ref()
                .and_then(|tab| tab.doc.path())
                .and_then(Path::parent)
                .map(displayable_path)
        });
        if cfg!(windows) {
            if let Some(path) = crate::ui::platform::pick_file(start.as_deref()) {
                self.open_file(&path);
            }
        } else {
            self.dialog = Some(Dialog::path_prompt(
                palette::PathPurpose::OpenFile,
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
        }
    }

    pub(super) fn open_folder_dialog(&mut self, _ctx: &Context) {
        let start = self.workspace_root().map(displayable_path);
        if cfg!(windows) {
            if let Some(path) = crate::ui::platform::pick_folder(start.as_deref()) {
                self.start_open_folder(path);
            }
        } else {
            self.dialog = Some(Dialog::path_prompt(
                palette::PathPurpose::OpenFolder,
                start
                    .as_ref()
                    .map(|path| format!("{}{}", path.display(), std::path::MAIN_SEPARATOR))
                    .unwrap_or_default(),
            ));
            self.suppress_editor_input = true;
        }
    }

    fn open_palette(&mut self, mode: PaletteMode) {
        self.palette_overlay = Some(PaletteState::new(mode));
        self.context_menu = None;
        self.suppress_editor_input = true;
    }

    // ---------------------------------------------------------------------
    // Find / replace / go to line
    // ---------------------------------------------------------------------

    pub(super) fn open_find(&mut self, replace: bool) {
        let Some(tab) = self.active_tab_mut() else {
            self.push_status("Open a file before searching", StatusKind::Info);
            return;
        };
        let selected = tab.doc.selected_text();
        if !selected.is_empty() && !selected.contains('\n') && selected.chars().count() <= 200 {
            tab.find.query = selected;
        }
        tab.find.open = true;
        tab.find.replace_open = replace;
        tab.find.needs_focus = true;
        tab.find.invalidate();
        tab.find.refresh(&tab.doc);
        self.suppress_editor_input = true;
    }

    pub(super) fn close_find(&mut self, ctx: &Context) {
        if let Some(tab) = self.active_tab_mut() {
            tab.find.open = false;
            tab.find.replace_open = false;
            tab.find.needs_focus = false;
        }
        widgets::clear_text_focus(ctx);
    }

    pub(super) fn open_go_to_line(&mut self) {
        let Some(tab) = self.active_tab_ref() else {
            self.push_status("Open a file before jumping to a line", StatusKind::Info);
            return;
        };
        let line_count = tab.doc.line_count();
        self.dialog = Some(Dialog::GoToLine {
            input: String::new(),
            error: None,
            needs_focus: true,
            line_count,
        });
        self.suppress_editor_input = true;
    }

    pub(super) fn jump_to_line(&mut self, one_based_line: usize) -> Result<(), String> {
        let Some(tab) = self.active_tab_mut() else {
            return Err("No editor is open.".to_owned());
        };
        let line_count = tab.doc.line_count();
        if one_based_line == 0 || one_based_line > line_count {
            return Err(format!(
                "Line {one_based_line} is outside this file (1–{line_count})."
            ));
        }
        tab.doc
            .set_cursor(Position::new(one_based_line - 1, 0), false);
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Dialog and filesystem mutation handlers
    // ---------------------------------------------------------------------

    pub(super) fn handle_rename(&mut self, target: &Path, new_name: &str) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let new_name = validate_entry_name(new_name)?;
        let relative = target
            .strip_prefix(&root)
            .map_err(|_| "That item is outside the open folder.".to_owned())?;
        if relative.as_os_str().is_empty() {
            return Err("The workspace root cannot be renamed.".to_owned());
        }
        let new_path = workspace::rename_path(&root, relative, &new_name)
            .map_err(|error| error.to_string())?;
        let settings = self.settings.clone();
        for tab in &mut self.tabs {
            let Some(path) = tab.doc.path().map(Path::to_path_buf) else {
                continue;
            };
            let updated = if path == target {
                Some(new_path.clone())
            } else if path.starts_with(target) {
                path.strip_prefix(target)
                    .ok()
                    .map(|suffix| new_path.join(suffix))
            } else {
                None
            };
            if let Some(updated) = updated {
                tab.doc.update_path(updated.clone());
                tab.sync_after_path_change(&updated, &settings);
                tab.disk_stamp = FileStamp::read(&updated);
                tab.disk_conflict = false;
            }
        }
        let remapped: Vec<(PathBuf, PathBuf)> = self
            .expanded_dirs
            .iter()
            .filter(|path| *path == target || path.starts_with(target))
            .map(|path| {
                let updated = if path == target {
                    new_path.clone()
                } else {
                    path.strip_prefix(target)
                        .map(|suffix| new_path.join(suffix))
                        .unwrap_or_else(|_| path.clone())
                };
                (path.clone(), updated)
            })
            .collect();
        for (old, new) in remapped {
            self.expanded_dirs.remove(&old);
            self.expanded_dirs.insert(new);
        }
        if let Some(selected) = &self.selected_entry {
            if selected == target {
                self.selected_entry = Some(new_path.clone());
            } else if selected.starts_with(target)
                && let Ok(suffix) = selected.strip_prefix(target)
            {
                self.selected_entry = Some(new_path.join(suffix));
            }
        }
        self.persist_session();
        self.start_refresh();
        self.push_status("Renamed item", StatusKind::Success);
        Ok(())
    }

    pub(super) fn handle_delete(&mut self, target: &Path) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let relative = target
            .strip_prefix(&root)
            .map_err(|_| "That item is outside the open folder.".to_owned())?;
        if relative.as_os_str().is_empty() {
            return Err("The workspace root cannot be deleted.".to_owned());
        }
        let affected = |path: &Path| path == target || path.starts_with(target);
        if self
            .tabs
            .iter()
            .any(|tab| tab.doc.is_dirty() && tab.doc.path().is_some_and(affected))
        {
            return Err(
                "Save or close unsaved files inside that item before deleting it.".to_owned(),
            );
        }
        workspace::delete_path(&root, relative).map_err(|error| error.to_string())?;
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| tab.doc.path().is_some_and(affected))
            .map(|tab| tab.id)
            .collect();
        for id in ids {
            self.close_tab_by_id(id);
        }
        self.expanded_dirs
            .retain(|path| path != target && !path.starts_with(target));
        if self.selected_entry.as_deref().is_some_and(affected) {
            self.selected_entry = None;
        }
        self.start_refresh();
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "item".to_owned());
        self.push_status(format!("Deleted {name}"), StatusKind::Success);
        Ok(())
    }

    pub(super) fn handle_new_entry(
        &mut self,
        parent: &Path,
        is_dir: bool,
        raw_name: &str,
    ) -> Result<(), String> {
        let root = self
            .workspace_root()
            .ok_or_else(|| "No folder is open.".to_owned())?
            .to_path_buf();
        let name = validate_entry_name(raw_name)?;
        let parent_relative = parent
            .strip_prefix(&root)
            .map_err(|_| "That folder is outside the open workspace.".to_owned())?;
        let relative = parent_relative.join(&name);
        let created = if is_dir {
            workspace::create_dir(&root, &relative).map_err(|error| error.to_string())?
        } else {
            workspace::create_file(&root, &relative).map_err(|error| error.to_string())?
        };
        self.expanded_dirs.insert(parent.to_path_buf());
        self.selected_entry = Some(created.clone());
        self.start_refresh();
        if !is_dir {
            self.open_file(&created);
            self.push_status(format!("Created {name}"), StatusKind::Success);
        } else {
            self.push_status(format!("Created folder {name}"), StatusKind::Success);
        }
        Ok(())
    }

    /// Parent directory used when the explorer's "new file/folder" actions are
    /// triggered without a context menu.
    pub(super) fn new_entry_parent(&self) -> Option<PathBuf> {
        let workspace = self.workspace.as_ref()?;
        let root = workspace.index.root.clone();
        let Some(selected) = &self.selected_entry else {
            return Some(root);
        };
        if workspace.index.dirs.contains_key(selected) {
            Some(selected.clone())
        } else {
            selected
                .parent()
                .filter(|parent| parent.starts_with(&root))
                .map(Path::to_path_buf)
                .or(Some(root))
        }
    }

    // ---------------------------------------------------------------------
    // Frame
    // ---------------------------------------------------------------------

    fn compute_title(&self) -> String {
        let mut title = String::from("SnowEditor");
        if let Some(workspace) = &self.workspace {
            title.push_str(" — ");
            title.push_str(&workspace.index.root_name);
        }
        if let Some(tab) = self.active_tab_ref() {
            title.push_str(" — ");
            if tab.doc.is_dirty() {
                title.push_str("● ");
            }
            title.push_str(&tab.title);
        }
        title
    }
}

impl eframe::App for SnowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        self.window_maximized = ctx
            .input(|input| input.viewport().maximized)
            .unwrap_or(self.window_maximized);
        #[cfg(debug_assertions)]
        self.advance_fixture_screenshot(ctx);
        if self.applied_theme != self.settings.theme {
            apply_theme(ctx, self.settings.theme.palette());
            self.applied_theme = self.settings.theme;
        }

        self.poll_workspace_scan(ctx);
        self.advance_task(ctx);
        self.advance_git(ctx);
        self.advance_project_search(ctx);
        self.advance_project_replace(ctx);
        self.advance_file_watch(ctx);
        self.advance_auto_save(ctx);
        self.advance_draft_recovery(ctx);
        self.advance_tree_watch(ctx);
        self.prune_transient(ctx);

        if ctx.input(|input| input.viewport().close_requested()) && !self.closing_now {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.dialog.is_some()
                || self.palette_overlay.is_some()
                || self.context_menu.is_some()
            {
                // A close request while an overlay is open dismisses the topmost
                // overlay instead of being silently swallowed.
                if matches!(self.dialog, Some(Dialog::Unsaved { .. })) {
                    self.cancel_close_flow(ctx);
                } else if self.dialog.is_some() {
                    self.dismiss_dialog(ctx);
                } else if self.palette_overlay.is_some() {
                    self.palette_overlay = None;
                    widgets::clear_text_focus(ctx);
                } else {
                    self.context_menu = None;
                }
            } else if self.pending_close.is_none() {
                self.pending_close = Some(PendingClose::App);
                self.continue_app_close(ctx);
            }
        }

        self.handle_shortcuts(ctx);

        let palette = self.palette();
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.canvas))
            .show(ui, |ui| {
                self.show_root(ui);
            });

        self.handle_resize_edges(ctx);
        self.show_context_menu(ctx);
        self.show_find_overlay(ctx);
        self.show_palette_overlay(ctx);
        self.show_dialog(ctx);
        self.show_diff_overlay(ctx);
        self.show_toasts(ctx);

        let title = self.compute_title();
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        if self.scan_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        self.suppress_editor_input = false;
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let color = self.palette().canvas;
        [
            color.r() as f32 / 255.0,
            color.g() as f32 / 255.0,
            color.b() as f32 / 255.0,
            1.0,
        ]
    }
}

/// Apply tab width / spaces / colon-indent settings to a document based on its
/// language.
pub(super) fn apply_editor_settings(doc: &mut Document, language: Language, settings: &Settings) {
    doc.set_indent(settings.tab_width, !settings.insert_spaces);
    doc.set_colon_indent(matches!(language, Language::Python | Language::Yaml));
}

/// Reject empty names, path separators and traversal segments before calling
/// into the workspace layer (which repeats these checks defensively).
pub(super) fn validate_entry_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Enter a name.".to_owned());
    }
    if name == "." || name == ".." {
        return Err("`.` and `..` are not valid names.".to_owned());
    }
    if name.contains(['/', '\\', '\0']) {
        return Err("Names cannot contain path separators.".to_owned());
    }
    if name.chars().any(|character| character.is_control()) {
        return Err("Names cannot contain control characters.".to_owned());
    }
    if name.len() > 240 {
        return Err("That name is too long.".to_owned());
    }
    if cfg!(windows) && name.ends_with(['.', ' ']) {
        return Err("Windows file names cannot end with a space or period.".to_owned());
    }
    Ok(name.to_owned())
}

/// Remove the Windows `\\?\` verbatim prefix for display and recent-folder
/// storage. The canonical form is still used for all path identity checks.
pub(super) fn displayable_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Canonical identity for a file that may not exist yet.
fn canonical_file_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    path.to_path_buf()
}

pub(super) fn encode_shortcut(shortcut: &str) -> String {
    if cfg!(target_os = "macos") {
        shortcut.replace("Ctrl+", "⌘").replace("Alt+", "⌥")
    } else {
        shortcut.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_name_validation_rejects_traversal_and_separators() {
        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name("   ").is_err());
        assert!(validate_entry_name(".").is_err());
        assert!(validate_entry_name("..").is_err());
        assert!(validate_entry_name("a/b").is_err());
        assert!(validate_entry_name("a\\b").is_err());
        assert!(validate_entry_name("bad\0name").is_err());
        assert!(validate_entry_name("line\nbreak").is_err());
        assert_eq!(validate_entry_name("  main.rs  ").unwrap(), "main.rs");
        assert_eq!(validate_entry_name("notes 2.txt").unwrap(), "notes 2.txt");
    }

    #[test]
    fn displayable_path_strips_verbatim_prefix() {
        assert_eq!(
            displayable_path(Path::new(r"\\?\C:\work\snow")),
            PathBuf::from(r"C:\work\snow")
        );
        assert_eq!(
            displayable_path(Path::new(r"\\?\UNC\server\share\snow")),
            PathBuf::from(r"\\server\share\snow")
        );
        assert_eq!(
            displayable_path(Path::new("relative/path")),
            PathBuf::from("relative/path")
        );
    }

    #[test]
    fn shortcut_labels_are_platform_appropriate() {
        let label = encode_shortcut("Ctrl+Shift+P");
        if cfg!(target_os = "macos") {
            assert_eq!(label, "⌘Shift+P");
        } else {
            assert_eq!(label, "Ctrl+Shift+P");
        }
    }
}
