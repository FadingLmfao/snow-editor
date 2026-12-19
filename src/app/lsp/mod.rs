//! Language Server Protocol integration for the application shell.
//!
//! [`crate::lsp`] owns the protocol, process and session lifecycle; this module
//! is the application side: it synchronises open tabs as LSP documents, routes
//! requests/responses into UI state (completion, hover, definition, formatting
//! and diagnostics), and exposes the commands the palette/shortcuts dispatch to.
//!
//! Data flow:
//! - Each frame `advance_lsp` syncs the configured service with `settings.json`
//!   and the open workspace, sends pending document changes, polls server
//!   events/responses and updates hover/completion state.
//! - The editor view records the caret screen rectangle and the hovered text
//!   position in [`LspState`]; `editor_view::lsp_overlays` paints the completion
//!   and hover cards and consumes popup navigation keys.
//! - Pure coordinate conversion and edit application live in `edits.rs`, which
//!   delegates to the editor model's `position` boundary.
//!
//! Diagnostics are owned by `lsp::LspService` and read on demand; the editor
//! paints inline squiggles/gutter markers from converted spans.

mod edits;
mod formatting;

pub(in crate::app) use edits::DiagnosticSpan;
use edits::{
    apply_edits, completion_edits, diagnostic_spans, position_to_lsp, range_to_positions,
    span_contains,
};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{Context, Pos2, Rect, pos2};

use crate::editor::Position;
use crate::lsp::{
    self, CompletionItem, Diagnostic, DiagnosticSeverity, Hover, LocationLink, LspFeature,
    LspServerConfig, LspService, LspSettings, MessageLevel, PositionEncoding, ServerState,
    ServiceEvent, TextEdit,
};

use super::state::{SnowApp, StatusKind, Tab, ToastKind};

/// How long the pointer must rest over a token before hover is requested.
const HOVER_DELAY: Duration = Duration::from_millis(450);
/// Stop showing a loading hover after this long without a server response; the
/// request keeps running and fills the card if it arrives while it is open.
const HOVER_PENDING_TIMEOUT: Duration = Duration::from_secs(6);
/// Document changes are coalesced for this long before `didChange` is sent.
const CHANGE_DEBOUNCE: Duration = Duration::from_millis(120);
/// Completion re-requests while typing are debounced for this long.
const COMPLETION_DEBOUNCE: Duration = Duration::from_millis(70);
/// Maximum number of completion rows visible at once.
pub(in crate::app) const COMPLETION_VISIBLE_ROWS: usize = 9;

/// Semantic tone for a settings-panel server status row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum LspStatusTone {
    Ready,
    Busy,
    Error,
    Muted,
}

/// One row in the settings panel's language-server status list.
#[derive(Clone, Debug)]
pub(in crate::app) struct LspStatusLine {
    pub language: String,
    pub detail: String,
    pub tone: LspStatusTone,
}

/// Text position under the pointer, recorded by the editor render pass for
/// hover dwell detection.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct HoverTarget {
    pub tab_id: u64,
    pub position: Position,
    pub pointer: Pos2,
}

/// A Ctrl/Cmd+click on the editor text, recorded by the render pass and handled
/// on the next frame as a go-to-definition request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct DefinitionClick {
    pub tab_id: u64,
    pub position: Position,
}

/// The completion list shown above the editor.
pub(in crate::app) struct CompletionPopup {
    pub tab_id: u64,
    pub items: Vec<CompletionItem>,
    pub selected: usize,
    pub pending: bool,
    /// Request token; responses for older requests are ignored.
    pub token: u64,
}

/// The hover card shown near the pointer or caret.
pub(in crate::app) struct HoverPopup {
    pub tab_id: u64,
    /// Document position the hover applies to.
    pub anchor: Position,
    /// Preferred screen anchor (pointer or caret centre).
    pub screen_anchor: Pos2,
    pub hover: Option<Hover>,
    /// Diagnostics at the anchor position, shown above the server hover.
    pub diagnostics: Vec<Diagnostic>,
    pub pending: bool,
    /// Keyboard-triggered hovers stay open until dismissed; mouse hovers close
    /// when the pointer leaves the token and the card.
    pub persistent: bool,
    pub token: u64,
    /// Screen rectangle of the rendered card, set by the overlay so the
    /// controller can keep the card open while the pointer is over it.
    pub popup_rect: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServiceKey {
    enabled: bool,
    root: Option<PathBuf>,
    servers: BTreeMap<String, LspServerConfig>,
}

struct TrackedDoc {
    path: PathBuf,
    version: u64,
    pending: Option<PendingChange>,
}

struct PendingChange {
    since: Instant,
}

struct TypingWatch {
    tab_id: u64,
    version: u64,
}

struct CompletionWatch {
    tab_id: u64,
    version: u64,
    cursor: Position,
    dirty_at: Option<Instant>,
}

#[derive(Clone)]
struct HoverDwell {
    tab_id: u64,
    position: Position,
    pointer: Pos2,
    since: Instant,
    requested: bool,
}

enum PendingKind {
    Completion {
        receiver: Receiver<Result<Vec<CompletionItem>, String>>,
        popup_token: u64,
        manual: bool,
    },
    Hover {
        receiver: Receiver<Result<Option<Hover>, String>>,
        popup_token: u64,
        persistent: bool,
    },
    Definition {
        receiver: Receiver<Result<Vec<LocationLink>, String>>,
        announce: bool,
    },
    Formatting {
        receiver: Receiver<Result<Vec<TextEdit>, String>>,
        version: u64,
    },
}

struct PendingOp {
    tab_id: u64,
    path: PathBuf,
    kind: PendingKind,
}

enum PendingOutcome {
    Completion(Result<Vec<CompletionItem>, String>),
    Hover(Result<Option<Hover>, String>),
    Definition(Result<Vec<LocationLink>, String>),
    Formatting(Result<Vec<TextEdit>, String>),
}

/// Application-side LSP state, owned by [`SnowApp`].
///
/// UI-facing fields (`completion`, `hover`, `caret_rect`, `hover_target`,
/// `definition_click`) are read/written by the editor view; everything else is
/// private to this module and `super`.
#[derive(Default)]
pub(in crate::app) struct LspState {
    service: Option<LspService>,
    active_key: Option<ServiceKey>,
    tracked: BTreeMap<u64, TrackedDoc>,
    typing_watch: Option<TypingWatch>,
    completion_watch: Option<CompletionWatch>,
    hover_dwell: Option<HoverDwell>,
    hover_started: Option<Instant>,
    pending: Vec<PendingOp>,
    request_seq: u64,
    pub(in crate::app) completion: Option<CompletionPopup>,
    pub(in crate::app) hover: Option<HoverPopup>,
    /// Screen rectangle of the active tab's caret, recorded during rendering.
    pub(in crate::app) caret_rect: Option<Rect>,
    /// Editor position under the pointer, recorded during rendering.
    pub(in crate::app) hover_target: Option<HoverTarget>,
    /// Ctrl/Cmd+click target recorded during rendering.
    pub(in crate::app) definition_click: Option<DefinitionClick>,
}

impl LspState {
    /// Whether a language server is initialised and ready for `path`.
    #[cfg(debug_assertions)]
    pub(in crate::app) fn is_ready_for(&self, path: &Path) -> bool {
        self.service
            .as_ref()
            .is_some_and(|service| service.is_ready(path))
    }

