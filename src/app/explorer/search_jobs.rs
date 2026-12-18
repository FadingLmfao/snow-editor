//! Background project-search and replace workers for the sidebar search panel.
//!
//! Searches run on a worker thread against a shared `WorkspaceIndex` and report
//! through a channel. `advance_project_search` polls that channel once per frame,
//! applies the debounce, and discards results whose `SearchKey` no longer matches
//! the current query/options/workspace. Replace works the same way, except its
//! report is applied on the UI thread so open tabs can be reloaded safely.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use super::{ReplaceJob, SearchJob, SearchKey};
use crate::app::palette::Dialog;
use crate::app::{SnowApp, StatusKind, ToastKind, displayable_path};
use crate::workspace::{
    ReplaceReport, SearchError, SearchOptions, SearchResult, replace_workspace, search_workspace,
};

/// Wait this long after the last query/option edit before launching a search.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(180);

impl SnowApp {
    pub(super) fn current_search_key(&self) -> Option<SearchKey> {
        if self.workspace.is_none() || self.search.query.trim().is_empty() {
            return None;
        }
        Some(SearchKey {
            query: self.search.query.clone(),
            case_sensitive: self.search.case_sensitive,
            use_regex: self.search.use_regex,
            workspace_generation: self.workspace_generation,
        })
    }

    /// Poll the background search worker and schedule a new search when the
    /// query/options/workspace changed. Called once per frame.
    pub(in crate::app) fn advance_project_search(&mut self, ctx: &egui::Context) {
        let mut completed: Option<(SearchKey, Result<SearchResult, SearchError>)> = None;
        if let Some(job) = &self.search.job {
            match job.rx.try_recv() {
                Ok(outcome) => {
                    completed = Some((job.key.clone(), outcome));
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(60));
                }
                Err(TryRecvError::Disconnected) => {
                    self.search.job = None;
                    self.search.error = Some("The search worker stopped unexpectedly.".to_owned());
                }
            }
        }
        if let Some((key, outcome)) = completed {
            self.search.job = None;
            if self.current_search_key().as_ref() == Some(&key) {
                match outcome {
                    Ok(result) => {
                        self.search.result = Some(result);
                        self.search.error = None;
                    }
                    Err(error) => {
                        self.search.result = None;
                        self.search.error = Some(error.to_string());
                    }
                }
                self.search.result_key = Some(key);
            }
        }

        let Some(key) = self.current_search_key() else {
            self.search.result = None;
            self.search.error = None;
            self.search.result_key = None;
            self.search.job = None;
            return;
        };
        if self.search.job.is_some() {
            // A worker is already running. If it is for a stale key, its
            // result will be discarded on arrival and a fresh job spawned then.
            ctx.request_repaint_after(Duration::from_millis(40));
            return;
        }
        if self.search.result_key.as_ref() == Some(&key) {
            return;
        }
        let Some(last_edited) = self.search.last_edited else {
            self.search.last_edited = Some(Instant::now());
            ctx.request_repaint_after(SEARCH_DEBOUNCE);
            return;
        };
        let elapsed = last_edited.elapsed();
        if elapsed < SEARCH_DEBOUNCE {
            ctx.request_repaint_after(SEARCH_DEBOUNCE - elapsed);
            return;
        }
        let Some(index) = self
            .workspace
            .as_ref()
            .map(|state| std::sync::Arc::clone(&state.index))
        else {
            return;
        };
        let options = SearchOptions {
            case_sensitive: self.search.case_sensitive,
            use_regex: self.search.use_regex,
            max_results: 500,
        };
        let query = self.search.query.clone();
        let job_key = key.clone();
        let (tx, rx) = channel();
        thread::spawn(move || {
            let outcome = search_workspace(&index, &query, &options);
            let _ = tx.send(outcome);
        });
        self.search.job = Some(SearchJob { rx, key: job_key });
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    pub(super) fn mark_search_dirty(&mut self) {
        self.search.last_edited = Some(Instant::now());
        self.search.result_key = None;
    }

    pub(in crate::app) fn force_search(&mut self) {
        self.search.last_edited = Some(Instant::now() - SEARCH_DEBOUNCE - Duration::from_millis(5));
        self.search.result_key = None;
    }

