//! Manual formatting checks the requesting document's path and version before
//! applying edits. Explicit saves wait briefly for formatting on the UI thread.

use std::path::Path;
use std::time::{Duration, Instant};

use super::edits::{apply_format_edits, resolve_edits};
use super::{PendingKind, PendingOp, SnowApp, StatusKind, ToastKind};
use crate::editor::Document;
use crate::lsp::{FormattingOptions, LspFeature, TextEdit};

/// Upper bound for a format-on-save round trip; saves fall back to unformatted
/// content rather than stalling the UI.
const FORMAT_SAVE_TIMEOUT: Duration = Duration::from_millis(450);

fn matches_request(doc: &Document, path: &Path, version: u64) -> bool {
    doc.path() == Some(path) && doc.version() == version
}

impl SnowApp {
    /// Format a document before an explicit save when format-on-save is on.
    /// Returns true when the buffer changed. Failures/timeouts fall back to
    /// saving the unformatted text rather than blocking or failing the save.
    pub(in crate::app) fn lsp_format_before_save(&mut self, index: usize) -> bool {
        if !self.settings.lsp_format_on_save || !self.settings.lsp_enabled {
            return false;
        }
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        let Some(path) = tab.doc.path().map(Path::to_path_buf) else {
            return false;
        };
        let tab_id = tab.id;
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Formatting);
        if !ready || !supports {
            return false;
        }
        self.lsp_flush_tab(tab_id);
        let encoding = self.lsp_encoding_for_path(&path);
        let options = FormattingOptions {
            tab_size: self.settings.tab_width.max(1) as u32,
            insert_spaces: self.settings.insert_spaces,
        };
        let result = match &mut self.lsp.service {
            Some(service) => service.format_blocking(&path, options, FORMAT_SAVE_TIMEOUT),
            None => return false,
        };
        let Ok(edits) = result else {
            return false;
        };
        if edits.is_empty() {
            return false;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return false;
        };
        let resolved = resolve_edits(&self.tabs[index].doc, &edits, encoding, None);
        let changed = apply_format_edits(&mut self.tabs[index].doc, &resolved);
        if changed {
            let tab = &mut self.tabs[index];
            tab.highlight.clear();
            tab.find.invalidate();
            tab.bracket_cache = None;
        }
        changed
    }

    pub(in crate::app) fn lsp_format_document(&mut self) {
        let Some(index) = self.active_tab else {
            self.push_status("Open a file before formatting", StatusKind::Info);
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            self.push_status("Save the file before formatting", StatusKind::Info);
            return;
        };
        let tab_id = self.tabs[index].id;
        let (ready, supports) = self.lsp_server_supports(&path, LspFeature::Formatting);
        if !ready || !supports {
            let message = self.lsp_unavailable_message(&path, "formatting");
            self.push_status(message, StatusKind::Info);
            return;
        }
        self.lsp_flush_tab(tab_id);
        let options = FormattingOptions {
            tab_size: self.settings.tab_width.max(1) as u32,
            insert_spaces: self.settings.insert_spaces,
        };
        let Some(receiver) = self
            .lsp
            .service
            .as_mut()
            .and_then(|service| service.request_formatting(&path, options))
        else {
            let message = self.lsp_unavailable_message(&path, "formatting");
            self.push_status(message, StatusKind::Info);
            return;
        };
        self.lsp.pending.push(PendingOp {
            tab_id,
            path,
            kind: PendingKind::Formatting {
                receiver,
                version: self.tabs[index].doc.version(),
            },
        });
    }

    pub(super) fn lsp_finish_formatting(
        &mut self,
        tab_id: u64,
        path: &Path,
        version: u64,
        result: Result<Vec<TextEdit>, String>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if !matches_request(&self.tabs[index].doc, path, version) {
            self.push_status(
                "Formatting skipped because the document changed",
                StatusKind::Info,
            );
            return;
        }
        let edits = match result {
            Ok(edits) => edits,
            Err(error) => {
                self.push_toast(ToastKind::Error, format!("Formatting failed: {error}"));
                return;
            }
        };
        let encoding = self.lsp_encoding_for_path(path);
        let tab = &mut self.tabs[index];
        let resolved = resolve_edits(&tab.doc, &edits, encoding, None);
        if apply_format_edits(&mut tab.doc, &resolved) {
            tab.highlight.clear();
            tab.find.invalidate();
            tab.bracket_cache = None;
            tab.blink_reset = Instant::now();
            tab.reveal_cursor = true;
            self.push_status("Formatted document", StatusKind::Success);
        } else {
            self.push_status("Document is already formatted", StatusKind::Info);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_formatting_requires_the_original_path_and_version() {
        let mut doc = Document::from_text("abc");
        let path = Path::new("main.rs");
        doc.update_path(path.into());
        let version = doc.version();
        assert!(matches_request(&doc, path, version));
        assert!(!matches_request(&doc, Path::new("renamed.rs"), version));
        doc.insert_text("d");
        assert!(!matches_request(&doc, path, version));
    }
}
