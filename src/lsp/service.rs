//! Language-server service: lazy per-language servers, open documents,
//! diagnostics, typed requests and the app-facing event/status surface.
//!
//! [`LspService`] is the single object the application owns. It maps files to
//! languages through [`super::server`], starts at most one server per language
//! on demand (`open_document`), mirrors document edits to the server
//! (`change_document`/`save_document`/`close_document`), and turns the app's
//! feature calls into typed JSON-RPC requests through
//! [`super::client::Client`].
//!
//! State split (and why):
//!
//! - **Status / capabilities** live in an `Arc<Mutex<ServerShared>>` shared
//!   with the client's reader thread, so `is_ready`, `supports`,
//!   `trigger_characters`, `position_encoding_for`, `statuses` and
//!   `status_for_path` are current as soon as a server transitions state — the
//!   settings panel and the per-frame repaint scheduler rely on seeing
//!   `Starting` immediately and `Failed` as soon as the reader knows.
//! - **Diagnostics** are owned by the service in a plain `BTreeMap` so
//!   `diagnostics_for` can hand out a borrowed slice. Client threads deliver
//!   publications and message/exit events over a channel; [`LspService::poll_events`]
//!   applies diagnostics and returns the resulting events. The app polls once
//!   per frame before reading diagnostics.
//! - **The availability catalog** (`build_catalog`) is computed when the
//!   service is created, restarted or its settings/root change, so status
//!   queries in the render loop do not repeat filesystem lookups.
//!
//! Document identity is the canonical path from [`super::uri::canonical_path`]
//! — the same spelling the app uses for tabs — and the URI sent to the server
//! is derived from it, so diagnostics published for the opened URI map back to
//! exactly one document key. Only diagnostics for currently open documents are
//! kept: the editor shows per-tab diagnostics, and filtering prevents a late
//! publish after `didClose` from resurrecting stale problems. Closing a
//! document removes its diagnostics and emits `ServiceEvent::Diagnostics`.
//!
//! Failure handling: a server that fails to spawn or exits sets its slot to
//! `Failed` and stays there (no automatic restart); `restart()` or a
//! settings/root change is required to try again. Intentional teardown clears
//! the slots so no `Failed` status or `ServerExited` event leaks out of a
//! restart.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::client::{
    Client, ClientStart, ClientUpdate, Connection, DEFAULT_REQUEST_TIMEOUT, spawn_server,
};
use super::protocol::{
    CompletionItem, Diagnostic, FormattingOptions, Hover, LocationLink, Position, PositionEncoding,
    ServerCapabilities, TextEdit,
};
use super::server::{
    Availability, LspSettings, ResolvedServer, build_catalog, command_line, language_id_for_path,
};
use super::uri::{canonical_path, path_to_uri, strip_verbatim_path};
use super::{lock, protocol};

use self::status::label_for;

/// State of a language server in the status list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerState {
    /// The process was launched and the handshake is in progress.
    Starting,
    /// `initialize`/`initialized` completed; requests are accepted.
    Ready,
    /// The server could not start, rejected initialize, or exited.
    Failed,
    /// No server process is running for this language (not installed,
    /// disabled by settings, or installed but not started yet).
    Unavailable,
}

/// One row of the language-server status list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStatus {
    pub language_id: String,
    pub label: String,
    /// Full command line of the server (or the tried/configured command for
    /// unavailable entries).
    pub command: String,
    pub state: ServerState,
    /// User-facing explanation; for `Unavailable` this is a complete sentence
    /// the app can show as-is.
    pub detail: String,
}

/// Editor features gated on server capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspFeature {
    Completion,
    Hover,
    Definition,
    Formatting,
}

/// Severity of a `ServiceEvent::Message`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageLevel {
    Error,
    Warning,
    Info,
    Log,
}

