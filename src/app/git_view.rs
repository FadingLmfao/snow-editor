//! Git status state, background worker polling and the sidebar Git panel.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Rect, ScrollArea, Sense, Ui, Vec2, pos2, vec2,
};

use super::SnowApp;
use super::widgets;
use crate::git::{self, GitStatus, status_label};
use crate::icons::{Icon, IconStyle, paint_icon};
use crate::theme::{Palette, medium, mono, sans, with_alpha};

struct GitJob {
    rx: Receiver<Result<GitStatus, String>>,
    generation: u64,
}

#[derive(Default)]
pub(super) struct GitState {
    status: Option<GitStatus>,
    error: Option<String>,
    loading: bool,
    job: Option<GitJob>,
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
        if self.git.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if self.git.pending_refresh {
            self.request_git_refresh();
        }
    }

    pub(super) fn show_git_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let mut refresh_clicked = false;
        let mut clicked_path: Option<PathBuf> = None;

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

            // Changes header.
            let entries = &status.entries;
            let changes_y = card.bottom() + 16.0;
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
                                let painter = ui.painter().with_clip_rect(row_rect);
                                let pill = row_rect.shrink2(vec2(8.0, 1.0));
                                if response.hovered() {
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
                                let max_width = (row_rect.right() - 38.0 - 34.0).max(30.0);
                                let name_galley = widgets::truncated_galley(
                                    &ctx,
                                    &entry.display,
                                    sans(11.5),
                                    if response.hovered() {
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
                                if entry.staged {
                                    let staged_galley = painter.layout_no_wrap(
                                        "staged".to_owned(),
                                        sans(9.0),
                                        palette.text_faint,
                                    );
                                    painter.galley(
                                        pos2(
                                            row_rect.right() - 12.0 - staged_galley.size().x,
                                            row_rect.center().y - staged_galley.size().y / 2.0,
                                        ),
                                        staged_galley,
                                        Color32::PLACEHOLDER,
                                    );
                                }
                                if response.clicked() {
                                    clicked_in_list = Some(entry.path.clone());
                                }
                            }
                        });
                });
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
