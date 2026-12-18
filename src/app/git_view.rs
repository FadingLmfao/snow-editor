//! Git status state, background worker polling and the sidebar Git panel.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Rect, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use super::palette::Dialog;
use super::widgets::{self, ButtonKind};
use super::{SnowApp, StatusKind, ToastKind};
use crate::git::{self, GitStatus, status_label};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, mono, sans, with_alpha};

struct GitJob {
    rx: Receiver<Result<GitStatus, String>>,
    generation: u64,
}

pub(super) enum GitAction {
    Stage {
        repo_root: PathBuf,
        paths: Vec<String>,
    },
    Unstage {
        repo_root: PathBuf,
        paths: Vec<String>,
    },
    Commit {
        repo_root: PathBuf,
        message: String,
    },
}

struct GitActionOutcome {
    message: String,
}

#[derive(Default)]
pub(super) struct GitState {
    status: Option<GitStatus>,
    error: Option<String>,
    loading: bool,
    job: Option<GitJob>,
    action_job: Option<Receiver<Result<GitActionOutcome, String>>>,
    pending_refresh: bool,
}

impl GitState {
    pub(super) fn status(&self) -> Option<&GitStatus> {
        self.status.as_ref()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn loading(&self) -> bool {
        self.loading
    }

    /// Populate the panel with stable sample data for UI screenshots.
    #[cfg(debug_assertions)]
    pub(super) fn fixture_demo(&mut self, workspace_root: Option<&Path>) {
        let root = workspace_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let entries = [
            ("src/main.rs", 'M'),
            ("src/query.rs", 'U'),
            ("README.md", 'M'),
            ("docs/design.md", 'D'),
            ("src/workspace.rs", 'A'),
        ]
        .into_iter()
        .map(|(display, status)| git::GitEntry {
            path: root.join(display),
            display: display.to_owned(),
            relative: display.to_owned(),
            status,
            staged: status == 'A' || status == 'M',
        })
        .collect();
        self.status = Some(GitStatus {
            repo_root: root,
            branch: "main".to_owned(),
            upstream: Some("origin/main".to_owned()),
            ahead: 1,
            behind: 0,
            entries,
        });
        self.error = None;
        self.loading = false;
        self.job = None;
        self.action_job = None;
        self.pending_refresh = false;
    }
}

impl SnowApp {
    /// Drop stale Git state (used when a new workspace scan finishes).
    pub(super) fn reset_git(&mut self) {
        self.git = GitState::default();
    }