/// Events produced for the application by [`LspService::poll_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceEvent {
    /// Diagnostics for `path` changed (published, cleared on crash, or removed
    /// by `close_document`). `path` is the canonical path matching editor tab
    /// paths; read the new diagnostics with
    /// [`LspService::diagnostics_for`] after polling.
    Diagnostics { path: PathBuf },
    /// A server message (`window/showMessage`, `window/logMessage`) or a
    /// client-side error to surface.
    Message {
        level: MessageLevel,
        message: String,
    },
    /// A server instance failed. Its slot is already `Failed` when this event
    /// is returned; diagnostics it had published were cleared first (each
    /// accompanied by a `Diagnostics` event).
    ServerExited { language_id: String, detail: String },
}

/// State shared between the service and a client's reader thread.
pub(crate) struct ServerShared {
    pub(crate) status: ServerStatus,
    pub(crate) capabilities: ServerCapabilities,
    /// Set once the server instance has exited/failed or been shut down.
    pub(crate) exited: bool,
}

/// One started (or failed-to-start) server instance for a language.
struct ServerSlot {
    /// Incremented for every spawn attempt; updates from older generations are
    /// ignored after a restart.
    generation: u64,
    shared: Arc<Mutex<ServerShared>>,
    /// `None` when spawning failed; the slot then stays `Failed`.
    client: Option<Client>,
}

/// An open document mirrored to its language server.
struct OpenDocument {
    language_id: String,
    uri: String,
}

/// Launch function used to create server connections; the real one spawns a
/// process, tests inject an in-process fake server.
type Launcher = dyn Fn(&ResolvedServer, Option<&Path>) -> Result<Connection, String> + Send + Sync;

/// The language-server service owned by the application.
pub struct LspService {
    settings: LspSettings,
    workspace_root: Option<PathBuf>,
    /// Availability of every built-in language and every override key under
    /// the current settings; empty while LSP is disabled.
    availability: BTreeMap<String, Availability>,
    /// Server slots keyed by language id (only languages with a started or
    /// failed-to-start server).
    servers: BTreeMap<String, ServerSlot>,
    /// Open documents keyed by canonical path.
    documents: BTreeMap<PathBuf, OpenDocument>,
    /// Diagnostics for open documents keyed by canonical path.
    diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Events produced by service-side actions (close/removal, spawn failure,
    /// client send errors), drained by `poll_events`.
    events: Vec<ServiceEvent>,
    updates_tx: Sender<ClientUpdate>,
    updates_rx: Receiver<ClientUpdate>,
    next_generation: u64,
    launcher: Arc<Launcher>,
}

impl LspService {
    /// Create a service for `settings` rooted at `workspace_root` (the open
    /// workspace, or `None`). The root is canonicalised so a relative path
    /// still produces an absolute `rootUri`/`rootPath` for servers. No process
    /// is spawned until a document opens.
    pub fn new(settings: LspSettings, workspace_root: Option<PathBuf>) -> Self {
        Self::with_launcher(settings, workspace_root, |server, root| {
            spawn_server(server, root)
        })
    }

    fn with_launcher<F>(settings: LspSettings, workspace_root: Option<PathBuf>, launcher: F) -> Self
    where
        F: Fn(&ResolvedServer, Option<&Path>) -> Result<Connection, String> + Send + Sync + 'static,
    {
        // A relative or non-canonical root would give the server a rootUri
        // that does not match the document URIs; canonicalise once here.
        let workspace_root = workspace_root.map(|root| canonical_path(&root));
        let availability = build_catalog(&settings);
        let (updates_tx, updates_rx) = channel();
        Self {
            settings,
            workspace_root,
            availability,
            servers: BTreeMap::new(),
            documents: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            events: Vec::new(),
            updates_tx,
            updates_rx,
            next_generation: 0,
            launcher: Arc::new(launcher),
        }
    }

    /// Test-only constructor with an injectable launcher so the service can be
    /// exercised against an in-process fake server (no installed server, no
    /// real process).
    #[cfg(test)]
    pub(crate) fn with_test_launcher<F>(
        settings: LspSettings,
        workspace_root: Option<PathBuf>,
        launcher: F,
    ) -> Self
    where
        F: Fn(&ResolvedServer, Option<&Path>) -> Result<Connection, String> + Send + Sync + 'static,
    {
        Self::with_launcher(settings, workspace_root, launcher)
    }