    /// Diagnostics published for `tab`'s file, if any.
    pub(in crate::app) fn diagnostics_for(&self, tab: &Tab) -> &[Diagnostic] {
        let Some(path) = tab.doc.path() else {
            return &[];
        };
        self.service
            .as_ref()
            .and_then(|service| service.diagnostics_for(path))
            .unwrap_or(&[])
    }

    /// Position encoding negotiated for `tab`'s server (UTF-16 until known).
    pub(in crate::app) fn encoding_for(&self, tab: &Tab) -> PositionEncoding {
        match (&self.service, tab.doc.path()) {
            (Some(service), Some(path)) => service.position_encoding_for(path),
            _ => PositionEncoding::Utf16,
        }
    }

    /// Diagnostics converted to editor positions for rendering/navigation.
    pub(in crate::app) fn diagnostic_spans_for(&self, tab: &Tab) -> Vec<DiagnosticSpan> {
        let diagnostics = self.diagnostics_for(tab);
        if diagnostics.is_empty() {
            return Vec::new();
        }
        diagnostic_spans(&tab.doc, diagnostics, self.encoding_for(tab))
    }

    /// `(errors, warnings)` counts for the editor header chip.
    pub(in crate::app) fn diagnostic_counts_for(&self, tab: &Tab) -> (usize, usize) {
        let mut errors = 0usize;
        let mut warnings = 0usize;
        for diagnostic in self.diagnostics_for(tab) {
            match diagnostic.severity.unwrap_or(DiagnosticSeverity::Error) {
                DiagnosticSeverity::Error => errors += 1,
                DiagnosticSeverity::Warning => warnings += 1,
                DiagnosticSeverity::Information | DiagnosticSeverity::Hint => {}
            }
        }
        (errors, warnings)
    }

    /// Diagnostics whose range covers `position` (used for hover cards).
    pub(in crate::app) fn diagnostics_at(&self, tab: &Tab, position: Position) -> Vec<Diagnostic> {
        let diagnostics = self.diagnostics_for(tab);
        if diagnostics.is_empty() {
            return Vec::new();
        }
        let encoding = self.encoding_for(tab);
        diagnostics
            .iter()
            .filter(|diagnostic| {
                let span = DiagnosticSpan {
                    start: range_to_positions(&tab.doc, diagnostic.range, encoding).0,
                    end: range_to_positions(&tab.doc, diagnostic.range, encoding).1,
                    severity: diagnostic.severity.unwrap_or(DiagnosticSeverity::Error),
                };
                span_contains(&span, position)
            })
            .cloned()
            .collect()
    }

    fn reset(&mut self) {
        self.tracked.clear();
        self.pending.clear();
        self.typing_watch = None;
        self.completion_watch = None;
        self.hover_dwell = None;
        self.hover_started = None;
        self.completion = None;
        self.hover = None;
        self.hover_target = None;
        self.definition_click = None;
        self.caret_rect = None;
    }
}

impl SnowApp {
    /// Dismiss transient LSP popups (completion/hover); used when another
    /// overlay takes input or a command starts.
    pub(super) fn lsp_dismiss_popups(&mut self) {
        self.lsp.completion = None;
        self.lsp.hover = None;
        self.lsp.completion_watch = None;
        self.lsp.hover_dwell = None;
        self.lsp.hover_started = None;
    }

    // ---------------------------------------------------------------------
    // Per-frame coordination
    // ---------------------------------------------------------------------

    /// Advance the LSP integration: sync service/settings, send document
    /// changes, poll server events and responses, and update popup state.
    pub(super) fn advance_lsp(&mut self, ctx: &Context) {
        self.lsp_sync_service();
        self.lsp_poll_events();
        self.lsp_drain_pending();
        self.lsp_sync_documents();
        self.lsp_process_definition_click();
        if self.lsp_overlays_open() {
            self.lsp_dismiss_popups();
        } else {
            self.lsp_advance_completion(ctx);
            self.lsp_advance_typing();
            self.lsp_advance_hover(ctx);
        }
        self.lsp_schedule_repaint(ctx);
        #[cfg(debug_assertions)]
        self.advance_fixture_lsp();
    }

    fn lsp_overlays_open(&self) -> bool {
        self.dialog.is_some()
            || self.palette_overlay.is_some()
            || self.context_menu.is_some()
            || self.diff_view.is_some()
    }

