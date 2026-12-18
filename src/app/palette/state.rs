//! Palette mode, state and the entry cache.
//!
//! `PaletteState` lives in `SnowApp::palette_overlay` while the overlay is open.
//! `refresh` rebuilds entries only when the effective mode, query, workspace
//! generation, open tabs or active document version change; `PaletteCacheKey`
//! encodes exactly those inputs so typing does not rescan the workspace needlessly.

use std::path::{Path, PathBuf};

use crate::app::{Tab, WorkspaceState};

use super::entries::{
    PaletteEntry, build_command_entries, build_file_entries, build_symbol_entries,
    build_task_entries,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum PaletteMode {
    Files,
    Commands,
    Symbols,
    Tasks,
}

#[derive(Clone, PartialEq, Eq)]
struct PaletteCacheKey {
    mode: PaletteMode,
    query: String,
    generation: u64,
    open_tabs: Vec<PathBuf>,
    active_document: Option<(u64, u64)>,
}

pub(in crate::app) struct PaletteState {
    pub(in crate::app) mode: PaletteMode,
    pub(in crate::app) query: String,
    pub(in crate::app) selected: usize,
    pub(in crate::app) needs_focus: bool,
    pub(super) entries: Vec<PaletteEntry>,
    cache_key: Option<PaletteCacheKey>,
}

impl PaletteState {
    pub(in crate::app) fn new(mode: PaletteMode) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            needs_focus: true,
            entries: Vec::new(),
            cache_key: None,
        }
    }

    pub(super) fn effective_mode(&self) -> PaletteMode {
        if self.query.starts_with('>') {
            PaletteMode::Commands
        } else if self.query.starts_with('@') {
            PaletteMode::Symbols
        } else {
            self.mode
        }
    }

    pub(super) fn refresh(
        &mut self,
        workspace: Option<&WorkspaceState>,
        tabs: &[Tab],
        active_tab: Option<usize>,
        generation: u64,
        task_config: &crate::tasks::config::TaskConfig,
    ) {
        let effective_mode = self.effective_mode();
        let open_tabs: Vec<PathBuf> = tabs
            .iter()
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let active_document = active_tab
            .and_then(|index| tabs.get(index))
            .map(|tab| (tab.id, tab.doc.version()));
        let key = PaletteCacheKey {
            mode: effective_mode,
            query: self.query.clone(),
            generation,
            open_tabs: open_tabs.clone(),
            active_document,
        };
        if self.cache_key.as_ref() == Some(&key) {
            return;
        }
        let query_changed = self
            .cache_key
            .as_ref()
            .is_none_or(|old| old.mode != key.mode || old.query != key.query);
        let raw_query = self
            .query
            .strip_prefix('>')
            .or_else(|| self.query.strip_prefix('@'))
            .unwrap_or(self.query.as_str());
        let entries = match effective_mode {
            PaletteMode::Commands => build_command_entries(raw_query),
            PaletteMode::Files => build_file_entries(raw_query, workspace, &open_tabs),
            PaletteMode::Symbols => active_tab
                .and_then(|index| tabs.get(index))
                .map(|tab| build_symbol_entries(raw_query, tab.language, tab.doc.text()))
                .unwrap_or_default(),
            PaletteMode::Tasks => build_task_entries(raw_query, task_config),
        };
        self.entries = entries;
        if query_changed || self.entries.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.entries.len() - 1);
        }
        self.cache_key = Some(key);
    }
}