    /// Replace the settings and/or workspace root.
    ///
    /// A change to `enabled`, `servers` or the root shuts down every server and
    /// clears documents and diagnostics (the app re-opens its tracked tabs);
    /// `format_on_save` alone changes nothing at runtime and only updates the
    /// stored settings.
    pub fn update_settings(&mut self, settings: LspSettings, workspace_root: Option<PathBuf>) {
        let workspace_root = workspace_root.map(|root| canonical_path(&root));
        let restart = self.settings.enabled != settings.enabled
            || self.settings.servers != settings.servers
            || self.workspace_root != workspace_root;
        self.settings = settings;
        self.workspace_root = workspace_root;
        if !restart {
            return;
        }
        self.teardown();
        self.availability = build_catalog(&self.settings);
    }

    /// Open a document and make sure a server for its language is starting.
    ///
    /// If the document is already tracked this behaves as
    /// [`Self::change_document`]. A language whose server is `Failed` stays
    /// failed (no automatic restart) and the document is only tracked; a
    /// language without an available server is tracked so `statuses()` reports
    /// it as `Unavailable` with the tried candidates.
    pub fn open_document(&mut self, path: &Path, text: String, version: i64) {
        if !self.settings.enabled {
            return;
        }
        let key = canonical_path(path);
        if self.documents.contains_key(&key) {
            self.change_document(&key, text, version);
            return;
        }
        let Some(language_id) = language_id_for_path(&key) else {
            return;
        };
        let uri = path_to_uri(&key);
        self.documents.insert(
            key.clone(),
            OpenDocument {
                language_id: language_id.to_owned(),
                uri: uri.clone(),
            },
        );
        let availability = self.availability.get(language_id).cloned();
        let Some(Availability::Available(server)) = availability else {
            // No usable server: the tracked document makes the status list
            // explain why (missing candidates, override disabled, no built-in).
            return;
        };
        let root = self
            .workspace_root
            .clone()
            .or_else(|| key.parent().map(Path::to_path_buf));
        self.ensure_server(language_id, &server, root);
        let result = self
            .servers
            .get(language_id)
            .and_then(|slot| slot.client.as_ref())
            .map(|client| client.did_open(uri, language_id.to_owned(), text, version));
        if let Some(Err(error)) = result {
            self.push_client_error(language_id, &error);
        }
    }

    /// Mirror a full-text edit to the server (or update the queued `didOpen`
    /// while the server is still starting).
    pub fn change_document(&mut self, path: &Path, text: String, version: i64) {
        let key = canonical_path(path);
        let Some(doc) = self.documents.get(&key) else {
            return;
        };
        let uri = doc.uri.clone();
        let language_id = doc.language_id.clone();
        let result = self
            .servers
            .get(&language_id)
            .and_then(|slot| slot.client.as_ref())
            .map(|client| client.did_change(uri, language_id.clone(), text, version));
        if let Some(Err(error)) = result {
            self.push_client_error(&language_id, &error);
        }
    }

    /// Notify the server that a document was saved (without sending text).
    pub fn save_document(&mut self, path: &Path) {
        let key = canonical_path(path);
        let Some(doc) = self.documents.get(&key) else {
            return;
        };
        let uri = doc.uri.clone();
        let language_id = doc.language_id.clone();
        let result = self
            .servers
            .get(&language_id)
            .and_then(|slot| slot.client.as_ref())
            .map(|client| client.did_save(uri));
        if let Some(Err(error)) = result {
            self.push_client_error(&language_id, &error);
        }
    }

    /// Close a document: send `didClose` (or drop the queued `didOpen`), remove
    /// its diagnostics and tell the app to refresh them.
    pub fn close_document(&mut self, path: &Path) {
        let key = canonical_path(path);
        let Some(doc) = self.documents.remove(&key) else {
            return;
        };
        if self.diagnostics.remove(&key).is_some() {
            self.events.push(ServiceEvent::Diagnostics { path: key });
        }
        if let Some(client) = self
            .servers
            .get(&doc.language_id)
            .and_then(|slot| slot.client.as_ref())
            && let Err(error) = client.did_close(doc.uri)
        {
            self.push_client_error(&doc.language_id, &error);
        }
    }