    /// Sync the service with the current workspace root and LSP settings.
    fn lsp_sync_service(&mut self) {
        let root = self.workspace_root().map(Path::to_path_buf);
        let settings = LspSettings {
            enabled: self.settings.lsp_enabled,
            format_on_save: self.settings.lsp_format_on_save,
            servers: self.settings.lsp_servers.clone(),
        };
        let key = ServiceKey {
            enabled: settings.enabled,
            root: root.clone(),
            servers: settings.servers.clone(),
        };
        if self.lsp.service.is_none() {
            self.lsp.service = Some(LspService::new(settings, root));
            self.lsp.active_key = Some(key);
            return;
        }
        if self.lsp.active_key.as_ref() != Some(&key) {
            if let Some(service) = &mut self.lsp.service {
                service.update_settings(settings, root);
            }
            self.lsp.active_key = Some(key);
            self.lsp.reset();
        }
    }

    /// Called by the settings panel after an LSP preference changes so the
    /// service stops/starts promptly instead of waiting for the next frame.
    pub(super) fn lsp_settings_changed(&mut self) {
        self.lsp_sync_service();
        self.lsp_poll_events();
        self.lsp_drain_pending();
        self.lsp_sync_documents();
    }

    /// Restart every language server and reopen the currently tracked files on
    /// the next frame.
    pub(super) fn restart_language_servers(&mut self) {
        if let Some(service) = &mut self.lsp.service {
            service.restart();
        }
        self.lsp.active_key = None;
        self.lsp.reset();
        if self.settings.lsp_enabled {
            self.push_status("Restarting language servers…", StatusKind::Info);
        } else {
            self.push_status("Language servers are disabled", StatusKind::Info);
        }
    }

    /// Status rows for the settings panel.
    pub(super) fn lsp_status_lines(&self) -> Vec<LspStatusLine> {
        let Some(service) = &self.lsp.service else {
            return Vec::new();
        };
        service
            .statuses()
            .into_iter()
            .map(|status| {
                let (tone, detail) = match status.state {
                    ServerState::Ready => (
                        LspStatusTone::Ready,
                        format!("running · {}", status.command),
                    ),
                    ServerState::Starting => {
                        (LspStatusTone::Busy, format!("starting {}…", status.command))
                    }
                    ServerState::Failed => (LspStatusTone::Error, status.detail),
                    ServerState::Unavailable => (LspStatusTone::Muted, status.detail),
                };
                LspStatusLine {
                    language: status.label,
                    detail,
                    tone,
                }
            })
            .collect()
    }

    fn lsp_poll_events(&mut self) {
        let events = self
            .lsp
            .service
            .as_mut()
            .map(LspService::poll_events)
            .unwrap_or_default();
        for event in events {
            match event {
                ServiceEvent::Diagnostics { path } => {
                    self.lsp_refresh_hover_diagnostics(&path);
                }
                ServiceEvent::Message { level, message } => {
                    let message = message.trim().to_owned();
                    if message.is_empty() {
                        continue;
                    }
                    match level {
                        MessageLevel::Error => self.push_toast(ToastKind::Error, message),
                        MessageLevel::Warning => self.push_toast(ToastKind::Warning, message),
                        MessageLevel::Info => self.push_status(message, StatusKind::Info),
                        MessageLevel::Log => {}
                    }
                }
                ServiceEvent::ServerExited {
                    language_id,
                    detail,
                } => {
                    let failed = self.lsp.service.as_ref().is_some_and(|service| {
                        service
                            .statuses()
                            .iter()
                            .any(|s| s.language_id == language_id && s.state == ServerState::Failed)
                    });
                    if failed {
                        self.push_toast(
                            ToastKind::Error,
                            format!(
                                "{} language server stopped: {detail}",
                                lsp::language_label(&language_id)
                            ),
                        );
                    }
                }
            }
        }
    }

    fn lsp_drain_pending(&mut self) {
        let pending = std::mem::take(&mut self.lsp.pending);
        let mut remaining = Vec::with_capacity(pending.len());
        for op in pending {
            let outcome = match &op.kind {
                PendingKind::Completion { receiver, .. } => {
                    receiver.try_recv().map(PendingOutcome::Completion)
                }
                PendingKind::Hover { receiver, .. } => {
                    receiver.try_recv().map(PendingOutcome::Hover)
                }
                PendingKind::Definition { receiver, .. } => {
                    receiver.try_recv().map(PendingOutcome::Definition)
                }
                PendingKind::Formatting { receiver, .. } => {
                    receiver.try_recv().map(PendingOutcome::Formatting)
                }
            };
            match outcome {
                Ok(value) => self.lsp_handle_outcome(op, value),
                Err(TryRecvError::Empty) => remaining.push(op),
                Err(TryRecvError::Disconnected) => {
                    let value = match op.kind {
                        PendingKind::Completion { .. } => PendingOutcome::Completion(Err(
                            "the language server connection closed".to_owned(),
                        )),
                        PendingKind::Hover { .. } => PendingOutcome::Hover(Err(
                            "the language server connection closed".to_owned(),
                        )),
                        PendingKind::Definition { .. } => PendingOutcome::Definition(Err(
                            "the language server connection closed".to_owned(),
                        )),
                        PendingKind::Formatting { .. } => PendingOutcome::Formatting(Err(
                            "the language server connection closed".to_owned(),
                        )),
                    };
                    self.lsp_handle_outcome(op, value);
                }
            }
        }
        self.lsp.pending = remaining;
    }