    /// Request a background refresh. Single-flight: a request made while a
    /// worker is running queues one follow-up refresh.
    pub(super) fn request_git_refresh(&mut self) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            self.git.status = None;
            self.git.error = None;
            self.git.loading = false;
            self.git.job = None;
            self.git.pending_refresh = false;
            return;
        };
        if self.git.job.is_some() {
            self.git.pending_refresh = true;
            return;
        }
        let generation = self.workspace_generation;
        let (sender, receiver) = channel();
        self.git.loading = true;
        self.git.job = Some(GitJob {
            rx: receiver,
            generation,
        });
        thread::spawn(move || {
            let _ = sender.send(git::read_status(&root));
        });
    }

    /// Poll the Git worker; called once per frame before drawing.
    pub(super) fn advance_git(&mut self, ctx: &egui::Context) {
        let mut action_outcome: Option<Result<GitActionOutcome, String>> = None;
        if let Some(receiver) = &self.git.action_job {
            match receiver.try_recv() {
                Ok(outcome) => action_outcome = Some(outcome),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    action_outcome =
                        Some(Err("The Git action worker stopped unexpectedly.".to_owned()));
                }
            }
        }
        if let Some(outcome) = action_outcome {
            self.git.action_job = None;
            match outcome {
                Ok(outcome) => {
                    self.push_status(outcome.message, StatusKind::Success);
                }
                Err(error) => self.push_toast(ToastKind::Error, error),
            }
            self.request_git_refresh();
        }
        let mut completed: Option<(Result<GitStatus, String>, u64)> = None;
        let mut disconnected = false;
        if let Some(job) = &self.git.job {
            match job.rx.try_recv() {
                Ok(result) => completed = Some((result, job.generation)),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => disconnected = true,
            }
        }
        if let Some((result, generation)) = completed {
            self.git.job = None;
            self.git.loading = false;
            if generation == self.workspace_generation {
                match result {
                    Ok(status) => {
                        self.git.status = Some(status);
                        self.git.error = None;
                    }
                    Err(error) => {
                        self.git.status = None;
                        self.git.error = Some(error);
                    }
                }
            }
            if self.git.pending_refresh {
                self.git.pending_refresh = false;
                self.request_git_refresh();
            }
        } else if disconnected {
            self.git.job = None;
            self.git.loading = false;
            if self.git.error.is_none() {
                self.git.error = Some("The Git status worker stopped unexpectedly.".to_owned());
            }
            if self.git.pending_refresh {
                self.git.pending_refresh = false;
                self.request_git_refresh();
            }
        }
        if self.git.job.is_some() || self.git.action_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if self.git.pending_refresh {
            self.request_git_refresh();
        }
    }

    pub(super) fn start_git_action(&mut self, action: GitAction) {
        if self.git.action_job.is_some() {
            self.push_status("A Git action is already running", StatusKind::Info);
            return;
        }
        let pending = match &action {
            GitAction::Stage { paths, .. } => format!(
                "Staging {} file{}…",
                paths.len(),
                if paths.len() == 1 { "" } else { "s" }
            ),
            GitAction::Unstage { paths, .. } => format!(
                "Unstaging {} file{}…",
                paths.len(),
                if paths.len() == 1 { "" } else { "s" }
            ),
            GitAction::Commit { .. } => "Committing…".to_owned(),
        };
        let (sender, receiver) = channel();
        self.git.action_job = Some(receiver);
        self.push_status(pending, StatusKind::Info);
        thread::spawn(move || {
            let outcome = match action {
                GitAction::Stage { repo_root, paths } => {
                    git::stage_paths(&repo_root, &paths).map(|()| GitActionOutcome {
                        message: format!(
                            "Staged {} file{}",
                            paths.len(),
                            if paths.len() == 1 { "" } else { "s" }
                        ),
                    })
                }
                GitAction::Unstage { repo_root, paths } => git::unstage_paths(&repo_root, &paths)
                    .map(|()| GitActionOutcome {
                        message: format!(
                            "Unstaged {} file{}",
                            paths.len(),
                            if paths.len() == 1 { "" } else { "s" }
                        ),
                    }),
                GitAction::Commit { repo_root, message } => {
                    git::commit(&repo_root, &message).map(|output| GitActionOutcome {
                        message: output.lines().next().unwrap_or("Committed").to_owned(),
                    })
                }
            };
            let _ = sender.send(outcome);
        });
    }

    pub(super) fn request_git_commit_dialog(&mut self) {
        if self.workspace.is_none() {
            self.push_status("Open a folder before committing", StatusKind::Info);
            return;
        }
        let Some(status) = self.git.status() else {
            self.push_status("Git status is still loading", StatusKind::Info);
            return;
        };
        let staged = status.entries.iter().filter(|entry| entry.staged).count();
        if staged == 0 {
            self.push_status(
                "Nothing staged to commit — stage a file first",
                StatusKind::Info,
            );
            return;
        }
        self.dialog = Some(Dialog::GitCommit {
            message: String::new(),
            needs_focus: true,
            error: None,
        });
        self.suppress_editor_input = true;
    }

    pub(super) fn start_git_commit(&mut self, message: String) {
        let Some(repo_root) = self.git.status().map(|status| status.repo_root.clone()) else {
            self.push_toast(ToastKind::Error, "Git repository is not ready.".to_owned());
            return;
        };
        self.start_git_action(GitAction::Commit { repo_root, message });
    }

    pub(super) fn show_git_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let mut refresh_clicked = false;
        let mut clicked_path: Option<PathBuf> = None;
        let mut diff_request: Option<(PathBuf, String, String)> = None;
        enum PanelAction {
            Stage(Vec<String>),
            Unstage(Vec<String>),
            OpenCommit,
        }
        let mut panel_action: Option<PanelAction> = None;

        if self.workspace.is_none() {
            let mut y = rect.top() + 36.0;
            paint_icon(
                ui.painter(),
                Rect::from_center_size(pos2(rect.center().x, y + 8.0), Vec2::splat(28.0)),
                Icon::Branch,
                IconStyle::new(with_alpha(palette.accent, 0.6)).stroke(1.3),
            );
            y += 46.0;
            ui.painter().text(
                pos2(rect.center().x, y),
                Align2::CENTER_TOP,
                "No folder open",
                medium(13.0),
                palette.text,
            );
            y += 24.0;
            let hint = ui.painter().layout(
                "Open a folder to see its Git branch and working-tree changes.".to_owned(),
                sans(11.5),
                palette.text_muted,
                rect.width() - 56.0,
            );
            ui.painter().galley(
                pos2(rect.center().x - hint.size().x / 2.0, y),
                hint,
                Color32::PLACEHOLDER,
            );
            return;
        }

        if let Some(status) = self.git.status() {
            // Branch card.
            let card = Rect::from_min_size(
                pos2(rect.left() + 12.0, rect.top() + 8.0),
                vec2(rect.width() - 24.0, 56.0),
            );
            widgets::paint_surface(ui, card, 9, palette.raised, palette.border);
            let painter = ui.painter().with_clip_rect(card);
            paint_icon(
                &painter,
                Rect::from_center_size(
                    pos2(card.left() + 22.0, card.top() + 19.0),
                    Vec2::splat(14.0),
                ),
                Icon::Branch,
                IconStyle::new(palette.accent).stroke(1.4),
            );
            let branch_galley = widgets::truncated_galley(
                &ctx,
                &status.branch,
                medium(12.5),
                palette.text,
                card.width() - 92.0,
            );
            painter.galley(
                pos2(
                    card.left() + 34.0,
                    card.top() + 19.0 - branch_galley.size().y / 2.0,
                ),
                branch_galley,
                Color32::PLACEHOLDER,
            );
            let remote = match &status.upstream {
                Some(upstream) => {
                    let mut label = format!("tracking {upstream}");
                    if status.ahead > 0 {
                        label.push_str(&format!("  ↑{}", status.ahead));
                    }
                    if status.behind > 0 {
                        label.push_str(&format!("  ↓{}", status.behind));
                    }
                    label
                }
                None => "local branch".to_owned(),
            };
            let remote_galley = widgets::truncated_galley(
                &ctx,
                &remote,
                sans(10.0),
                palette.text_faint,
                card.width() - 70.0,
            );
            painter.galley(
                pos2(card.left() + 34.0, card.top() + 37.0),
                remote_galley,
                Color32::PLACEHOLDER,
            );
            // Refresh button at the card's right edge.
            let refresh_rect = Rect::from_center_size(
                pos2(card.right() - 20.0, card.top() + 19.0),
                vec2(26.0, 26.0),
            );
            if widgets::icon_button(
                ui,
                "git-refresh",
                refresh_rect,
                Icon::Refresh,
                self.git.loading(),
                Some("Refresh Git status"),
                palette,
            )
            .clicked()
            {
                refresh_clicked = true;
            }

            // Stage-all and commit actions.
            let entries = &status.entries;
            let repo_root = status.repo_root.clone();
            let staged_count = entries.iter().filter(|entry| entry.staged).count();
            let unstaged_paths: Vec<String> = entries
                .iter()
                .filter(|entry| !entry.staged)
                .map(|entry| entry.relative.clone())
                .collect();
            let mut changes_y = card.bottom() + 16.0;
            if !entries.is_empty() {
                let actions_y = card.bottom() + 10.0;
                let stage_all_rect =
                    Rect::from_min_size(pos2(rect.left() + 12.0, actions_y), vec2(92.0, 28.0));
                let commit_rect = Rect::from_min_size(
                    pos2(rect.right() - 12.0 - 104.0, actions_y),
                    vec2(104.0, 28.0),
                );
                if widgets::button(
                    ui,
                    "git-stage-all",
                    stage_all_rect,
                    "Stage all",
                    Some(Icon::Plus),
                    ButtonKind::Secondary,
                    palette,
                )
                .clicked()
                    && !unstaged_paths.is_empty()
                {
                    panel_action = Some(PanelAction::Stage(unstaged_paths.clone()));
                }
                let commit_label = if staged_count > 0 {
                    format!("Commit ({staged_count})")
                } else {
                    "Commit".to_owned()
                };
                if widgets::button(
                    ui,
                    "git-commit",
                    commit_rect,
                    &commit_label,
                    Some(Icon::Check),
                    if staged_count > 0 {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Ghost
                    },
                    palette,
                )
                .clicked()
                {
                    panel_action = Some(PanelAction::OpenCommit);
                }
                changes_y = card.bottom() + 48.0;
            }

            // Changes header.
            let label =
                widgets::tracked_galley(&ctx, "CHANGES", medium(9.0), palette.text_faint, 1.4);
            ui.painter().galley(
                pos2(rect.left() + 16.0, changes_y),
                label,
                Color32::PLACEHOLDER,
            );
            let count_text = if self.git.loading() {
                format!("{} · refreshing…", entries.len())
            } else {
                entries.len().to_string()
            };
            let count =
                widgets::tracked_galley(&ctx, &count_text, medium(9.0), palette.text_faint, 1.0);
            ui.painter().galley(
                pos2(rect.right() - 16.0 - count.size().x, changes_y),
                count,
                Color32::PLACEHOLDER,
            );
            let list_rect = Rect::from_min_max(
                pos2(rect.left(), changes_y + 20.0),
                pos2(rect.right(), rect.bottom() - 8.0),
            );
            if entries.is_empty() {
                let mut y = list_rect.top() + 22.0;
                paint_icon(
                    ui.painter(),
                    Rect::from_center_size(pos2(rect.center().x, y + 8.0), Vec2::splat(22.0)),
                    Icon::Check,
                    IconStyle::new(with_alpha(palette.green, 0.8)).stroke(1.4),
                );
                y += 30.0;
                ui.painter().text(
                    pos2(rect.center().x, y),
                    Align2::CENTER_TOP,
                    "Working tree clean",
                    sans(12.0),
                    palette.text_muted,
                );
                y += 20.0;
                ui.painter().text(
                    pos2(rect.center().x, y),
                    Align2::CENTER_TOP,
                    "No uncommitted changes in this repository.",
                    sans(10.5),
                    palette.text_faint,
                );
            } else {
                let mut clicked_in_list: Option<PathBuf> = None;
                let mut row_action: Option<(bool, Vec<String>)> = None;
                ui.scope_builder(eframe::egui::UiBuilder::new().max_rect(list_rect), |ui| {
                    ScrollArea::vertical()
                        .id_salt("snow-git-scroll")
                        .auto_shrink([false, false])
                        .content_margin(egui::Margin::ZERO)
                        .show_rows(ui, 28.0, entries.len(), |ui, range| {
                            for index in range {
                                let entry = &entries[index];
                                let (row_rect, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 28.0),
                                    Sense::click(),
                                );
                                let response = response
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(format!(
                                        "{} — {} (click to open)",
                                        entry.relative,
                                        status_label(entry.status)
                                    ));
                                let action_rect = Rect::from_min_size(
                                    pos2(
                                        row_rect.right() - 12.0 - 52.0,
                                        row_rect.center().y - 10.0,
                                    ),
                                    vec2(52.0, 20.0),
                                );
                                let action_response = ui
                                    .interact(
                                        action_rect,
                                        Id::new(("git-row-action", entry.relative.as_str())),
                                        Sense::click(),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(if entry.staged {
                                        "Unstage this file"
                                    } else {
                                        "Stage this file"
                                    });
                                let diff_rect = Rect::from_min_size(
                                    pos2(
                                        row_rect.right() - 12.0 - 52.0 - 4.0 - 24.0,
                                        row_rect.center().y - 10.0,
                                    ),
                                    vec2(24.0, 20.0),
                                );
                                let diff_response = widgets::icon_button(
                                    ui,
                                    ("git-row-diff", entry.relative.as_str()),
                                    diff_rect,
                                    Icon::Diff,
                                    false,
                                    Some("View diff"),
                                    palette,
                                );
                                let row_hovered = response.hovered()
                                    && !action_response.hovered()
                                    && !diff_response.hovered();
                                let painter = ui.painter().with_clip_rect(row_rect);
                                let pill = row_rect.shrink2(vec2(8.0, 1.0));
                                if row_hovered {
                                    painter.rect_filled(pill, CornerRadius::same(6), palette.hover);
                                }
                                let color = git_status_color(entry.status, palette);
                                let badge = Rect::from_center_size(
                                    pos2(row_rect.left() + 24.0, row_rect.center().y),
                                    vec2(18.0, 18.0),
                                );
                                painter.rect_filled(
                                    badge,
                                    CornerRadius::same(5),
                                    with_alpha(color, 0.16),
                                );
                                let badge_galley = painter.layout_no_wrap(
                                    entry.status.to_string(),
                                    mono(9.5),
                                    color,
                                );
                                painter.galley(
                                    pos2(
                                        badge.center().x - badge_galley.size().x / 2.0,
                                        badge.center().y - badge_galley.size().y / 2.0,
                                    ),
                                    badge_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let max_width = (row_rect.right() - 38.0 - 96.0).max(30.0);
                                let name_galley = widgets::truncated_galley(
                                    &ctx,
                                    &entry.display,
                                    sans(11.5),
                                    if row_hovered {
                                        palette.text
                                    } else {
                                        palette.text_muted
                                    },
                                    max_width,
                                );
                                painter.galley(
                                    pos2(
                                        row_rect.left() + 38.0,
                                        row_rect.center().y - name_galley.size().y / 2.0,
                                    ),
                                    name_galley,
                                    Color32::PLACEHOLDER,
                                );
                                painter.rect_filled(
                                    action_rect,
                                    CornerRadius::same(5),
                                    if action_response.hovered() {
                                        palette.hover
                                    } else {
                                        palette.raised
                                    },
                                );
                                painter.rect_stroke(
                                    action_rect,
                                    CornerRadius::same(5),
                                    Stroke::new(1.0, palette.border),
                                    StrokeKind::Inside,
                                );
                                let action_galley = painter.layout_no_wrap(
                                    if entry.staged { "Unstage" } else { "Stage" }.to_owned(),
                                    sans(9.0),
                                    if action_response.hovered() {
                                        palette.text
                                    } else {
                                        palette.text_muted
                                    },
                                );
                                painter.galley(
                                    pos2(
                                        action_rect.center().x - action_galley.size().x / 2.0,
                                        action_rect.center().y - action_galley.size().y / 2.0,
                                    ),
                                    action_galley,
                                    Color32::PLACEHOLDER,
                                );
                                if diff_response.clicked() {
                                    diff_request = Some((
                                        repo_root.clone(),
                                        entry.relative.clone(),
                                        entry.display.clone(),
                                    ));
                                } else if action_response.clicked() {
                                    row_action = Some((entry.staged, vec![entry.relative.clone()]));
                                }
                                if response.clicked()
                                    && !action_response.hovered()
                                    && !diff_response.hovered()
                                {
                                    clicked_in_list = Some(entry.path.clone());
                                }
                            }
                        });
                });
                if let Some((was_staged, paths)) = row_action {
                    panel_action = Some(if was_staged {
                        PanelAction::Unstage(paths)
                    } else {
                        PanelAction::Stage(paths)
                    });
                }
                clicked_path = clicked_in_list;
            }
        } else if let Some(error) = self.git.error() {
            let panel = Rect::from_min_size(
                pos2(rect.left() + 12.0, rect.top() + 10.0),
                vec2(rect.width() - 24.0, 150.0),
            );
            widgets::paint_surface(ui, panel, 9, palette.raised, palette.border);
            let painter = ui.painter().with_clip_rect(panel);
            paint_icon(
                &painter,
                Rect::from_center_size(
                    pos2(panel.center().x, panel.top() + 28.0),
                    Vec2::splat(24.0),
                ),
                Icon::Alert,
                IconStyle::new(palette.text_faint).stroke(1.4),
            );
            let galley = painter.layout(
                error.to_owned(),
                sans(11.5),
                palette.text_muted,
                panel.width() - 32.0,
            );
            painter.galley(
                pos2(panel.center().x - galley.size().x / 2.0, panel.top() + 48.0),
                galley,
                Color32::PLACEHOLDER,
            );
            let button = Rect::from_center_size(
                pos2(panel.center().x, panel.bottom() - 28.0),
                vec2(132.0, 32.0),
            );
            if widgets::button(
                ui,
                "git-error-refresh",
                button,
                "Refresh",
                Some(Icon::Refresh),
                widgets::ButtonKind::Secondary,
                palette,
            )
            .clicked()
            {
                refresh_clicked = true;
            }
        } else {
            let mut y = rect.top() + 44.0;
            paint_icon(
                ui.painter(),
                Rect::from_center_size(pos2(rect.center().x, y), Vec2::splat(24.0)),
                Icon::Branch,
                IconStyle::new(with_alpha(palette.accent, 0.65)).stroke(1.4),
            );
            y += 34.0;
            ui.painter().text(
                pos2(rect.center().x, y),
                Align2::CENTER_TOP,
                "Checking repository…",
                sans(11.5),
                palette.text_muted,
            );
        }

        if refresh_clicked {
            self.request_git_refresh();
            self.suppress_editor_input = true;
        }
        if let Some(path) = clicked_path {
            widgets::clear_text_focus(&ctx);
            self.open_file(&path);
            self.suppress_editor_input = true;
        }
        if let Some(action) = panel_action
            && let Some(repo_root) = self.git.status().map(|status| status.repo_root.clone())
        {
            match action {
                PanelAction::Stage(paths) => {
                    self.start_git_action(GitAction::Stage { repo_root, paths })
                }
                PanelAction::Unstage(paths) => {
                    self.start_git_action(GitAction::Unstage { repo_root, paths })
                }
                PanelAction::OpenCommit => self.request_git_commit_dialog(),
            }
            self.suppress_editor_input = true;
        }
        if let Some((repo_root, relative, display)) = diff_request {
            match crate::git::diff_for_path(&repo_root, &relative) {
                Ok(text) if !text.trim().is_empty() => {
                    self.open_diff(format!("Git diff · {display}"), &text);
                }
                Ok(_) => self.push_status("No Git changes to show for this file", StatusKind::Info),
                Err(error) => self.push_toast(ToastKind::Error, error),
            }
            self.suppress_editor_input = true;
        }
    }
}

pub(super) fn git_status_color(status: char, palette: &Palette) -> Color32 {
    match status {
        'M' => palette.amber,
        'A' | 'U' => palette.green,
        'D' | '!' => palette.rose,
        'R' | 'C' => palette.accent,
        _ => palette.text_muted,
    }
}
