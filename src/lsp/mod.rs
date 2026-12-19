//! Language Server Protocol client: protocol types, JSON-RPC framing, server
//! registry, process transport and the per-language service.
//!
//! This is a pure domain module: it never imports `egui` or `crate::app`. The
//! application owns sync/commands (`app::lsp`), paints diagnostics and popups
//! (`app::editor_view::lsp_overlays`) and converts positions/text edits in
//! `app::lsp::edits`. Process safety for language servers reuses the shared
//! process-tree layer in [`crate::process`], the same one tasks use.
//!
//! Module map:
//!
//! - `protocol` — editor-oriented LSP types ([`Position`], [`Range`],
//!   [`Diagnostic`], [`CompletionItem`], [`Hover`], [`LocationLink`],
//!   [`TextEdit`], [`ServerCapabilities`], ...) and permissive response
//!   parsers.
//! - `jsonrpc` — `Content-Length` framing and JSON-RPC message classification.
//! - `uri` — `file:` URI ⇄ path conversion and canonical document keys.
//! - `server` — extension → language id mapping, built-in server candidates,
//!   `lsp_servers` overrides and `PATH`/`PATHEXT` executable resolution.
//! - `client` — one server process: spawn, stderr drain, reader/writer,
//!   handshake, automatic replies to server→client requests, request
//!   timeouts, failure finalization and graceful shutdown.
//! - `service` — [`LspService`]: lazy per-language servers, open documents,
//!   diagnostics, typed requests, statuses and [`ServiceEvent`] polling.
//!
//! Public façade: the application-facing API is re-exported below. The
//! implementation modules stay private so callers code against the typed
//! protocol surface rather than raw JSON or transport details.
//!
//! Event/diagnostic model (see `service` for the full rationale): server
//! status and capabilities are updated eagerly and visible through
//! `statuses`/`is_ready`/`supports`; diagnostics are applied during
//! [`LspService::poll_events`], which must run before reading
//! `diagnostics_for` (the app polls once per frame). `ServiceEvent::Diagnostics`
//! carries the canonical path spelling used by editor tabs so the app can match
//! events to tabs directly.
//!
//! Tests are self-contained: the client and service suites drive an in-process
//! fake server over in-memory pipes and an injectable launcher, so they never
//! depend on an installed language server. The real spawn path is covered by
//! the shared process-layer and task tests.

mod client;
mod jsonrpc;
mod protocol;
mod server;
mod service;
mod uri;

#[cfg(test)]
mod test_support;

pub use protocol::{
    CompletionItem, CompletionTextEdit, Diagnostic, DiagnosticSeverity, FormattingOptions, Hover,
    HoverContent, InsertReplaceEdit, LocationLink, Position, PositionEncoding, Range,
    ServerCapabilities, TextEdit,
};
pub use server::{
    LspServerConfig, LspSettings, available_server, builtin_servers, language_id_for_path,
    language_label,
};
pub use service::{LspFeature, LspService, MessageLevel, ServerState, ServerStatus, ServiceEvent};
pub use uri::{path_to_uri, uri_to_path};

use std::sync::{Mutex, MutexGuard};

/// Lock a mutex, recovering the guard if a thread panicked while holding it.
///
/// The shared LSP state (status, capabilities, pending requests, phase) is
/// plain data with no invariants a panic could corrupt; poisoning must not
/// take the editor's language-server support down, so all LSP locks go through
/// this helper instead of `unwrap`.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}