    fn lsp_handle_outcome(&mut self, op: PendingOp, outcome: PendingOutcome) {
        match (op.kind, outcome) {
            (
                PendingKind::Completion {
                    popup_token,
                    manual,
                    ..
                },
                PendingOutcome::Completion(result),
            ) => {
                let is_current = self
                    .lsp
                    .completion
                    .as_ref()
                    .is_some_and(|popup| popup.token == popup_token);
                if !is_current {
                    return;
                }
                match result {
                    Ok(items) if items.is_empty() => {
                        self.lsp.completion = None;
                        self.lsp.completion_watch = None;
                        if manual {
                            self.push_status(
                                "No completions are available at this position",
                                StatusKind::Info,
                            );
                        }
                    }
                    Ok(items) => {
                        let selected = items.iter().position(|item| item.preselect).unwrap_or(0);
                        self.lsp.completion = Some(CompletionPopup {
                            tab_id: op.tab_id,
                            items,
                            selected,
                            pending: false,
                            token: popup_token,
                        });
                    }
                    Err(error) => {
                        self.lsp.completion = None;
                        self.lsp.completion_watch = None;
                        if manual {
                            self.push_status(
                                format!("Completion failed: {error}"),
                                StatusKind::Error,
                            );
                        }
                    }
                }
            }
            (
                PendingKind::Hover {
                    popup_token,
                    persistent,
                    ..
                },
                PendingOutcome::Hover(result),
            ) => {
                let matches = self
                    .lsp
                    .hover
                    .as_ref()
                    .is_some_and(|popup| popup.token == popup_token);
                if !matches {
                    return;
                }
                match result {
                    Ok(hover) => {
                        let has_content = hover.as_ref().is_some_and(|hover| {
                            hover.contents.iter().any(|c| !c.text.trim().is_empty())
                        });
                        if let Some(popup) = &mut self.lsp.hover {
                            popup.hover = hover.filter(|_| has_content);
                            popup.pending = false;
                        }
                        let empty = self.lsp.hover.as_ref().is_some_and(|popup| {
                            popup.hover.is_none() && popup.diagnostics.is_empty()
                        });
                        if empty {
                            self.lsp.hover = None;
                            if persistent {
                                self.push_status("No hover information here", StatusKind::Info);
                            }
                        }
                    }
                    Err(error) => {
                        let has_diagnostics = self
                            .lsp
                            .hover
                            .as_ref()
                            .is_some_and(|popup| !popup.diagnostics.is_empty());
                        if has_diagnostics {
                            if let Some(popup) = &mut self.lsp.hover {
                                popup.pending = false;
                            }
                        } else {
                            self.lsp.hover = None;
                            if persistent {
                                self.push_status(
                                    format!("Hover failed: {error}"),
                                    StatusKind::Error,
                                );
                            }
                        }
                    }
                }
            }
            (PendingKind::Definition { announce, .. }, PendingOutcome::Definition(result)) => {
                match result {
                    Ok(links) => match links.first() {
                        Some(link) => self.lsp_jump_to_link(link),
                        None => self.push_status("No definition found", StatusKind::Info),
                    },
                    Err(error) => {
                        if announce {
                            self.push_status(
                                format!("Go to definition failed: {error}"),
                                StatusKind::Error,
                            );
                        }
                    }
                }
            }
            (PendingKind::Formatting { version, .. }, PendingOutcome::Formatting(result)) => {
                self.lsp_finish_formatting(op.tab_id, &op.path, version, result);
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------------
    // Document synchronisation
    // ---------------------------------------------------------------------

    fn lsp_sync_documents(&mut self) {
        let tabs: Vec<(u64, Option<PathBuf>, u64)> = self
            .tabs
            .iter()
            .map(|tab| {
                (
                    tab.id,
                    tab.doc.path().map(Path::to_path_buf),
                    tab.doc.version(),
                )
            })
            .collect();

        // Close documents whose tab disappeared or whose file path changed
        // (Save As / rename); the new path is opened below.
        let mut close: Vec<(u64, PathBuf)> = Vec::new();
        for (tab_id, tracked) in &self.lsp.tracked {
            let current = tabs
                .iter()
                .find(|(id, _, _)| id == tab_id)
                .and_then(|(_, path, _)| path.as_ref());
            if current != Some(&tracked.path) {
                close.push((*tab_id, tracked.path.clone()));
            }
        }
        for (tab_id, path) in close {
            if let Some(service) = &mut self.lsp.service {
                service.close_document(&path);
            }
            self.lsp.tracked.remove(&tab_id);
            self.lsp_close_popups_for(tab_id);
        }

        if !self.settings.lsp_enabled {
            return;
        }
        let now = Instant::now();
        for (tab_id, path, version) in tabs {
            let Some(path) = path else {
                continue;
            };
            let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
                continue;
            };
            match self.lsp.tracked.remove(&tab_id) {
                None => {
                    let text = self.tabs[index].doc.text().to_owned();
                    if let Some(service) = &mut self.lsp.service {
                        service.open_document(&path, text, version as i64);
                    }
                    self.lsp.tracked.insert(
                        tab_id,
                        TrackedDoc {
                            path,
                            version,
                            pending: None,
                        },
                    );
                }
                Some(mut tracked) if tracked.path == path => {
                    if version != tracked.version {
                        let since = tracked
                            .pending
                            .as_ref()
                            .map_or(now, |pending| pending.since);
                        if now.duration_since(since) >= CHANGE_DEBOUNCE {
                            let text = self.tabs[index].doc.text().to_owned();
                            if let Some(service) = &mut self.lsp.service {
                                service.change_document(&path, text, version as i64);
                            }
                            tracked.version = version;
                            tracked.pending = None;
                        } else {
                            tracked.pending = Some(PendingChange { since });
                        }
                    } else {
                        tracked.pending = None;
                    }
                    self.lsp.tracked.insert(tab_id, tracked);
                }
                Some(old) => {
                    // Path changed between frames (e.g. a rename applied after
                    // the close pass): close the old URI and open the new one.
                    if let Some(service) = &mut self.lsp.service {
                        service.close_document(&old.path);
                    }
                    let text = self.tabs[index].doc.text().to_owned();
                    if let Some(service) = &mut self.lsp.service {
                        service.open_document(&path, text, version as i64);
                    }
                    self.lsp.tracked.insert(
                        tab_id,
                        TrackedDoc {
                            path,
                            version,
                            pending: None,
                        },
                    );
                }
            }
        }
    }

    /// Send the tab's current text immediately (before a request or save) so
    /// LSP positions match the editor buffer.
    fn lsp_flush_tab(&mut self, tab_id: u64) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            return;
        };
        let version = self.tabs[index].doc.version();
        let text = self.tabs[index].doc.text().to_owned();
        let LspState {
            service,
            tracked: docs,
            ..
        } = &mut self.lsp;
        let Some(service) = service else {
            return;
        };
        match docs.remove(&tab_id) {
            Some(mut tracked) if tracked.path == path => {
                if tracked.version != version {
                    service.change_document(&path, text, version as i64);
                    tracked.version = version;
                }
                tracked.pending = None;
                docs.insert(tab_id, tracked);
            }
            other => {
                if let Some(old) = other {
                    service.close_document(&old.path);
                }
                service.open_document(&path, text, version as i64);
                docs.insert(
                    tab_id,
                    TrackedDoc {
                        path,
                        version,
                        pending: None,
                    },
                );
            }
        }
    }

