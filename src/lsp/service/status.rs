//! The language-server status list and user-facing "why not" messages.
//!
//! [`LspService::statuses`] is what the settings panel renders: one row per
//! language, deduplicated and sorted by label, combining:
//!
//! 1. every active/starting/failed server slot (read eagerly from the shared
//!    state the client threads update, so `Starting`/`Failed` are visible
//!    immediately);
//! 2. every `lsp_servers` override key — resolvable ("installed, starts when a
//!    file is opened"), missing ("configured language server ... was not
//!    found"), disabled (empty command), or an unknown language id;
//! 3. every built-in language whose executable was found on `PATH` and that has
//!    no slot yet;
//! 4. every language of an open document that has no server — `Unavailable`
//!    naming the tried candidates, so the app can tell the user exactly which
//!    executable is missing.
//!
//! The same wording is reused by [`LspService::format_blocking`] for its error
//! when formatting cannot be requested, which keeps status rows and toasts
//! consistent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::lsp::lock;
use crate::lsp::server::{Availability, builtin_label, command_line, language_id_for_path};

use super::{LspService, ServerState, ServerStatus};

impl LspService {
    /// Status rows for the settings panel, sorted by language label.
    ///
    /// With LSP disabled the list is empty. Otherwise it contains, deduplicated
    /// by language: every active/starting/failed server slot; every
    /// `lsp_servers` override key (resolved, not found, disabled or unknown
    /// language id); every built-in language whose executable was found on
    /// `PATH` and that has no slot yet; and every language of an open document
    /// that has no server (`Unavailable` with the tried candidates).
    pub fn statuses(&self) -> Vec<ServerStatus> {
        if !self.settings.enabled {
            return Vec::new();
        }
        let mut entries: BTreeMap<String, ServerStatus> = BTreeMap::new();
        // 1. Server slots, read eagerly from the shared state updated by the
        //    client threads (Starting is visible immediately; Failed as soon as
        //    the reader finalizes).
        for (language_id, slot) in &self.servers {
            let status = lock(&slot.shared).status.clone();
            entries.insert(language_id.clone(), status);
        }
        // Languages with an open document: only those make a missing built-in
        // server worth a row.
        let open_languages: BTreeSet<&str> = self
            .documents
            .values()
            .map(|document| document.language_id.as_str())
            .collect();
        // 2. Availability catalog.
        for (language_id, availability) in &self.availability {
            if entries.contains_key(language_id) {
                continue;
            }
            let label = label_for(language_id);
            let status = match availability {
                Availability::Available(server) => {
                    let command = command_line(&server.config);
                    let detail = if open_languages.contains(language_id.as_str()) {
                        format!(
                            "{command} is installed but not running; reopen the file or restart language servers"
                        )
                    } else {
                        format!("{command} is installed (starts when a {label} file is opened)")
                    };
                    Some(ServerStatus {
                        language_id: language_id.clone(),
                        label,
                        command,
                        state: ServerState::Unavailable,
                        detail,
                    })
                }
                Availability::OverrideDisabled { config } => Some(ServerStatus {
                    language_id: language_id.clone(),
                    label: label.clone(),
                    command: command_line(config),
                    state: ServerState::Unavailable,
                    detail: format!(
                        "Language server for {label} is disabled by lsp_servers.{language_id} (empty command)"
                    ),
                }),
                Availability::OverrideMissing { config } => Some(ServerStatus {
                    language_id: language_id.clone(),
                    label: label.clone(),
                    command: command_line(config),
                    state: ServerState::Unavailable,
                    detail: format!(
                        "Configured language server for {label} was not found: `{}` (lsp_servers.{language_id})",
                        command_line(config)
                    ),
                }),
                Availability::UnknownLanguage { config } => Some(ServerStatus {
                    language_id: language_id.clone(),
                    label: label.clone(),
                    command: command_line(config),
                    state: ServerState::Unavailable,
                    detail: format!(
                        "Unknown language id `{language_id}` in lsp_servers; no file extension maps to it"
                    ),
                }),
                Availability::MissingBuiltin { tried } => {
                    if open_languages.contains(language_id.as_str()) {
                        let detail = missing_builtin_detail(&label, language_id, tried);
                        Some(ServerStatus {
                            language_id: language_id.clone(),
                            label,
                            command: tried.join(" "),
                            state: ServerState::Unavailable,
                            detail,
                        })
                    } else {
                        None
                    }
                }
                Availability::NoBuiltin => {
                    if open_languages.contains(language_id.as_str()) {
                        let detail = no_builtin_detail(&label, language_id);
                        Some(ServerStatus {
                            language_id: language_id.clone(),
                            label,
                            command: String::new(),
                            state: ServerState::Unavailable,
                            detail,
                        })
                    } else {
                        None
                    }
                }
            };
            if let Some(status) = status {
                entries.insert(language_id.clone(), status);
            }
        }
        // 3. Defensive: an open document whose language has no catalog entry
        //    at all (for example a catalog somehow built while disabled).
        for language_id in &open_languages {
            if entries.contains_key(*language_id) {
                continue;
            }
            let label = label_for(language_id);
            entries.insert(
                (*language_id).to_owned(),
                ServerStatus {
                    language_id: (*language_id).to_owned(),
                    label: label.clone(),
                    command: String::new(),
                    state: ServerState::Unavailable,
                    detail: no_builtin_detail(&label, language_id),
                },
            );
        }
        let mut statuses: Vec<ServerStatus> = entries.into_values().collect();
        statuses.sort_by(|a, b| {
            a.label
                .cmp(&b.label)
                .then_with(|| a.language_id.cmp(&b.language_id))
        });
        statuses
    }

    /// Status row relevant to `path` (its language), if any.
    pub fn status_for_path(&self, path: &Path) -> Option<ServerStatus> {
        let language_id = language_id_for_path(path)?;
        self.statuses()
            .into_iter()
            .find(|status| status.language_id == language_id)
    }

    /// User-facing reason a feature request cannot be issued for `path`,
    /// matching the wording of the status rows (used by `format_blocking`).
    pub(super) fn status_message(&self, path: &Path, action: &str) -> String {
        match self.status_for_path(path) {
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
}

/// Built-in label, or the override's language id for custom keys.
pub(super) fn label_for(language_id: &str) -> String {
    builtin_label(language_id)
        .map(str::to_owned)
        .unwrap_or_else(|| language_id.to_owned())
}

fn missing_builtin_detail(label: &str, language_id: &str, tried: &[String]) -> String {
    if tried.is_empty() {
        no_builtin_detail(label, language_id)
    } else {
        format!(
            "No language server for {label} was found on PATH (tried {}); install one or configure lsp_servers.{language_id} in settings.json",
            tried.join(", ")
        )
    }
}

fn no_builtin_detail(label: &str, language_id: &str) -> String {
    format!(
        "No language server is available for {label}; configure lsp_servers.{language_id} in settings.json"
    )
}
