//! Core application state owned by [`SnowApp`]: the shared state types, layout
//! constants, the [`Tab`] model and small state accessors/messaging helpers.
//!
//! Behaviour that mutates this state lives in focused sibling modules
//! (`tabs`, `session`, `settings`, `workspace_sync`, `dispatch`). Types are
//! re-exported from [`crate::app`] so UI modules and `main.rs` keep their
//! existing import paths.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{Context, Rect};

use crate::config::Settings;
use crate::editor::{Document, Position};
use crate::syntax::{Highlighter, Language};
use crate::tasks::config::TaskConfig;
use crate::ui::theme::{Palette, ThemeKind};
use crate::workspace::watch::FileStamp;
use crate::workspace::{WorkspaceError, WorkspaceIndex};

use super::commands::CommandId;
use super::diff_view::DiffView;
use super::editor_view::{FindState, HighlightCache};
use super::explorer::{ContextMenuState, ProjectSearchState};
use super::git_view::GitState;
use super::lsp::LspState;
use super::output::TaskPanel;
use super::palette::{Dialog, PaletteState};

#[cfg(debug_assertions)]
use super::fixture::{FixtureLspAction, FixtureScreenshot};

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

#[derive(Default)]
pub struct ShortcutEditorState {
    pub capture: Option<CommandId>,
    pub message: Option<String>,
}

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
    pub(super) rx: Receiver<Result<WorkspaceIndex, WorkspaceError>>,
    pub(super) kind: ScanKind,
    pub(super) requested: PathBuf,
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
    pub(super) fn new(id: u64, mut doc: Document, title: String, settings: &Settings) -> Self {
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

/// Owns all long-lived application state. Every field is visible inside
/// `crate::app` (`pub(super)` here means `pub(in crate::app)`) because the UI
/// submodules read and update application state directly rather than through a
/// controller layer.
pub struct SnowApp {
    pub(super) settings: Settings,
    pub(super) applied_theme: ThemeKind,
    pub(super) workspace: Option<WorkspaceState>,
    pub(super) expanded_dirs: HashSet<PathBuf>,
    pub(super) scan_job: Option<ScanJob>,
    /// A refresh requested while an Open scan was still running; it runs once
    /// the Open completes so the new folder is not left stale.
    pub(super) refresh_after_open: bool,
    pub(super) workspace_generation: u64,
    pub(super) active_activity: Activity,
    pub(super) sidebar_visible: bool,
    pub(super) selected_entry: Option<PathBuf>,
    pub(super) context_menu: Option<ContextMenuState>,
    pub(super) tabs: Vec<Tab>,
    pub(super) active_tab: Option<usize>,
    pub(super) next_tab_id: u64,
    pub(super) next_untitled: u32,
    pub(super) palette_overlay: Option<PaletteState>,
    pub(super) dialog: Option<Dialog>,
    pub(super) diff_view: Option<DiffView>,
    pub(super) search: ProjectSearchState,
    pub(super) git: GitState,
    pub(super) task: TaskPanel,
    pub(super) task_config: TaskConfig,
    pub(super) lsp: LspState,
    pub(super) shortcut_editor: ShortcutEditorState,
    pub(super) toasts: Vec<Toast>,
    pub(super) status: Option<StatusMessage>,
    pub(super) pending_close: Option<PendingClose>,
    pub(super) discard_on_close: HashSet<u64>,
    pub(super) closing_now: bool,
    pub(super) window_maximized: bool,
    /// Rectangle of the editor canvas in screen coordinates, used to anchor
    /// the floating find widget.
    pub(super) editor_rect: Rect,
    pub(super) suppress_editor_input: bool,
    pub(super) last_title: String,
    pub(super) last_disk_poll: Instant,
    pub(super) tree_watch: Vec<(PathBuf, FileStamp)>,
    pub(super) last_tree_poll: Instant,
    pub(super) auto_save_last: Instant,
    pub(super) draft_recovery: bool,
    pub(super) saved_drafts: Vec<crate::config::drafts::Draft>,
    pub(super) last_draft_flush: Instant,
    pub(super) draft_write_failed: bool,
    #[cfg(debug_assertions)]
    pub(super) fixture_screenshot: Option<FixtureScreenshot>,
    /// Debug-only: trigger an LSP interaction once the server is ready so
    /// screenshots can capture diagnostics/hover/completion/formatting.
    #[cfg(debug_assertions)]
    pub(super) fixture_lsp: Option<FixtureLspAction>,
    #[cfg(debug_assertions)]
    pub(super) fixture_lsp_ready: Option<Instant>,
}

impl SnowApp {
    // ---------------------------------------------------------------------
    // State accessors
    // ---------------------------------------------------------------------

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

    pub(super) fn push_status(&mut self, message: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: message.into(),
            kind,
            created: Instant::now(),
        });
    }

    pub(super) fn prune_transient(&mut self, ctx: &Context) {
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
}

/// Apply tab width / spaces / colon-indent settings to a document based on its
/// language.
pub(super) fn apply_editor_settings(doc: &mut Document, language: Language, settings: &Settings) {
    doc.set_indent(settings.tab_width, !settings.insert_spaces);
    doc.set_colon_indent(matches!(language, Language::Python | Language::Yaml));
}