    pub(super) fn lsp_close_tab(&mut self, tab_id: u64) {
        if let Some(tracked) = self.lsp.tracked.remove(&tab_id)
            && let Some(service) = &mut self.lsp.service
        {
            service.close_document(&tracked.path);
        }
        self.lsp_close_popups_for(tab_id);
    }

    fn lsp_close_popups_for(&mut self, tab_id: u64) {
        if self
            .lsp
            .completion
            .as_ref()
            .is_some_and(|popup| popup.tab_id == tab_id)
        {
            self.lsp.completion = None;
            self.lsp.completion_watch = None;
        }
        if self
            .lsp
            .hover
            .as_ref()
            .is_some_and(|popup| popup.tab_id == tab_id)
        {
            self.lsp.hover = None;
        }
        if self
            .lsp
            .hover_dwell
            .as_ref()
            .is_some_and(|dwell| dwell.tab_id == tab_id)
        {
            self.lsp.hover_dwell = None;
        }
    }

    /// Re-send a tab's text after a revert/external reload replaced the
    /// document, so the server does not keep analysing the old buffer.
    pub(super) fn lsp_resync_tab(&mut self, tab_id: u64) {
        // Reloaded documents can reuse an earlier version number.
        self.lsp
            .pending
            .retain(|op| op.tab_id != tab_id || !matches!(op.kind, PendingKind::Formatting { .. }));
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            return;
        };
        let version = self.tabs[index].doc.version();
        let text = self.tabs[index].doc.text().to_owned();
        if let Some(service) = &mut self.lsp.service {
            service.change_document(&path, text, version as i64);
        }
        if let Some(tracked) = self.lsp.tracked.get_mut(&tab_id) {
            tracked.version = version;
            tracked.pending = None;
        }
    }

    /// Notify the server that a tab was saved (after the write to disk).
    pub(super) fn lsp_on_saved(&mut self, index: usize) {
        if !self.settings.lsp_enabled {
            return;
        }
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let Some(path) = tab.doc.path().map(Path::to_path_buf) else {
            return;
        };
        let tab_id = tab.id;
        self.lsp_flush_tab(tab_id);
        if let Some(service) = &mut self.lsp.service {
            service.save_document(&path);
        }
    }

    // ---------------------------------------------------------------------
    // Hover / completion popup state
    // ---------------------------------------------------------------------

