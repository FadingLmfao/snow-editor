//! Workspace lifecycle and synchronisation: background folder scans, applying
//! scan results, external file/tree change detection, reveal-in-tree and
//! workspace task reload.
//!
//! File watching compares on-disk fingerprints with the state owned by tabs;
//! the actual reload/revert of a tab stays in [`super::tabs`] and the automatic
//! save decision stays in [`super::session`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use eframe::egui::Context;

use crate::tasks::config::{self, TaskConfig};
use crate::workspace::watch::{self, FileStamp, WatchAction};
use crate::workspace::{self, WorkspaceIndex};

use super::displayable_path;
use super::state::{Activity, ScanJob, ScanKind, SnowApp, StatusKind, ToastKind, WorkspaceState};

impl SnowApp {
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

    pub(super) fn poll_workspace_scan(&mut self, ctx: &Context) {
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
    pub(super) fn update_tree_watch_parent(&mut self, file_path: &Path) {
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
}