    /// Request completion at `position`. Returns `None` when no ready server
    /// supports completion for this document.
    pub fn request_completion(
        &mut self,
        path: &Path,
        position: Position,
    ) -> Option<Receiver<Result<Vec<CompletionItem>, String>>> {
        let key = canonical_path(path);
        let uri = self.documents.get(&key)?.uri.clone();
        let client = self.ready_client(&key, LspFeature::Completion)?;
        let params = json!({
            "textDocument": { "uri": uri },
            "position": position,
            // Manual invocation (triggerKind 1): the app decides when to ask;
            // trigger characters only influence when the app re-requests.
            "context": { "triggerKind": 1 }
        });
        client.request(
            "textDocument/completion",
            params,
            protocol::parse_completion_response,
        )
    }

    /// Request hover information at `position`.
    pub fn request_hover(
        &mut self,
        path: &Path,
        position: Position,
    ) -> Option<Receiver<Result<Option<Hover>, String>>> {
        let key = canonical_path(path);
        let uri = self.documents.get(&key)?.uri.clone();
        let client = self.ready_client(&key, LspFeature::Hover)?;
        let params = json!({
            "textDocument": { "uri": uri },
            "position": position
        });
        client.request("textDocument/hover", params, protocol::parse_hover_response)
    }

    /// Request go-to-definition targets at `position`.
    pub fn request_definition(
        &mut self,
        path: &Path,
        position: Position,
    ) -> Option<Receiver<Result<Vec<LocationLink>, String>>> {
        let key = canonical_path(path);
        let uri = self.documents.get(&key)?.uri.clone();
        let client = self.ready_client(&key, LspFeature::Definition)?;
        let params = json!({
            "textDocument": { "uri": uri },
            "position": position
        });
        client.request(
            "textDocument/definition",
            params,
            protocol::parse_definition_response,
        )
    }

    /// Request document formatting.
    pub fn request_formatting(
        &mut self,
        path: &Path,
        options: FormattingOptions,
    ) -> Option<Receiver<Result<Vec<TextEdit>, String>>> {
        let key = canonical_path(path);
        let uri = self.documents.get(&key)?.uri.clone();
        let client = self.ready_client(&key, LspFeature::Formatting)?;
        let params = json!({
            "textDocument": { "uri": uri },
            "options": options
        });
        client.request(
            "textDocument/formatting",
            params,
            protocol::parse_formatting_response,
        )
    }