    fn lsp_advance_typing(&mut self) {
        let Some(index) = self.active_tab else {
            self.lsp.typing_watch = None;
            return;
        };
        let tab_id = self.tabs[index].id;
        let version = self.tabs[index].doc.version();
        let previous = self
            .lsp
            .typing_watch
            .replace(TypingWatch { tab_id, version });
        let Some(previous) = previous else {
            return;
        };
        if previous.tab_id != tab_id || previous.version == version {
            return;
        }
        if self.lsp.completion.is_some() || self.lsp_overlays_open() || self.suppress_editor_input {
            return;
        }
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            return;
        };
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Completion);
        if !ready || !supports {
            return;
        }
        let triggers = self
            .lsp
            .service
            .as_ref()
            .map(|service| service.trigger_characters(&path))
            .unwrap_or_default();
        if triggers.is_empty() {
            return;
        }
        let cursor = self.tabs[index].doc.cursor();
        if cursor.column == 0 {
            return;
        }
        let Some(character) = self.tabs[index]
            .doc
            .line(cursor.line)
            .chars()
            .nth(cursor.column - 1)
        else {
            return;
        };
        let character = character.to_string();
        if triggers.iter().any(|trigger| trigger == &character) {
            self.lsp_request_completion(tab_id, false);
        }
    }

    fn lsp_advance_completion(&mut self, _ctx: &Context) {
        let Some(index) = self.active_tab else {
            self.lsp.completion = None;
            self.lsp.completion_watch = None;
            return;
        };
        let tab_id = self.tabs[index].id;
        let version = self.tabs[index].doc.version();
        let cursor = self.tabs[index].doc.cursor();
        let Some(popup) = &self.lsp.completion else {
            self.lsp.completion_watch = None;
            return;
        };
        if popup.tab_id != tab_id {
            self.lsp.completion = None;
            self.lsp.completion_watch = None;
            return;
        }
        let now = Instant::now();
        let Some(watch) = &self.lsp.completion_watch else {
            self.lsp.completion_watch = Some(CompletionWatch {
                tab_id,
                version,
                cursor,
                dirty_at: None,
            });
            return;
        };
        if watch.tab_id != tab_id {
            self.lsp.completion_watch = Some(CompletionWatch {
                tab_id,
                version,
                cursor,
                dirty_at: None,
            });
            return;
        }
        if watch.version != version {
            let dirty_at = watch.dirty_at.unwrap_or(now);
            self.lsp.completion_watch = Some(CompletionWatch {
                tab_id,
                version,
                cursor,
                dirty_at: Some(dirty_at),
            });
        } else if watch.cursor != cursor {
            self.lsp.completion = None;
            self.lsp.completion_watch = None;
        } else if let Some(dirty_at) = watch.dirty_at
            && now.duration_since(dirty_at) >= COMPLETION_DEBOUNCE
        {
            self.lsp_request_completion(tab_id, false);
        }
    }

    fn lsp_advance_hover(&mut self, ctx: &Context) {
        let now = Instant::now();
        let pointer = ctx.input(|input| input.pointer.hover_pos());
        let primary_pressed = ctx.input(|input| input.pointer.primary_pressed());
        if primary_pressed
            && let Some(popup) = &self.lsp.hover
            && pointer
                .is_some_and(|pointer| !popup.popup_rect.is_some_and(|rect| rect.contains(pointer)))
        {
            self.lsp.hover = None;
        }
        let active_id = self.active_tab_ref().map(|tab| tab.id);
        if let Some(popup) = &self.lsp.hover
            && Some(popup.tab_id) != active_id
        {
            self.lsp.hover = None;
        }

        let target = self.lsp.hover_target;
        if let Some(popup) = &self.lsp.hover
            && popup.pending
            && self
                .lsp
                .hover_started
                .is_some_and(|started| started.elapsed() >= HOVER_PENDING_TIMEOUT)
        {
            let persistent = popup.persistent;
            let has_content = popup.hover.is_some() || !popup.diagnostics.is_empty();
            if has_content {
                if let Some(popup) = &mut self.lsp.hover {
                    popup.pending = false;
                }
            } else {
                self.lsp.hover = None;
                if persistent {
                    self.push_status("Hover request timed out", StatusKind::Info);
                }
            }
        }
        let Some(target) = target else {
            if let Some(popup) = &self.lsp.hover {
                let over_popup = pointer.is_some_and(|pointer| {
                    popup.popup_rect.is_some_and(|rect| rect.contains(pointer))
                });
                if !popup.persistent && !over_popup {
                    self.lsp.hover = None;
                    self.lsp.hover_dwell = None;
                }
            } else {
                self.lsp.hover_dwell = None;
            }
            return;
        };
        if Some(target.tab_id) != active_id || self.tabs.iter().all(|tab| tab.id != target.tab_id) {
            self.lsp.hover_dwell = None;
            return;
        }
        let reset = match &self.lsp.hover_dwell {
            Some(dwell) => {
                dwell.tab_id != target.tab_id
                    || dwell.position != target.position
                    || dwell.pointer.distance(target.pointer) > 2.5
            }
            None => true,
        };
        let dwell = if reset {
            let dwell = HoverDwell {
                tab_id: target.tab_id,
                position: target.position,
                pointer: target.pointer,
                since: now,
                requested: false,
            };
            self.lsp.hover_dwell = Some(dwell.clone());
            dwell
        } else {
            self.lsp.hover_dwell.clone().expect("set above")
        };
        if let Some(popup) = &self.lsp.hover
            && !popup.persistent
            && (popup.tab_id != target.tab_id || popup.anchor != target.position)
            && !pointer
                .is_some_and(|pointer| popup.popup_rect.is_some_and(|rect| rect.contains(pointer)))
        {
            self.lsp.hover = None;
        }
        if !dwell.requested && now.duration_since(dwell.since) >= HOVER_DELAY {
            if let Some(dwell) = &mut self.lsp.hover_dwell {
                dwell.requested = true;
            }
            self.lsp_open_hover(target.tab_id, target.position, target.pointer, false, false);
        }
    }

    fn lsp_process_definition_click(&mut self) {
        if let Some(click) = self.lsp.definition_click.take()
            && self.tabs.iter().any(|tab| tab.id == click.tab_id)
        {
            self.lsp_request_definition(click.tab_id, click.position, false);
        }
    }

    fn lsp_refresh_hover_diagnostics(&mut self, path: &Path) {
        let Some(popup) = &self.lsp.hover else {
            return;
        };
        let tab_id = popup.tab_id;
        let anchor = popup.anchor;
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if self.tabs[index].doc.path() != Some(path) {
            return;
        }
        let diagnostics = self.lsp.diagnostics_at(&self.tabs[index], anchor);
        if let Some(popup) = &mut self.lsp.hover {
            popup.diagnostics = diagnostics;
        }
        let has_hover = self
            .lsp
            .hover
            .as_ref()
            .is_some_and(|popup| popup.hover.is_some());
        let pending = self.lsp.hover.as_ref().is_some_and(|popup| popup.pending);
        let empty = self
            .lsp
            .hover
            .as_ref()
            .is_some_and(|popup| popup.diagnostics.is_empty());
        if !has_hover && !pending && empty {
            self.lsp.hover = None;
        }
    }

    fn lsp_open_hover(
        &mut self,
        tab_id: u64,
        position: Position,
        screen_anchor: Pos2,
        persistent: bool,
        announce: bool,
    ) {
        if self.lsp.completion.is_some() {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let diagnostics = self.lsp.diagnostics_at(&self.tabs[index], position);
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            if announce {
                self.push_status(
                    "Save the file before asking for hover information",
                    StatusKind::Info,
                );
            }
            return;
        };
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Hover);
        if !ready || !supports {
            if !diagnostics.is_empty() {
                let token = self.lsp_next_token();
                let popup = HoverPopup {
                    tab_id,
                    anchor: position,
                    screen_anchor,
                    hover: None,
                    diagnostics,
                    pending: false,
                    persistent,
                    token,
                    popup_rect: None,
                };
                self.lsp.hover = Some(popup);
            } else if announce {
                let message = self.lsp_unavailable_message(&path, "hover information");
                self.push_status(message, StatusKind::Info);
            }
            return;
        }
        self.lsp_flush_tab(tab_id);
        let encoding = self.lsp_encoding_for_path(&path);
        let lsp_position = {
            let tab = &self.tabs[index];
            position_to_lsp(&tab.doc, position, encoding)
        };
        let Some(receiver) = self
            .lsp
            .service
            .as_mut()
            .and_then(|service| service.request_hover(&path, lsp_position))
        else {
            if !diagnostics.is_empty() {
                let token = self.lsp_next_token();
                self.lsp.hover = Some(HoverPopup {
                    tab_id,
                    anchor: position,
                    screen_anchor,
                    hover: None,
                    diagnostics,
                    pending: false,
                    persistent,
                    token,
                    popup_rect: None,
                });
            } else if announce {
                let message = self.lsp_unavailable_message(&path, "hover information");
                self.push_status(message, StatusKind::Info);
            }
            return;
        };
        let token = self.lsp_next_token();
        self.lsp.hover_started = Some(Instant::now());
        self.lsp.hover = Some(HoverPopup {
            tab_id,
            anchor: position,
            screen_anchor,
            hover: None,
            diagnostics,
            pending: true,
            persistent,
            token,
            popup_rect: None,
        });
        self.lsp.pending.push(PendingOp {
            tab_id,
            path,
            kind: PendingKind::Hover {
                receiver,
                popup_token: token,
                persistent,
            },
        });
    }

    fn lsp_request_completion(&mut self, tab_id: u64, manual: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            if manual {
                self.push_status("Save the file before using completion", StatusKind::Info);
            }
            return;
        };
        let cursor = self.tabs[index].doc.cursor();
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Completion);
        if !ready || !supports {
            if manual {
                let message = self.lsp_unavailable_message(&path, "completion");
                self.push_status(message, StatusKind::Info);
            }
            return;
        }
        self.lsp_flush_tab(tab_id);
        let encoding = self.lsp_encoding_for_path(&path);
        let lsp_position = {
            let tab = &self.tabs[index];
            position_to_lsp(&tab.doc, cursor, encoding)
        };
        let Some(receiver) = self
            .lsp
            .service
            .as_mut()
            .and_then(|service| service.request_completion(&path, lsp_position))
        else {
            if manual {
                let message = self.lsp_unavailable_message(&path, "completion");
                self.push_status(message, StatusKind::Info);
            }
            return;
        };
        let token = self.lsp_next_token();
        let version = self.tabs[index].doc.version();
        // Keep the previous items visible while a refresh is in flight so the
        // list does not flicker on every keystroke.
        let (items, selected) = match self.lsp.completion.take() {
            Some(popup) if popup.tab_id == tab_id => {
                let selected = popup.selected.min(popup.items.len().saturating_sub(1));
                (popup.items, selected)
            }
            _ => (Vec::new(), 0),
        };
        self.lsp.hover = None;
        self.lsp.completion = Some(CompletionPopup {
            tab_id,
            items,
            selected,
            pending: true,
            token,
        });
        self.lsp.completion_watch = Some(CompletionWatch {
            tab_id,
            version,
            cursor,
            dirty_at: None,
        });
        self.lsp.pending.push(PendingOp {
            tab_id,
            path,
            kind: PendingKind::Completion {
                receiver,
                popup_token: token,
                manual,
            },
        });
    }

    fn lsp_request_definition(&mut self, tab_id: u64, position: Position, announce: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            if announce {
                self.push_status(
                    "Save the file before jumping to a definition",
                    StatusKind::Info,
                );
            }
            return;
        };
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Definition);
        if !ready || !supports {
            if announce {
                let message = self.lsp_unavailable_message(&path, "go-to-definition");
                self.push_status(message, StatusKind::Info);
            }
            return;
        }
        self.lsp_flush_tab(tab_id);
        let encoding = self.lsp_encoding_for_path(&path);
        let lsp_position = {
            let tab = &self.tabs[index];
            position_to_lsp(&tab.doc, position, encoding)
        };
        let Some(receiver) = self
            .lsp
            .service
            .as_mut()
            .and_then(|service| service.request_definition(&path, lsp_position))
        else {
            if announce {
                let message = self.lsp_unavailable_message(&path, "go-to-definition");
                self.push_status(message, StatusKind::Info);
            }
            return;
        };
        self.lsp.pending.push(PendingOp {
            tab_id,
            path,
            kind: PendingKind::Definition { receiver, announce },
        });
    }

    fn lsp_jump_to_link(&mut self, link: &LocationLink) {
        let Some(path) = lsp::uri_to_path(&link.target_uri) else {
            self.push_status(
                "The language server returned a definition that is not a local file",
                StatusKind::Info,
            );
            return;
        };
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        self.open_file(&canonical);
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.doc.path() == Some(canonical.as_path()))
        else {
            return;
        };
        let encoding = self.lsp_encoding_for_path(&canonical);
        let (start, end) = {
            let doc = &self.tabs[index].doc;
            range_to_positions(doc, link.target_selection_range, encoding)
        };
        let tab = &mut self.tabs[index];
        tab.doc.set_selection(start, end);
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        self.suppress_editor_input = true;
    }

    // ---------------------------------------------------------------------
    // Commands
    // ---------------------------------------------------------------------

    pub(super) fn lsp_go_to_definition(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status(
                "Open a file before jumping to a definition",
                StatusKind::Info,
            );
            return;
        };
        let tab_id = self.tabs[index].id;
        let cursor = self.tabs[index].doc.cursor();
        self.lsp_request_definition(tab_id, cursor, true);
    }

    pub(super) fn lsp_show_hover_at_caret(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status("Open a file to show hover information", StatusKind::Info);
            return;
        };
        let tab_id = self.tabs[index].id;
        let cursor = self.tabs[index].doc.cursor();
        let anchor = self.lsp.caret_rect.map_or_else(
            || {
                let rect = self.editor_rect;
                if rect.is_positive() {
                    pos2(rect.left() + 80.0, rect.top() + 80.0)
                } else {
                    pos2(120.0, 120.0)
                }
            },
            |rect| rect.center(),
        );
        self.lsp_open_hover(tab_id, cursor, anchor, true, true);
    }

    pub(super) fn lsp_trigger_completion(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status("Open a file before requesting completion", StatusKind::Info);
            return;
        };
        let tab_id = self.tabs[index].id;
        self.lsp_request_completion(tab_id, true);
    }

    /// Move the caret to the next/previous diagnostic in the active document,
    /// wrapping around. Clicking the editor header's problem chip calls this.
    pub(super) fn lsp_step_diagnostic(&mut self, forward: bool) {
        let Some(index) = self.active_tab else {
            self.push_status("Open a file to navigate problems", StatusKind::Info);
            return;
        };
        let (diagnostics, encoding, cursor) = {
            let tab = &self.tabs[index];
            (
                self.lsp.diagnostics_for(tab).to_vec(),
                self.lsp.encoding_for(tab),
                tab.doc.cursor(),
            )
        };
        if diagnostics.is_empty() {
            self.push_status("No problems in this file", StatusKind::Info);
            return;
        }
        let mut entries: Vec<(Position, DiagnosticSpan, String)> = diagnostics
            .iter()
            .map(|diagnostic| {
                let (start, end) =
                    range_to_positions(&self.tabs[index].doc, diagnostic.range, encoding);
                let (start, end) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                let span = DiagnosticSpan {
                    start,
                    end,
                    severity: diagnostic.severity.unwrap_or(DiagnosticSeverity::Error),
                };
                (start, span, diagnostic.message.clone())
            })
            .collect();
        entries.sort_by_key(|(start, _, _)| *start);
        let target = if forward {
            entries
                .iter()
                .find(|(start, _, _)| *start > cursor)
                .or_else(|| entries.first())
        } else {
            entries
                .iter()
                .rev()
                .find(|(start, _, _)| *start < cursor)
                .or_else(|| entries.last())
        };
        let Some((_, span, message)) = target.cloned() else {
            return;
        };
        let tab = &mut self.tabs[index];
        tab.doc.set_cursor(span.start, false);
        tab.reveal_cursor = true;
        tab.blink_reset = Instant::now();
        let label = match span.severity {
            DiagnosticSeverity::Error => "error",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Information => "info",
            DiagnosticSeverity::Hint => "hint",
        };
        let first_line = message.lines().next().unwrap_or("").trim();
        let summary = if first_line.chars().count() > 100 {
            format!("{}…", first_line.chars().take(99).collect::<String>())
        } else {
            first_line.to_owned()
        };
        self.push_status(
            format!("{label}: {summary}"),
            if span.severity == DiagnosticSeverity::Error {
                StatusKind::Error
            } else {
                StatusKind::Info
            },
        );
    }

    /// Accept the currently selected completion item, applying its text edit
    /// and any additional edits as one undo step.
    pub(super) fn lsp_accept_completion(&mut self) {
        let Some(popup) = self.lsp.completion.take() else {
            return;
        };
        self.lsp.completion_watch = None;
        let Some(index) = self.tabs.iter().position(|tab| tab.id == popup.tab_id) else {
            return;
        };
        let Some(item) = popup.items.get(popup.selected).cloned() else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            return;
        };
        let encoding = self.lsp_encoding_for_path(&path);
        let cursor = self.tabs[index].doc.cursor();
        let edits = completion_edits(&self.tabs[index].doc, cursor, &item, encoding);
        let changed = apply_edits(&mut self.tabs[index].doc, &edits);
        if changed {
            let tab = &mut self.tabs[index];
            tab.reveal_cursor = true;
            tab.blink_reset = Instant::now();
            tab.bracket_cache = None;
            tab.find.invalidate();
            let tab_id = tab.id;
            let version = tab.doc.version();
            self.lsp.typing_watch = Some(TypingWatch { tab_id, version });
            self.suppress_editor_input = true;
            self.lsp_flush_tab(tab_id);
        }
    }

    // ---------------------------------------------------------------------
    // Helpers
    // ---------------------------------------------------------------------

    fn lsp_next_token(&mut self) -> u64 {
        self.lsp.request_seq = self.lsp.request_seq.wrapping_add(1);
        self.lsp.request_seq
    }

    fn lsp_encoding_for_path(&self, path: &Path) -> PositionEncoding {
        self.lsp
            .service
            .as_ref()
            .map(|service| service.position_encoding_for(path))
            .unwrap_or_default()
    }

    fn lsp_server_supports(&self, path: &Path, feature: LspFeature) -> (bool, bool) {
        match &self.lsp.service {
            Some(service) => (service.is_ready(path), service.supports(path, feature)),
            None => (false, false),
        }
    }

    fn lsp_unavailable_message(&self, path: &Path, action: &str) -> String {
        match self
            .lsp
            .service
            .as_ref()
            .and_then(|service| service.status_for_path(path))
        {
            Some(status) => match status.state {
                ServerState::Starting => {
                    format!("{} language server is still starting…", status.label)
                }
                ServerState::Failed => {
                    format!("{} language server failed: {}", status.label, status.detail)
                }
                ServerState::Unavailable => status.detail,
                ServerState::Ready => {
                    format!("{} language server does not support {action}", status.label)
                }
            },
            None => format!(
                "No language server is available for {action}; install one on PATH or configure `lsp_servers` in settings.json"
            ),
        }
    }

    fn lsp_schedule_repaint(&mut self, ctx: &Context) {
        let Some(service) = &self.lsp.service else {
            return;
        };
        let statuses = service.statuses();
        let starting = statuses
            .iter()
            .any(|status| status.state == ServerState::Starting);
        let any_running = statuses
            .iter()
            .any(|status| matches!(status.state, ServerState::Starting | ServerState::Ready));
        let waiting = starting
            || !self.lsp.pending.is_empty()
            || self
                .lsp
                .completion
                .as_ref()
                .is_some_and(|popup| popup.pending)
            || self.lsp.hover.as_ref().is_some_and(|popup| popup.pending);
        if waiting {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if any_running {
            // Keep polling for pushed diagnostics/messages while a server is
            // alive; there is no cross-thread egui wake-up from the LSP threads.
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if let Some(dwell) = &self.lsp.hover_dwell
            && !dwell.requested
        {
            let elapsed = dwell.since.elapsed();
            let wait = HOVER_DELAY
                .saturating_sub(elapsed)
                .max(Duration::from_millis(10));
            ctx.request_repaint_after(wait);
        }
    }
}

/// Whether an editor position lies within a computed diagnostic span.
#[allow(dead_code)]
pub(in crate::app) fn span_contains_position(span: &DiagnosticSpan, position: Position) -> bool {
    span_contains(span, position)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;

    #[test]
    fn diagnostic_counts_distinguish_errors_and_warnings() {
        let mut tab = Tab::new(
            1,
            crate::editor::Document::from_text("x"),
            "x".to_owned(),
            &Settings::default(),
        );
        tab.doc
            .update_path(std::path::PathBuf::from("missing-snow-lsp-test.rs"));
        let state = LspState::default();
        assert_eq!(state.diagnostic_counts_for(&tab), (0, 0));
        assert!(state.diagnostic_spans_for(&tab).is_empty());
    }
}