    /// Poll the background replace worker and apply its report.
    pub(in crate::app) fn advance_project_replace(&mut self, ctx: &egui::Context) {
        let mut completed = None;
        if let Some(job) = &self.search.replace_job {
            match job.rx.try_recv() {
                Ok(outcome) => completed = Some((outcome, job.generation)),
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(70));
                }
                Err(TryRecvError::Disconnected) => {
                    self.search.replace_job = None;
                    self.push_toast(
                        ToastKind::Error,
                        "The replace worker stopped unexpectedly.".to_owned(),
                    );
                }
            }
        }
        let Some((outcome, generation)) = completed else {
            return;
        };
        self.search.replace_job = None;
        if generation != self.workspace_generation {
            return;
        }
        match outcome {
            Ok(report) => self.finish_project_replace(report),
            Err(error) => {
                self.push_toast(ToastKind::Error, format!("Replace failed: {error}"));
            }
        }
    }

    fn finish_project_replace(&mut self, report: ReplaceReport) {
        let mut reload_errors = 0usize;
        for index in 0..self.tabs.len() {
            let should_reload = {
                let tab = &self.tabs[index];
                !tab.doc.is_dirty()
                    && tab
                        .doc
                        .path()
                        .is_some_and(|path| report.files_changed.iter().any(|p| p == path))
            };
            if should_reload && self.reload_tab_preserving_cursor(index).is_err() {
                reload_errors += 1;
            }
        }
        let mut summary = format!(
            "Replaced {} match{} in {} file{}",
            report.replacements,
            if report.replacements == 1 { "" } else { "es" },
            report.files_changed.len(),
            if report.files_changed.len() == 1 {
                ""
            } else {
                "s"
            }
        );
        if report.skipped_unsaved > 0 {
            summary.push_str(&format!(" · skipped {} unsaved", report.skipped_unsaved));
        }
        if !report.failed.is_empty() {
            summary.push_str(&format!(" · {} failed", report.failed.len()));
        }
        if reload_errors > 0 {
            summary.push_str(&format!(" · {reload_errors} reload error(s)"));
        }
        self.push_status(
            summary,
            if report.failed.is_empty() && reload_errors == 0 {
                StatusKind::Success
            } else {
                StatusKind::Error
            },
        );
        if let Some((path, error)) = report.failed.first() {
            self.push_toast(
                ToastKind::Error,
                format!(
                    "Could not update `{}`: {error}",
                    displayable_path(path).display()
                ),
            );
        }
        self.force_search();
        self.request_git_refresh();
    }

    pub(in crate::app) fn request_project_replace(&mut self) {
        let Some(key) = self.current_search_key() else {
            self.push_status("Type a search query first", StatusKind::Info);
            return;
        };
        let current = self.search.result_key.as_ref() == Some(&key) && self.search.job.is_none();
        let Some(result) = self.search.result.as_ref().filter(|_| current) else {
            self.push_status(
                "Wait for the search to finish before replacing",
                StatusKind::Info,
            );
            return;
        };
        if result.hits.is_empty() {
            self.push_status("No matches to replace", StatusKind::Info);
            return;
        }
        if self.search.replace_job.is_some() {
            self.push_status("A replace is already running", StatusKind::Info);
            return;
        }
        let files = result
            .hits
            .iter()
            .map(|hit| &hit.path)
            .collect::<HashSet<_>>()
            .len();
        let hits = result.hits.len();
        self.dialog = Some(Dialog::ReplaceAll {
            query: key.query,
            replacement: self.search.replace_query.clone(),
            case_sensitive: key.case_sensitive,
            use_regex: key.use_regex,
            hits,
            files,
        });
        self.suppress_editor_input = true;
    }

    pub(in crate::app) fn start_project_replace(
        &mut self,
        query: String,
        replacement: String,
        case_sensitive: bool,
        use_regex: bool,
    ) {
        if self.search.replace_job.is_some() {
            self.push_status("A replace is already running", StatusKind::Info);
            return;
        }
        let Some(index) = self
            .workspace
            .as_ref()
            .map(|state| std::sync::Arc::clone(&state.index))
        else {
            return;
        };
        let unsaved_paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| tab.doc.is_dirty())
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let generation = self.workspace_generation;
        let (sender, receiver) = channel();
        self.search.replace_job = Some(ReplaceJob {
            rx: receiver,
            generation,
        });
        self.push_status("Replacing across files…", StatusKind::Info);
        thread::spawn(move || {
            let options = SearchOptions {
                case_sensitive,
                use_regex,
                max_results: 500,
            };
            let outcome = replace_workspace(&index, &query, &replacement, &options, &unsaved_paths);
            let _ = sender.send(outcome);
        });
    }
}