    /// Formatting with an explicit deadline (used by format-on-save so a slow
    /// server cannot stall saving). Returns an error when formatting is
    /// unavailable/unsupported, the server returns an error, or `timeout`
    /// elapses; the timeout error is `"Formatting timed out after N ms"`.
    pub fn format_blocking(
        &mut self,
        path: &Path,
        options: FormattingOptions,
        timeout: Duration,
    ) -> Result<Vec<TextEdit>, String> {
        let Some(receiver) = self.request_formatting(path, options) else {
            return Err(self.status_message(path, "formatting"));
        };
        match receiver.recv_timeout(timeout) {
            Ok(Ok(edits)) => Ok(edits),
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "Formatting timed out after {} ms",
                timeout.as_millis()
            )),
            Err(RecvTimeoutError::Disconnected) => {
                Err("Formatting failed: the language server connection closed".to_owned())
            }
        }
    }

    /// Apply client-thread updates (diagnostics, messages, exits) and return
    /// every event produced since the last call.
    ///
    /// Diagnostics are stored during this call, so callers read
    /// [`Self::diagnostics_for`] after `poll_events` returns. Updates from a
    /// server generation that has since been replaced are ignored.
    pub fn poll_events(&mut self) -> Vec<ServiceEvent> {
        while let Ok(update) = self.updates_rx.try_recv() {
            match update {
                ClientUpdate::Diagnostics {
                    language_id,
                    generation,
                    path,
                    diagnostics,
                } => {
                    if !self.current_generation(&language_id, generation) {
                        continue;
                    }
                    // Only open documents have diagnostics in this editor; a
                    // publish for a closed or never-opened file is dropped so
                    // stale problems cannot reappear after `didClose`.
                    if !self.documents.contains_key(&path) {
                        continue;
                    }
                    if diagnostics.is_empty() {
                        self.diagnostics.remove(&path);
                    } else {
                        self.diagnostics.insert(path.clone(), diagnostics);
                    }
                    self.events.push(ServiceEvent::Diagnostics { path });
                }
                ClientUpdate::Message {
                    language_id,
                    generation,
                    level,
                    message,
                } => {
                    if self.current_generation(&language_id, generation) {
                        self.events.push(ServiceEvent::Message { level, message });
                    }
                }
                ClientUpdate::Exited {
                    language_id,
                    generation,
                    detail,
                } => {
                    if self.current_generation(&language_id, generation) {
                        self.events.push(ServiceEvent::ServerExited {
                            language_id,
                            detail,
                        });
                    }
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    /// Restart every language server: shut them down, clear all state, rebuild
    /// the availability catalog and reopen nothing. The app re-opens the
    /// documents it tracks.
    pub fn restart(&mut self) {
        self.teardown();
        // Re-resolve executables so a server installed while the editor was
        // running is picked up by the restart.
        self.availability = build_catalog(&self.settings);
    }

    /// Shut every server down and clear documents/diagnostics. Idempotent;
    /// called by `Drop`.
    pub fn shutdown(&mut self) {
        self.teardown();
    }

    /// Diagnostics currently stored for `path`, if any.
    ///
    /// Both the stored keys and the query are canonicalised, and a verbatim
    /// (`\\?\`) prefix is ignored when comparing, so callers may pass either
    /// the raw canonical path or a stripped absolute path.
    pub fn diagnostics_for(&self, path: &Path) -> Option<&[Diagnostic]> {
        let key = canonical_path(path);
        if let Some(diagnostics) = self.diagnostics.get(&key) {
            return Some(diagnostics.as_slice());
        }
        let stripped = strip_verbatim_path(&key);
        self.diagnostics
            .iter()
            .find(|(stored, _)| strip_verbatim_path(stored) == stripped)
            .map(|(_, diagnostics)| diagnostics.as_slice())
    }

    /// Whether the server for `path`'s language is ready to accept requests.
    pub fn is_ready(&self, path: &Path) -> bool {
        let Some(language_id) = language_id_for_path(path) else {
            return false;
        };
        let Some(slot) = self.servers.get(language_id) else {
            return false;
        };
        let shared = lock(&slot.shared);
        shared.status.state == ServerState::Ready && !shared.exited && slot.client.is_some()
    }

    /// Whether the ready server for `path`'s language advertises `feature`.
    pub fn supports(&self, path: &Path, feature: LspFeature) -> bool {
        let Some(language_id) = language_id_for_path(path) else {
            return false;
        };
        let Some(slot) = self.servers.get(language_id) else {
            return false;
        };
        let shared = lock(&slot.shared);
        if shared.status.state != ServerState::Ready || shared.exited {
            return false;
        }
        match feature {
            LspFeature::Completion => shared.capabilities.completion,
            LspFeature::Hover => shared.capabilities.hover,
            LspFeature::Definition => shared.capabilities.definition,
            LspFeature::Formatting => shared.capabilities.formatting,
        }
    }

    /// Completion trigger characters advertised by the ready server for
    /// `path`; empty when completion is unsupported or no server is ready.
    pub fn trigger_characters(&self, path: &Path) -> Vec<String> {
        let Some(language_id) = language_id_for_path(path) else {
            return Vec::new();
        };
        let Some(slot) = self.servers.get(language_id) else {
            return Vec::new();
        };
        let shared = lock(&slot.shared);
        if shared.status.state != ServerState::Ready || shared.exited {
            return Vec::new();
        }
        if shared.capabilities.completion {
            shared.capabilities.completion_trigger_characters.clone()
        } else {
            Vec::new()
        }
    }

    /// Position encoding negotiated for `path`'s server (UTF-16 until the
    /// handshake completes or when no server exists).
    pub fn position_encoding_for(&self, path: &Path) -> PositionEncoding {
        let Some(language_id) = language_id_for_path(path) else {
            return PositionEncoding::Utf16;
        };
        let Some(slot) = self.servers.get(language_id) else {
            return PositionEncoding::Utf16;
        };
        lock(&slot.shared).capabilities.position_encoding
    }

    // -----------------------------------------------------------------------
    // Internals
    // -----------------------------------------------------------------------

    /// Ensure a slot exists for `language_id` and, when absent, launch the
    /// server. An existing slot is reused even when it is `Failed`: failure is
    /// sticky until restart/settings change (no automatic restart).
    fn ensure_server(&mut self, language_id: &str, server: &ResolvedServer, root: Option<PathBuf>) {
        if self.servers.contains_key(language_id) {
            return;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);
        let command = command_line(&server.config);
        let label = label_for(language_id);
        let shared = Arc::new(Mutex::new(ServerShared {
            status: ServerStatus {
                language_id: language_id.to_owned(),
                label,
                command: command.clone(),
                state: ServerState::Starting,
                detail: format!("starting {command}"),
            },
            capabilities: ServerCapabilities::default(),
            exited: false,
        }));
        match (self.launcher)(server, root.as_deref()) {
            Ok(connection) => {
                let client = Client::start(ClientStart {
                    connection,
                    shared: Arc::clone(&shared),
                    updates: self.updates_tx.clone(),
                    language_id: language_id.to_owned(),
                    generation,
                    root,
                    request_timeout: DEFAULT_REQUEST_TIMEOUT,
                });
                self.servers.insert(
                    language_id.to_owned(),
                    ServerSlot {
                        generation,
                        shared,
                        client: Some(client),
                    },
                );
            }
            Err(error) => {
                let detail = format!("Could not start `{command}`: {error}");
                {
                    let mut guard = lock(&shared);
                    guard.status.state = ServerState::Failed;
                    guard.status.detail = detail.clone();
                    guard.exited = true;
                }
                self.servers.insert(
                    language_id.to_owned(),
                    ServerSlot {
                        generation,
                        shared,
                        client: None,
                    },
                );
                self.events.push(ServiceEvent::ServerExited {
                    language_id: language_id.to_owned(),
                    detail,
                });
            }
        }
    }

    /// Client for `key`'s language when it is ready and supports `feature`.
    fn ready_client(&self, key: &Path, feature: LspFeature) -> Option<&Client> {
        if !self.supports(key, feature) {
            return None;
        }
        let language_id = language_id_for_path(key)?;
        self.servers.get(language_id)?.client.as_ref()
    }

    /// Whether `generation` is still the current server instance for
    /// `language_id` (updates from a replaced instance are stale).
    fn current_generation(&self, language_id: &str, generation: u64) -> bool {
        self.servers
            .get(language_id)
            .is_some_and(|slot| slot.generation == generation)
    }

    fn push_client_error(&mut self, language_id: &str, error: &str) {
        let label = label_for(language_id);
        self.events.push(ServiceEvent::Message {
            level: MessageLevel::Error,
            message: format!("{label} language server: {error}"),
        });
    }

    /// Shut down and drop every server, clear documents/diagnostics/events and
    /// discard updates still queued from the old instances.
    fn teardown(&mut self) {
        let servers = std::mem::take(&mut self.servers);
        for (_, slot) in servers {
            if let Some(mut client) = slot.client {
                client.shutdown();
            }
        }
        self.documents.clear();
        self.diagnostics.clear();
        self.events.clear();
        while self.updates_rx.try_recv().is_ok() {}
    }
}

impl Drop for LspService {
    fn drop(&mut self) {
        // Bounded: every client shutdown has its own short deadlines and
        // terminates its process tree before returning.
        self.shutdown();
    }
}

mod status;

#[cfg(test)]
mod tests;
