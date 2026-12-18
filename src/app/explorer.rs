//! Sidebar: team explorer tree, project-wide search, settings, and the
//! explorer context menu. Background scans/searches report through channels
//! polled in `SnowApp::update`, so the UI thread never blocks on disk I/O.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Key, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, text::TextFormat, vec2,
};

use super::git_view::git_status_color;
use super::palette::Dialog;
use super::widgets::{self, ButtonKind, SEARCH_INPUT_ID};
use super::{
    Activity, PANEL_RADIUS, SnowApp, StatusKind, ToastKind, displayable_path, encode_shortcut,
};
use crate::editor::Position;
use crate::icons::{Icon, IconStyle, paint_icon};
use crate::syntax::Language;
use crate::theme::{Palette, ThemeKind, medium, mono, sans, with_alpha};
use crate::workspace::{
    ReplaceReport, SearchError, SearchOptions, SearchResult, WorkspaceIndex, replace_workspace,
    search_workspace,
};

const TREE_ROW_HEIGHT: f32 = 26.0;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(180);
const SEARCH_RESULT_ROW_HEIGHT: f32 = 28.0;

// -------------------------------------------------------------------------
// State
// -------------------------------------------------------------------------

pub struct ContextMenuState {
    pub pos: Pos2,
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    query: String,
    case_sensitive: bool,
    use_regex: bool,
    workspace_generation: u64,
}

struct SearchJob {
    rx: Receiver<Result<SearchResult, SearchError>>,
    key: SearchKey,
}

struct ReplaceJob {
    rx: Receiver<Result<ReplaceReport, SearchError>>,
    generation: u64,
}

#[derive(Default)]
pub struct ProjectSearchState {
    pub query: String,
    pub replace_query: String,
    pub replace_open: bool,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub result: Option<SearchResult>,
    pub error: Option<String>,
    pub collapsed: HashSet<PathBuf>,
    pub needs_focus: bool,
    pub replace_needs_focus: bool,
    job: Option<SearchJob>,
    replace_job: Option<ReplaceJob>,
    result_key: Option<SearchKey>,
    last_edited: Option<Instant>,
}

impl ProjectSearchState {
    pub fn on_workspace_changed(&mut self) {
        self.result = None;
        self.error = None;
        self.result_key = None;
        self.job = None;
        self.replace_job = None;
        self.last_edited = Some(Instant::now());
    }

    /// Mark the on-disk result set stale (for example after a save) so the
    /// next frame re-runs the current query after the normal debounce.
    pub fn invalidate_results(&mut self) {
        self.result_key = None;
        self.last_edited = Some(Instant::now());
    }
}

impl SnowApp {
    fn current_search_key(&self) -> Option<SearchKey> {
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
    pub(super) fn advance_project_search(&mut self, ctx: &egui::Context) {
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

    fn mark_search_dirty(&mut self) {
        self.search.last_edited = Some(Instant::now());
        self.search.result_key = None;
    }

    pub(super) fn force_search(&mut self) {
        self.search.last_edited = Some(Instant::now() - SEARCH_DEBOUNCE - Duration::from_millis(5));
        self.search.result_key = None;
    }

    /// Poll the background replace worker and apply its report.
    pub(super) fn advance_project_replace(&mut self, ctx: &egui::Context) {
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

    pub(super) fn request_project_replace(&mut self) {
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

    pub(super) fn start_project_replace(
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

    // ---------------------------------------------------------------------
    // Sidebar shell: one quiet card with project row, jump field and
    // Files / Search / Settings segments. Replaces the activity rail.
    // ---------------------------------------------------------------------

    pub(super) fn show_sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        widgets::paint_card(ui, rect, PANEL_RADIUS, palette.panel, palette, true);
        let inner = rect.shrink(1.0);
        let header_height = 132.0;
        let header_rect = Rect::from_min_size(inner.min, vec2(inner.width(), header_height));
        self.show_sidebar_header(ui, header_rect);
        let content_rect = Rect::from_min_max(
            pos2(inner.left(), header_rect.bottom()),
            pos2(inner.right(), inner.bottom() - (PANEL_RADIUS as f32 - 1.0)),
        );
        let activity = self.active_activity;
        ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
            ui.set_clip_rect(content_rect);
            match activity {
                Activity::Explorer => self.show_explorer_panel(ui, content_rect),
                Activity::Search => self.show_search_panel(ui, content_rect),
                Activity::Git => self.show_git_panel(ui, content_rect),
                Activity::Settings => self.show_settings_panel(ui, content_rect),
            }
        });
    }

    fn show_sidebar_header(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let left = rect.left() + 14.0;
        let right = rect.right() - 14.0;

        // Project row.
        let project_row_y = rect.top() + 20.0;
        let project_name = self
            .workspace
            .as_ref()
            .map(|state| state.index.root_name.clone());
        let has_workspace = project_name.is_some();
        {
            let painter = ui.painter().with_clip_rect(rect);
            paint_icon(
                &painter,
                Rect::from_center_size(pos2(left + 7.0, project_row_y), Vec2::splat(14.0)),
                Icon::Folder,
                IconStyle::new(if has_workspace {
                    palette.accent
                } else {
                    palette.text_faint
                })
                .stroke(1.4),
            );
            let label = project_name.unwrap_or_else(|| "No folder open".to_owned());
            let galley = widgets::truncated_galley(
                &ctx,
                &label,
                medium(13.5),
                if has_workspace {
                    palette.text
                } else {
                    palette.text_muted
                },
                right - left - 76.0,
            );
            painter.galley(
                pos2(left + 20.0, project_row_y - galley.size().y / 2.0),
                galley,
                Color32::PLACEHOLDER,
            );
        }
        let mut open_folder = false;
        let mut refresh = false;
        let mut icon_right = right;
        if has_workspace {
            let refresh_rect =
                Rect::from_center_size(pos2(icon_right - 12.0, project_row_y), vec2(26.0, 26.0));
            if widgets::icon_button(
                ui,
                "sidebar-refresh",
                refresh_rect,
                Icon::Refresh,
                false,
                Some("Refresh folder"),
                palette,
            )
            .clicked()
            {
                refresh = true;
            }
            icon_right -= 30.0;
        }
        let open_rect =
            Rect::from_center_size(pos2(icon_right - 12.0, project_row_y), vec2(26.0, 26.0));
        if widgets::icon_button(
            ui,
            "sidebar-open-folder",
            open_rect,
            Icon::Folder,
            false,
            Some("Open folder…"),
            palette,
        )
        .clicked()
        {
            open_folder = true;
        }

        // Jump field (opens quick open / command palette).
        let jump_rect =
            Rect::from_min_size(pos2(left, rect.top() + 44.0), vec2(right - left, 34.0));
        let jump_response = ui
            .interact(jump_rect, Id::new("snow-sidebar-jump"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let jump_hover = jump_response.hovered();
        {
            let painter = ui.painter();
            painter.rect_filled(
                jump_rect,
                CornerRadius::same(9),
                if jump_hover {
                    palette.hover
                } else {
                    palette.input
                },
            );
            painter.rect_stroke(
                jump_rect,
                CornerRadius::same(9),
                Stroke::new(
                    1.0,
                    if jump_hover {
                        palette.border_strong
                    } else {
                        palette.border
                    },
                ),
                StrokeKind::Inside,
            );
            paint_icon(
                painter,
                Rect::from_center_size(
                    pos2(jump_rect.left() + 18.0, jump_rect.center().y),
                    Vec2::splat(14.0),
                ),
                Icon::Search,
                IconStyle::new(if jump_hover {
                    palette.text
                } else {
                    palette.text_faint
                })
                .stroke(1.4),
            );
            let hint = if has_workspace {
                "Jump to file or command…"
            } else {
                "Search commands…"
            };
            painter.text(
                pos2(jump_rect.left() + 32.0, jump_rect.center().y),
                Align2::LEFT_CENTER,
                hint,
                sans(11.5),
                if jump_hover {
                    palette.text_muted
                } else {
                    palette.text_faint
                },
            );
            let key_label = if has_workspace {
                encode_shortcut("Ctrl+P")
            } else {
                encode_shortcut("Ctrl+Shift+P")
            };
            let key_galley = painter.layout_no_wrap(key_label, mono(9.0), palette.text_faint);
            let key_w = key_galley.size().x + 12.0;
            let key_rect = Rect::from_center_size(
                pos2(jump_rect.right() - 8.0 - key_w / 2.0, jump_rect.center().y),
                vec2(key_w, 20.0),
            );
            painter.rect_filled(key_rect, CornerRadius::same(5), palette.raised);
            painter.rect_stroke(
                key_rect,
                CornerRadius::same(5),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            painter.galley(
                pos2(
                    key_rect.center().x - key_galley.size().x / 2.0,
                    key_rect.center().y - key_galley.size().y / 2.0,
                ),
                key_galley,
                Color32::PLACEHOLDER,
            );
        }
        if jump_response.clicked() {
            widgets::clear_text_focus(&ctx);
            if has_workspace {
                self.open_palette(super::palette::PaletteMode::Files);
            } else {
                self.open_palette(super::palette::PaletteMode::Commands);
            }
        }

        // Segmented navigation.
        let seg_rect = Rect::from_min_size(pos2(left, rect.top() + 90.0), vec2(right - left, 30.0));
        let segments = [
            (Activity::Explorer, "Files"),
            (Activity::Search, "Search"),
            (Activity::Git, "Git"),
            (Activity::Settings, "Settings"),
        ];
        let seg_w = seg_rect.width() / segments.len() as f32;
        let mut requested = None;
        {
            let painter = ui.painter();
            painter.rect_filled(seg_rect, CornerRadius::same(9), palette.input);
            painter.rect_stroke(
                seg_rect,
                CornerRadius::same(9),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
        }
        for (index, (activity, label)) in segments.iter().enumerate() {
            let seg = Rect::from_min_size(
                pos2(
                    seg_rect.left() + 3.0 + index as f32 * seg_w,
                    seg_rect.top() + 3.0,
                ),
                vec2(seg_w - 6.0, 24.0),
            );
            let response = ui
                .interact(seg, Id::new(("snow-sidebar-tab", index)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let selected = self.active_activity == *activity;
            let hovered = response.hovered();
            let painter = ui.painter();
            if selected {
                painter.rect_filled(seg, CornerRadius::same(7), palette.raised);
                let underline = Rect::from_min_size(
                    pos2(seg.center().x - 8.0, seg.bottom() - 3.0),
                    vec2(16.0, 2.0),
                );
                painter.rect_filled(underline, CornerRadius::same(1), palette.accent);
            } else if hovered {
                painter.rect_filled(seg, CornerRadius::same(7), palette.hover);
            }
            let galley = painter.layout_no_wrap(
                (*label).to_owned(),
                if selected { medium(11.0) } else { sans(11.0) },
                if selected || hovered {
                    palette.text
                } else {
                    palette.text_muted
                },
            );
            painter.galley(
                pos2(
                    seg.center().x - galley.size().x / 2.0,
                    seg.center().y - galley.size().y / 2.0 - 1.0,
                ),
                galley,
                Color32::PLACEHOLDER,
            );
            if response.clicked() {
                requested = Some(*activity);
            }
        }
        if let Some(activity) = requested {
            widgets::clear_text_focus(&ctx);
            self.active_activity = activity;
            self.sidebar_visible = true;
            self.context_menu = None;
            if activity == Activity::Search {
                self.search.needs_focus = true;
                self.suppress_editor_input = true;
            }
            if activity == Activity::Git {
                self.request_git_refresh();
            }
        }
        if open_folder {
            widgets::clear_text_focus(&ctx);
            self.open_folder_dialog(&ctx);
        }
        if refresh {
            self.start_refresh();
        }
    }

    // ---------------------------------------------------------------------
    // Explorer: open documents + files
    // ---------------------------------------------------------------------

    fn show_explorer_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let row_x = rect.left() + 12.0;
        let row_width = rect.width() - 24.0;
        let mut y = rect.top() + 6.0;

        // --- OPEN documents ------------------------------------------------
        if !self.tabs.is_empty() {
            let label = widgets::tracked_galley(&ctx, "OPEN", medium(9.0), palette.text_faint, 1.4);
            ui.painter()
                .galley(pos2(row_x + 4.0, y), label, Color32::PLACEHOLDER);
            let count = widgets::tracked_galley(
                &ctx,
                &self.tabs.len().to_string(),
                medium(9.0),
                palette.text_faint,
                1.0,
            );
            let count_x = rect.right() - 16.0 - count.size().x;
            ui.painter()
                .galley(pos2(count_x, y), count, Color32::PLACEHOLDER);
            let new_doc_rect =
                Rect::from_center_size(pos2(count_x - 16.0, y + 6.0), vec2(22.0, 22.0));
            let new_doc = widgets::icon_button(
                ui,
                "sidebar-new-doc",
                new_doc_rect,
                Icon::Plus,
                false,
                Some("New text file (Ctrl+N)"),
                palette,
            )
            .clicked();
            y += 22.0;
            let mut activate: Option<usize> = None;
            let mut close_doc: Option<usize> = None;
            let doc_row_height = 30.0;
            for (index, tab) in self.tabs.iter().enumerate() {
                let active = self.active_tab == Some(index);
                let dirty = tab.doc.is_dirty();
                let row = Rect::from_min_size(pos2(row_x, y), vec2(row_width, doc_row_height));
                let response = ui
                    .interact(
                        row,
                        ui.make_persistent_id(("sidebar-doc", tab.id)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                let hovered = response.hovered();
                let close_rect = Rect::from_center_size(
                    pos2(row.right() - 16.0, row.center().y),
                    vec2(22.0, 22.0),
                );
                let close_response = ui
                    .interact(
                        close_rect,
                        ui.make_persistent_id(("sidebar-doc-close", tab.id)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                let close_hovered = close_response.hovered();
                let painter = ui.painter().with_clip_rect(row);
                if active {
                    painter.rect_filled(row, CornerRadius::same(8), palette.accent_soft);
                    let bar = Rect::from_min_size(
                        pos2(row.left() + 4.0, row.center().y - 8.0),
                        vec2(2.0, 16.0),
                    );
                    painter.rect_filled(bar, CornerRadius::same(1), palette.accent);
                } else if hovered {
                    painter.rect_filled(row, CornerRadius::same(8), palette.hover);
                }
                widgets::paint_file_badge(
                    &painter,
                    Rect::from_center_size(
                        pos2(row.left() + 23.0, row.center().y),
                        vec2(18.0, 18.0),
                    ),
                    tab.language,
                    palette,
                );
                let title_color = if active || hovered {
                    palette.text
                } else {
                    palette.text_muted
                };
                let title_galley = widgets::truncated_galley(
                    &ctx,
                    &tab.title,
                    if active { medium(12.0) } else { sans(12.0) },
                    title_color,
                    row_width - 62.0,
                );
                painter.galley(
                    pos2(
                        row.left() + 38.0,
                        row.center().y - title_galley.size().y / 2.0,
                    ),
                    title_galley,
                    Color32::PLACEHOLDER,
                );
                if hovered || close_hovered {
                    if close_hovered {
                        painter.rect_filled(close_rect, CornerRadius::same(6), palette.active);
                    }
                    paint_icon(
                        &painter,
                        Rect::from_center_size(close_rect.center(), Vec2::splat(13.0)),
                        Icon::Close,
                        IconStyle::new(if close_hovered {
                            palette.text
                        } else {
                            palette.text_faint
                        })
                        .stroke(1.45),
                    );
                } else if dirty {
                    painter.circle_filled(
                        pos2(row.right() - 17.0, row.center().y),
                        3.0,
                        palette.amber,
                    );
                }
                if close_response.clicked() {
                    close_doc = Some(index);
                } else if response.clicked() {
                    activate = Some(index);
                }
                if response.middle_clicked() {
                    close_doc = Some(index);
                }
                y += doc_row_height + 2.0;
            }
            if let Some(index) = close_doc {
                widgets::clear_text_focus(&ctx);
                self.request_close_tab(index);
                return;
            }
            if new_doc {
                widgets::clear_text_focus(&ctx);
                self.new_untitled();
            } else if let Some(index) = activate {
                widgets::clear_text_focus(&ctx);
                self.activate_tab(index);
            }
            y += 10.0;
        }

        // --- FILES header --------------------------------------------------
        let files_header_y = y;
        let label = widgets::tracked_galley(&ctx, "FILES", medium(9.0), palette.text_faint, 1.4);
        ui.painter().galley(
            pos2(row_x + 4.0, files_header_y),
            label,
            Color32::PLACEHOLDER,
        );
        let mut action: Option<&str> = None;
        if self.workspace.is_some() {
            let icons = [
                ("collapse", Icon::Collapse, "Collapse folders"),
                ("refresh", Icon::Refresh, "Refresh folder"),
                ("new-folder", Icon::FolderPlus, "New folder"),
                ("new-file", Icon::FilePlus, "New file"),
            ];
            let mut icon_right = rect.right() - 12.0;
            for (id, icon, tooltip) in icons {
                let button_rect = Rect::from_center_size(
                    pos2(icon_right - 11.0, files_header_y + 6.0),
                    vec2(24.0, 24.0),
                );
                if widgets::icon_button(
                    ui,
                    ("explorer-action", id),
                    button_rect,
                    icon,
                    false,
                    Some(tooltip),
                    palette,
                )
                .clicked()
                {
                    action = Some(id);
                }
                icon_right -= 26.0;
            }
        }
        let body_top = files_header_y + 24.0;
        if self.workspace.is_none() {
            let placeholder_rect = Rect::from_min_max(
                pos2(rect.left(), body_top),
                pos2(rect.right(), rect.bottom()),
            );
            self.show_explorer_placeholder(ui, placeholder_rect);
            return;
        }

        // Flatten the expanded tree for a virtualized list.
        let open_dirty: HashSet<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| tab.doc.is_dirty())
            .filter_map(|tab| tab.doc.path().map(Path::to_path_buf))
            .collect();
        let active_path = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf));
        let selected_entry = self.selected_entry.clone();
        let mut rows: Vec<TreeRow> = Vec::new();
        if let Some(workspace) = &self.workspace {
            collect_tree_rows(
                &workspace.index,
                &workspace.index.root,
                0,
                &self.expanded_dirs,
                &open_dirty,
                active_path.as_deref(),
                selected_entry.as_deref(),
                &mut rows,
            );
        }
        let truncated = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.index.truncated);
        let body_rect = Rect::from_min_max(pos2(rect.left(), body_top), rect.max);
        let git_badges: HashMap<PathBuf, char> = self
            .git
            .status()
            .map(|status| {
                status
                    .entries
                    .iter()
                    .map(|entry| (entry.path.clone(), entry.status))
                    .collect()
            })
            .unwrap_or_default();

        if rows.is_empty() {
            ui.painter().text(
                pos2(rect.left() + 20.0, body_top + 14.0),
                Align2::LEFT_TOP,
                "This folder is empty.",
                sans(12.0),
                palette.text_faint,
            );
        } else {
            let mut clicked_file: Option<PathBuf> = None;
            let mut clicked_dir: Option<PathBuf> = None;
            let mut context_path: Option<(PathBuf, bool, Pos2)> = None;
            ui.scope_builder(UiBuilder::new().max_rect(body_rect), |ui| {
                ScrollArea::vertical()
                    .id_salt("snow-explorer-scroll")
                    .auto_shrink([false, false])
                    .content_margin(egui::Margin::ZERO)
                    .show_rows(ui, TREE_ROW_HEIGHT, rows.len(), |ui, range| {
                        for index in range {
                            let row = &rows[index];
                            let (row_rect, response) = ui.allocate_exact_size(
                                vec2(ui.available_width(), TREE_ROW_HEIGHT),
                                Sense::click(),
                            );
                            let hovered = response.hovered();
                            let painter = ui.painter().with_clip_rect(row_rect);
                            let pill = row_rect.shrink2(vec2(8.0, 1.0));
                            let fill = if row.active {
                                palette.accent_soft
                            } else if row.selected || hovered {
                                palette.hover
                            } else {
                                Color32::TRANSPARENT
                            };
                            if fill != Color32::TRANSPARENT {
                                painter.rect_filled(pill, CornerRadius::same(6), fill);
                            }
                            if row.active {
                                let bar = Rect::from_min_size(
                                    pos2(pill.left() + 4.0, pill.center().y - 7.0),
                                    vec2(2.0, 14.0),
                                );
                                painter.rect_filled(bar, CornerRadius::same(1), palette.accent);
                            }
                            let base = row_rect.left() + 20.0 + row.depth as f32 * 12.0;
                            if row.is_dir {
                                paint_icon(
                                    &painter,
                                    Rect::from_center_size(
                                        pos2(base + 6.0, row_rect.center().y),
                                        Vec2::splat(13.0),
                                    ),
                                    if row.expanded {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    },
                                    IconStyle::new(if hovered {
                                        palette.text_muted
                                    } else {
                                        palette.text_faint
                                    })
                                    .stroke(1.4),
                                );
                                paint_icon(
                                    &painter,
                                    Rect::from_center_size(
                                        pos2(base + 23.0, row_rect.center().y),
                                        Vec2::splat(15.0),
                                    ),
                                    Icon::Folder,
                                    IconStyle::new(if row.active || row.selected || hovered {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    })
                                    .stroke(1.4),
                                );
                            } else {
                                widgets::paint_file_badge(
                                    &painter,
                                    Rect::from_center_size(
                                        pos2(base + 23.0, row_rect.center().y),
                                        Vec2::splat(16.0),
                                    ),
                                    row.language,
                                    palette,
                                );
                            }
                            let text_x = base + 36.0;
                            let git_badge = if row.is_dir {
                                None
                            } else {
                                git_badges.get(&row.path).copied()
                            };
                            let right_pad = 10.0
                                + if row.dirty { 12.0 } else { 0.0 }
                                + if git_badge.is_some() { 13.0 } else { 0.0 };
                            let max_width = (pill.right() - text_x - right_pad).max(20.0);
                            let color = if row.active || hovered {
                                palette.text
                            } else if let Some(status) = git_badge {
                                git_status_color(status, palette)
                            } else {
                                palette.text_muted
                            };
                            let galley = widgets::truncated_galley(
                                ui.ctx(),
                                &row.name,
                                if row.active { medium(12.0) } else { sans(12.0) },
                                color,
                                max_width,
                            );
                            painter.galley(
                                pos2(text_x, row_rect.center().y - galley.size().y / 2.0),
                                galley,
                                Color32::PLACEHOLDER,
                            );
                            let mut marker_x = pill.right() - 11.0;
                            if let Some(status) = git_badge {
                                let letter = painter.layout_no_wrap(
                                    status.to_string(),
                                    mono(9.0),
                                    git_status_color(status, palette),
                                );
                                marker_x -= letter.size().x + 5.0;
                                painter.galley(
                                    pos2(marker_x, row_rect.center().y - letter.size().y / 2.0),
                                    letter,
                                    Color32::PLACEHOLDER,
                                );
                            }
                            if row.dirty {
                                painter.circle_filled(
                                    pos2(
                                        if git_badge.is_some() {
                                            marker_x - 5.0
                                        } else {
                                            pill.right() - 12.0
                                        },
                                        row_rect.center().y,
                                    ),
                                    2.6,
                                    palette.amber,
                                );
                            }
                            if response.clicked() {
                                if row.is_dir {
                                    clicked_dir = Some(row.path.clone());
                                } else {
                                    clicked_file = Some(row.path.clone());
                                }
                            }
                            if response.secondary_clicked() {
                                let pos = response
                                    .interact_pointer_pos()
                                    .or_else(|| ui.input(|input| input.pointer.latest_pos()))
                                    .unwrap_or_else(|| row_rect.center());
                                context_path = Some((row.path.clone(), row.is_dir, pos));
                            }
                        }
                    });
            });
            if let Some((path, is_dir, pos)) = context_path {
                self.context_menu = Some(ContextMenuState { pos, path, is_dir });
            } else if let Some(path) = clicked_dir {
                widgets::clear_text_focus(ui.ctx());
                self.selected_entry = Some(path.clone());
                if !self.expanded_dirs.remove(&path) {
                    self.expanded_dirs.insert(path);
                }
                self.context_menu = None;
            } else if let Some(path) = clicked_file {
                widgets::clear_text_focus(ui.ctx());
                self.open_file(&path);
                self.context_menu = None;
            }
        }

        if truncated {
            let note_rect = Rect::from_min_max(
                pos2(rect.left(), rect.bottom() - 24.0),
                pos2(rect.right(), rect.bottom()),
            );
            ui.painter().rect_filled(note_rect, 0, palette.panel);
            ui.painter().line_segment(
                [
                    pos2(note_rect.left(), note_rect.top() + 0.5),
                    pos2(note_rect.right(), note_rect.top() + 0.5),
                ],
                Stroke::new(1.0, palette.border),
            );
            ui.painter().text(
                pos2(note_rect.left() + 20.0, note_rect.center().y),
                Align2::LEFT_CENTER,
                "Large folder — tree truncated",
                sans(10.0),
                palette.text_faint,
            );
        }

        if let Some(chosen) = action {
            match chosen {
                "new-file" | "new-folder" => {
                    let is_dir = chosen == "new-folder";
                    if let Some(parent) = self.new_entry_parent() {
                        self.dialog = Some(Dialog::new_entry(parent, is_dir));
                        self.suppress_editor_input = true;
                    } else {
                        self.push_toast(ToastKind::Info, "Open a folder first.");
                    }
                }
                "refresh" => self.start_refresh(),
                "collapse" => {
                    self.expanded_dirs.clear();
                    if let Some(root) = self.workspace_root().map(Path::to_path_buf) {
                        self.expanded_dirs.insert(root);
                    }
                }
                _ => {}
            }
        }
    }

    fn show_explorer_placeholder(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let center_x = rect.center().x;
        let mut y = rect.top() + 36.0;
        paint_icon(
            ui.painter(),
            Rect::from_center_size(pos2(center_x, y + 8.0), Vec2::splat(28.0)),
            Icon::Snowflake,
            IconStyle::new(with_alpha(palette.accent, 0.6)).stroke(1.3),
        );
        y += 46.0;
        ui.painter().text(
            pos2(center_x, y),
            Align2::CENTER_TOP,
            "No folder open",
            medium(13.0),
            palette.text,
        );
        y += 24.0;
        let hint = ui.painter().layout(
            "Open a folder to browse its files and search across the project.".to_owned(),
            sans(11.5),
            palette.text_muted,
            rect.width() - 56.0,
        );
        ui.painter().galley(
            pos2(center_x - hint.size().x / 2.0, y),
            hint.clone(),
            Color32::PLACEHOLDER,
        );
        y += hint.size().y + 18.0;
        let button_width = (rect.width() - 56.0).min(180.0);
        let open_folder = Rect::from_min_size(
            pos2(center_x - button_width / 2.0, y),
            vec2(button_width, 34.0),
        );
        let clicked = widgets::button(
            ui,
            "explorer-placeholder-open-folder",
            open_folder,
            "Open Folder",
            Some(Icon::Folder),
            ButtonKind::Primary,
            palette,
        )
        .clicked();
        if clicked {
            let ctx = ui.ctx().clone();
            self.open_folder_dialog(&ctx);
        }
    }

    // ---------------------------------------------------------------------
    // Project search
    // ---------------------------------------------------------------------

    fn show_search_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();

        if self.workspace.is_none() {
            let mut y = rect.top() + 36.0;
            paint_icon(
                ui.painter(),
                Rect::from_center_size(pos2(rect.center().x, y + 12.0), Vec2::splat(30.0)),
                Icon::Search,
                IconStyle::new(with_alpha(palette.accent, 0.6)).stroke(1.4),
            );
            y += 42.0;
            ui.painter().text(
                pos2(rect.center().x, y),
                Align2::CENTER_TOP,
                "Open a folder to search across files.",
                sans(12.0),
                palette.text_muted,
            );
            return;
        }

        // Query input.
        let input_rect = Rect::from_min_max(
            pos2(rect.left() + 12.0, rect.top() + 8.0),
            pos2(rect.right() - 12.0, rect.top() + 42.0),
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                pos2(input_rect.left() + 16.0, input_rect.center().y),
                Vec2::splat(14.0),
            ),
            Icon::Search,
            IconStyle::new(palette.text_faint).stroke(1.4),
        );
        let query_response = widgets::singleline_input(
            ui,
            SEARCH_INPUT_ID,
            input_rect,
            &mut self.search.query,
            "Search in folder",
            sans(12.5),
            32.0,
            palette,
        );
        if self.search.needs_focus {
            query_response.request_focus();
            self.search.needs_focus = false;
            self.suppress_editor_input = true;
        }
        if query_response.changed() {
            self.mark_search_dirty();
            self.search.error = None;
            if self.search.query.trim().is_empty() {
                self.search.result = None;
                self.search.result_key = None;
            }
        }
        let input_focused = ui.memory(|memory| memory.has_focus(Id::new(SEARCH_INPUT_ID)));
        if input_focused && ui.input(|input| input.key_pressed(Key::Enter)) {
            self.force_search();
        }

        let replace_rect = Rect::from_min_max(
            pos2(rect.left() + 12.0, input_rect.bottom() + 6.0),
            pos2(rect.right() - 12.0, input_rect.bottom() + 38.0),
        );
        if self.search.replace_open {
            let replace_button_rect = Rect::from_min_size(
                pos2(replace_rect.right() - 92.0, replace_rect.top() + 1.0),
                vec2(92.0, 30.0),
            );
            let replace_input_rect = Rect::from_min_max(
                replace_rect.min,
                pos2(replace_button_rect.left() - 8.0, replace_rect.max.y),
            );
            paint_icon(
                ui.painter(),
                Rect::from_center_size(
                    pos2(
                        replace_input_rect.left() + 16.0,
                        replace_input_rect.center().y,
                    ),
                    Vec2::splat(14.0),
                ),
                Icon::Replace,
                IconStyle::new(palette.text_faint).stroke(1.4),
            );
            let replace_response = widgets::singleline_input(
                ui,
                "snow-search-replace-input",
                replace_input_rect,
                &mut self.search.replace_query,
                "Replace with",
                sans(12.0),
                32.0,
                palette,
            );
            if self.search.replace_needs_focus {
                replace_response.request_focus();
                self.search.replace_needs_focus = false;
                self.suppress_editor_input = true;
            }
            if widgets::button(
                ui,
                "search-replace-all",
                replace_button_rect,
                "Replace all",
                None,
                ButtonKind::Secondary,
                palette,
            )
            .clicked()
            {
                self.request_project_replace();
            }
        }

        // Options row.
        let options_y = if self.search.replace_open {
            replace_rect.bottom() + 9.0
        } else {
            input_rect.bottom() + 9.0
        };
        let mut x = rect.left() + 12.0;
        let case_rect = Rect::from_min_size(pos2(x, options_y), vec2(30.0, 24.0));
        let case = widgets::chip(
            ui,
            "search-case",
            case_rect,
            "Aa",
            self.search.case_sensitive,
            "Match case",
            palette,
        );
        x += 34.0;
        let regex_rect = Rect::from_min_size(pos2(x, options_y), vec2(30.0, 24.0));
        let regex = widgets::chip(
            ui,
            "search-regex",
            regex_rect,
            ".*",
            self.search.use_regex,
            "Use regular expression",
            palette,
        );
        x += 34.0;
        let replace_toggle_rect = Rect::from_min_size(pos2(x, options_y), vec2(28.0, 24.0));
        let replace_toggle = widgets::icon_button(
            ui,
            "search-toggle-replace",
            replace_toggle_rect,
            Icon::Replace,
            self.search.replace_open,
            Some("Replace in files"),
            palette,
        );
        x += 32.0;
        let mut options_changed = false;
        if case.clicked() {
            self.search.case_sensitive = !self.search.case_sensitive;
            options_changed = true;
        }
        if regex.clicked() {
            self.search.use_regex = !self.search.use_regex;
            options_changed = true;
        }
        if replace_toggle.clicked() {
            self.search.replace_open = !self.search.replace_open;
            if self.search.replace_open {
                self.search.replace_needs_focus = true;
            }
            self.suppress_editor_input = true;
        }
        if options_changed {
            self.mark_search_dirty();
        }

        let key_now = self.current_search_key();
        let result_is_current =
            key_now.is_some() && self.search.result_key.as_ref() == key_now.as_ref();
        let searching = self.search.job.is_some() || (key_now.is_some() && !result_is_current);

        // Summary at the right of the options row.
        let summary = if let Some(error) = &self.search.error {
            let _ = error;
            "Invalid pattern".to_owned()
        } else if searching {
            "Searching…".to_owned()
        } else if result_is_current {
            match &self.search.result {
                Some(result) if result.hits.is_empty() => "No matches".to_owned(),
                Some(result) => {
                    let files = result
                        .hits
                        .iter()
                        .map(|hit| &hit.path)
                        .collect::<HashSet<_>>()
                        .len();
                    format!(
                        "{} in {} file{}",
                        result.hits.len(),
                        files,
                        if files == 1 { "" } else { "s" }
                    )
                }
                None => String::new(),
            }
        } else {
            String::new()
        };
        let summary_color = if self.search.error.is_some() {
            palette.rose
        } else {
            palette.text_faint
        };
        let summary_max = (rect.right() - 20.0 - (x + 6.0)).max(30.0);
        let summary_galley =
            widgets::truncated_galley(ui.ctx(), &summary, sans(10.0), summary_color, summary_max);
        ui.painter().galley(
            pos2(
                input_rect.right() - summary_galley.size().x,
                options_y + 12.0 - summary_galley.size().y / 2.0,
            ),
            summary_galley,
            Color32::PLACEHOLDER,
        );

        let results_rect = Rect::from_min_max(pos2(rect.left(), options_y + 32.0), rect.max);
        let mut hit_to_open: Option<(PathBuf, usize, usize, usize)> = None;
        let mut toggle_group: Option<PathBuf> = None;

        if let Some(error) = &self.search.error {
            let error_clone = error.clone();
            let galley =
                ui.painter()
                    .layout(error_clone, sans(11.5), palette.rose, rect.width() - 36.0);
            ui.painter().galley(
                pos2(rect.left() + 18.0, results_rect.top() + 8.0),
                galley,
                Color32::PLACEHOLDER,
            );
        } else if self.search.query.trim().is_empty() {
            let hint = ui.painter().layout(
                "Type to search every file in the folder.\nToggle Aa for case, .* for regular expressions, or replace matches across files.".to_owned(),
                sans(11.5),
                palette.text_faint,
                rect.width() - 40.0,
            );
            ui.painter().galley(
                pos2(rect.left() + 18.0, results_rect.top() + 10.0),
                hint,
                Color32::PLACEHOLDER,
            );
        } else if result_is_current {
            if let Some(result) = &self.search.result {
                if result.hits.is_empty() {
                    ui.painter().text(
                        pos2(rect.left() + 18.0, results_rect.top() + 12.0),
                        Align2::LEFT_TOP,
                        "No matches in this folder.",
                        sans(11.5),
                        palette.text_muted,
                    );
                } else {
                    let groups = build_search_groups(result, self.workspace.as_ref());
                    let mut rows: Vec<SearchRow> = Vec::new();
                    for (group_index, group) in groups.iter().enumerate() {
                        rows.push(SearchRow::Group(group_index));
                        if !self.search.collapsed.contains(&group.path) {
                            for hit_index in 0..group.hits.len() {
                                rows.push(SearchRow::Hit(group_index, hit_index));
                            }
                        }
                    }
                    ui.scope_builder(UiBuilder::new().max_rect(results_rect), |ui| {
                        ScrollArea::vertical()
                            .id_salt("snow-search-results")
                            .auto_shrink([false, false])
                            .content_margin(egui::Margin::ZERO)
                            .show_rows(ui, SEARCH_RESULT_ROW_HEIGHT, rows.len(), |ui, range| {
                                for row_index in range {
                                    match rows[row_index] {
                                        SearchRow::Group(group_index) => {
                                            let group = &groups[group_index];
                                            let (row_rect, response) = ui.allocate_exact_size(
                                                vec2(
                                                    ui.available_width(),
                                                    SEARCH_RESULT_ROW_HEIGHT,
                                                ),
                                                Sense::click(),
                                            );
                                            let painter = ui.painter().with_clip_rect(row_rect);
                                            if response.hovered() {
                                                painter.rect_filled(
                                                    row_rect.shrink2(vec2(8.0, 1.0)),
                                                    CornerRadius::same(6),
                                                    palette.hover,
                                                );
                                            }
                                            let collapsed =
                                                self.search.collapsed.contains(&group.path);
                                            paint_icon(
                                                &painter,
                                                Rect::from_center_size(
                                                    pos2(
                                                        row_rect.left() + 17.0,
                                                        row_rect.center().y,
                                                    ),
                                                    Vec2::splat(12.0),
                                                ),
                                                if collapsed {
                                                    Icon::ChevronRight
                                                } else {
                                                    Icon::ChevronDown
                                                },
                                                IconStyle::new(palette.text_faint).stroke(1.35),
                                            );
                                            widgets::paint_file_badge(
                                                &painter,
                                                Rect::from_center_size(
                                                    pos2(
                                                        row_rect.left() + 36.0,
                                                        row_rect.center().y,
                                                    ),
                                                    Vec2::splat(16.0),
                                                ),
                                                Language::from_path(&group.path),
                                                palette,
                                            );
                                            let count_text = group.hits.len().to_string();
                                            let count_galley = painter.layout_no_wrap(
                                                count_text,
                                                mono(9.5),
                                                palette.text_faint,
                                            );
                                            let count_w = count_galley.size().x;
                                            painter.galley(
                                                pos2(
                                                    row_rect.right() - 12.0 - count_w,
                                                    row_rect.center().y
                                                        - count_galley.size().y / 2.0,
                                                ),
                                                count_galley,
                                                Color32::PLACEHOLDER,
                                            );
                                            let name_galley = widgets::truncated_galley(
                                                ui.ctx(),
                                                &group.relative,
                                                medium(11.5),
                                                if response.hovered() {
                                                    palette.text
                                                } else {
                                                    palette.text_muted
                                                },
                                                (row_rect.right()
                                                    - 32.0
                                                    - count_w
                                                    - (row_rect.left() + 50.0))
                                                    .max(20.0),
                                            );
                                            painter.galley(
                                                pos2(
                                                    row_rect.left() + 50.0,
                                                    row_rect.center().y
                                                        - name_galley.size().y / 2.0,
                                                ),
                                                name_galley,
                                                Color32::PLACEHOLDER,
                                            );
                                            if response.clicked() {
                                                toggle_group = Some(group.path.clone());
                                            }
                                        }
                                        SearchRow::Hit(group_index, hit_index) => {
                                            let hit = &groups[group_index].hits[hit_index];
                                            let (row_rect, response) = ui.allocate_exact_size(
                                                vec2(
                                                    ui.available_width(),
                                                    SEARCH_RESULT_ROW_HEIGHT,
                                                ),
                                                Sense::click(),
                                            );
                                            let painter = ui.painter().with_clip_rect(row_rect);
                                            if response.hovered() {
                                                painter.rect_filled(
                                                    row_rect.shrink2(vec2(8.0, 1.0)),
                                                    CornerRadius::same(6),
                                                    palette.hover,
                                                );
                                            }
                                            let line_text = format!("{}", hit.line + 1);
                                            let line_galley = painter.layout_no_wrap(
                                                line_text,
                                                mono(9.5),
                                                palette.text_faint,
                                            );
                                            painter.galley(
                                                pos2(
                                                    row_rect.left() + 42.0 - line_galley.size().x,
                                                    row_rect.center().y
                                                        - line_galley.size().y / 2.0,
                                                ),
                                                line_galley,
                                                Color32::PLACEHOLDER,
                                            );
                                            let text_rect_left = row_rect.left() + 52.0;
                                            let max_width =
                                                (row_rect.right() - text_rect_left - 8.0).max(30.0);
                                            let excerpt_galley = hit_excerpt_galley(
                                                ui.ctx(),
                                                hit,
                                                max_width,
                                                palette,
                                            );
                                            painter.galley(
                                                pos2(
                                                    text_rect_left,
                                                    row_rect.center().y
                                                        - excerpt_galley.size().y / 2.0,
                                                ),
                                                excerpt_galley,
                                                Color32::PLACEHOLDER,
                                            );
                                            if response.clicked() {
                                                hit_to_open = Some((
                                                    groups[group_index].path.clone(),
                                                    hit.line,
                                                    hit.column,
                                                    hit.match_len,
                                                ));
                                            }
                                        }
                                    }
                                }
                            });
                    });
                    if result.truncated {
                        ui.painter().text(
                            pos2(rect.right() - 14.0, results_rect.bottom() - 16.0),
                            Align2::RIGHT_CENTER,
                            "First 500 matches shown",
                            sans(9.5),
                            palette.text_faint,
                        );
                    }
                }
            }
        } else {
            // Searching or debouncing; advance_project_search requests repaints.
            ui.painter().text(
                pos2(rect.left() + 18.0, results_rect.top() + 12.0),
                Align2::LEFT_TOP,
                "Searching…",
                sans(11.5),
                palette.text_faint,
            );
        }

        if let Some(path) = toggle_group
            && !self.search.collapsed.remove(&path)
        {
            self.search.collapsed.insert(path);
        }
        if let Some((path, line, column, length)) = hit_to_open {
            let target = std::fs::canonicalize(&path).ok();
            self.open_file(&path);
            let opened_target = target.as_deref().is_some_and(|target| {
                self.active_tab_ref().and_then(|tab| tab.doc.path()) == Some(target)
            });
            if opened_target && let Some(tab) = self.active_tab_mut() {
                tab.doc.set_selection(
                    Position::new(line, column),
                    Position::new(line, column.saturating_add(length)),
                );
                tab.reveal_cursor = true;
                tab.blink_reset = Instant::now();
            }
            widgets::clear_text_focus(ui.ctx());
            self.suppress_editor_input = true;
        }
    }

    // ---------------------------------------------------------------------
    // Settings
    // ---------------------------------------------------------------------

    fn show_settings_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();

        enum SettingsAction {
            Theme(ThemeKind),
            FontDelta(f32),
            TabWidth(usize),
            Spaces(bool),
            AutoSave(bool),
            Shortcuts,
            OpenFolder,
        }
        let mut action: Option<SettingsAction> = None;
        let content_rect = rect;
        let current_theme = self.settings.theme;
        let font_size = self.settings.font_size;
        let tab_width = self.settings.tab_width;
        let insert_spaces = self.settings.insert_spaces;
        let auto_save = self.settings.auto_save;
        let workspace_name = self
            .workspace
            .as_ref()
            .map(|state| displayable_path(&state.index.root).display().to_string());

        ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
            ScrollArea::vertical()
                .id_salt("snow-settings-scroll")
                .auto_shrink([false, false])
                .content_margin(egui::Margin::ZERO)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.set_width(content_rect.width());
                    let row_width = content_rect.width();
                    let pad = 12.0;

                    let spacer = |ui: &mut Ui, height: f32| {
                        let _ = ui.allocate_exact_size(vec2(row_width, height), Sense::hover());
                    };
                    let section_label = |ui: &mut Ui, y_height: f32, text: &str| {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, y_height), Sense::hover());
                        let galley = widgets::tracked_galley(
                            ui.ctx(),
                            text,
                            medium(9.0),
                            palette.text_faint,
                            1.25,
                        );
                        ui.painter().galley(
                            pos2(
                                row_rect.left() + 16.0,
                                row_rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            Color32::PLACEHOLDER,
                        );
                    };

                    spacer(ui, 8.0);
                    section_label(ui, 26.0, "APPEARANCE");
                    for theme in ThemeKind::ALL {
                        let (card_rect, response) =
                            ui.allocate_exact_size(vec2(row_width, 86.0), Sense::click());
                        let card = card_rect.shrink2(vec2(pad, 3.0));
                        let selected = theme == current_theme;
                        let hovered = response.hovered();
                        let painter = ui.painter();
                        widgets::paint_surface(
                            ui,
                            card,
                            9,
                            if selected {
                                palette.raised
                            } else {
                                palette.panel
                            },
                            if selected {
                                palette.accent
                            } else if hovered {
                                palette.border_strong
                            } else {
                                palette.border
                            },
                        );
                        let theme_palette = theme.palette();
                        painter.text(
                            pos2(card.left() + 14.0, card.top() + 12.0),
                            Align2::LEFT_TOP,
                            theme.label(),
                            medium(12.5),
                            palette.text,
                        );
                        painter.text(
                            pos2(card.left() + 14.0, card.top() + 31.0),
                            Align2::LEFT_TOP,
                            theme.subtitle(),
                            sans(10.5),
                            palette.text_muted,
                        );
                        for (swatch_index, swatch) in [
                            theme_palette.canvas,
                            theme_palette.panel,
                            theme_palette.accent,
                            theme_palette.amber,
                            theme_palette.text,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let swatch_rect = Rect::from_min_size(
                                pos2(
                                    card.left() + 14.0 + swatch_index as f32 * 20.0,
                                    card.top() + 53.0,
                                ),
                                vec2(15.0, 15.0),
                            );
                            painter.rect_filled(swatch_rect, CornerRadius::same(4), swatch);
                            painter.rect_stroke(
                                swatch_rect,
                                CornerRadius::same(4),
                                Stroke::new(1.0, with_alpha(palette.border_strong, 0.9)),
                                StrokeKind::Inside,
                            );
                        }
                        if selected {
                            paint_icon(
                                painter,
                                Rect::from_center_size(
                                    pos2(card.right() - 20.0, card.top() + 20.0),
                                    Vec2::splat(15.0),
                                ),
                                Icon::Check,
                                IconStyle::new(palette.accent).stroke(1.7),
                            );
                        }
                        if response.clicked() && !selected {
                            action = Some(SettingsAction::Theme(theme));
                        }
                    }
                    spacer(ui, 18.0);
                    section_label(ui, 26.0, "EDITOR");

                    // Font size row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let plus_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 14.0, row_rect.center().y),
                            vec2(26.0, 26.0),
                        );
                        let minus_rect = plus_rect.translate(vec2(-74.0, 0.0));
                        let plus = widgets::icon_button(
                            ui,
                            "settings-font-plus",
                            plus_rect,
                            Icon::Plus,
                            false,
                            Some("Increase font size"),
                            palette,
                        );
                        let minus = widgets::icon_button(
                            ui,
                            "settings-font-minus",
                            minus_rect,
                            Icon::Minus,
                            false,
                            Some("Decrease font size"),
                            palette,
                        );
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Font size",
                            sans(12.0),
                            palette.text,
                        );
                        let value = format!("{font_size:.0} px");
                        let value_galley =
                            painter.layout_no_wrap(value, mono(10.5), palette.text_muted);
                        painter.galley(
                            pos2(
                                minus_rect.right()
                                    + 8.0
                                    + (plus_rect.left()
                                        - minus_rect.right()
                                        - 16.0
                                        - value_galley.size().x)
                                        / 2.0,
                                row_rect.center().y - value_galley.size().y / 2.0,
                            ),
                            value_galley,
                            Color32::PLACEHOLDER,
                        );
                        if plus.clicked() {
                            action = Some(SettingsAction::FontDelta(1.0));
                        } else if minus.clicked() {
                            action = Some(SettingsAction::FontDelta(-1.0));
                        }
                    }
                    // Tab width row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Tab width",
                            sans(12.0),
                            palette.text,
                        );
                        let mut right = row_rect.right() - pad;
                        for width in [8usize, 4, 2] {
                            let chip_rect = Rect::from_min_size(
                                pos2(right - 30.0, row_rect.center().y - 12.0),
                                vec2(30.0, 24.0),
                            );
                            let response = widgets::chip(
                                ui,
                                ("settings-tab-width", width),
                                chip_rect,
                                &width.to_string(),
                                tab_width == width,
                                &format!("Tab width {width}"),
                                palette,
                            );
                            if response.clicked() && tab_width != width {
                                action = Some(SettingsAction::TabWidth(width));
                            }
                            right -= 34.0;
                        }
                    }
                    // Indent toggle row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Indent with spaces",
                            sans(12.0),
                            palette.text,
                        );
                        let switch_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 18.0, row_rect.center().y),
                            vec2(36.0, 20.0),
                        );
                        let response = ui.interact(
                            switch_rect,
                            Id::new("settings-indent-spaces"),
                            Sense::click(),
                        );
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        let track = if insert_spaces {
                            palette.accent
                        } else {
                            palette.active
                        };
                        painter.rect_filled(switch_rect, CornerRadius::same(10), track);
                        let knob_x = if insert_spaces {
                            switch_rect.right() - 10.0
                        } else {
                            switch_rect.left() + 10.0
                        };
                        painter.circle_filled(
                            pos2(knob_x, switch_rect.center().y),
                            7.0,
                            if insert_spaces {
                                palette.overlay
                            } else {
                                palette.text_muted
                            },
                        );
                        if response.clicked() {
                            action = Some(SettingsAction::Spaces(!insert_spaces));
                        }
                    }
                    // Auto-save toggle row.
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 36.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            "Auto-save",
                            sans(12.0),
                            palette.text,
                        );
                        let switch_rect = Rect::from_center_size(
                            pos2(row_rect.right() - pad - 18.0, row_rect.center().y),
                            vec2(36.0, 20.0),
                        );
                        let response = ui
                            .interact(
                                switch_rect,
                                Id::new("settings-auto-save"),
                                Sense::click(),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(
                                "Automatically save dirty files that already exist on disk after a short pause. Untitled drafts are recovered separately.",
                            );
                        let track = if auto_save {
                            palette.accent
                        } else {
                            palette.active
                        };
                        painter.rect_filled(switch_rect, CornerRadius::same(10), track);
                        let knob_x = if auto_save {
                            switch_rect.right() - 10.0
                        } else {
                            switch_rect.left() + 10.0
                        };
                        painter.circle_filled(
                            pos2(knob_x, switch_rect.center().y),
                            7.0,
                            if auto_save {
                                palette.overlay
                            } else {
                                palette.text_muted
                            },
                        );
                        if response.clicked() {
                            action = Some(SettingsAction::AutoSave(!auto_save));
                        }
                    }
                    spacer(ui, 12.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 38.0), Sense::hover());
                        let button_rect = row_rect.shrink2(vec2(pad, 2.0));
                        if widgets::button(
                            ui,
                            "settings-shortcuts",
                            button_rect,
                            "Keyboard shortcuts",
                            None,
                            ButtonKind::Secondary,
                            palette,
                        )
                        .clicked()
                        {
                            action = Some(SettingsAction::Shortcuts);
                        }
                    }
                    spacer(ui, 18.0);
                    section_label(ui, 26.0, "WORKSPACE");
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 28.0), Sense::hover());
                        let painter = ui.painter();
                        paint_icon(
                            painter,
                            Rect::from_center_size(
                                pos2(row_rect.left() + 24.0, row_rect.center().y),
                                Vec2::splat(14.0),
                            ),
                            Icon::Folder,
                            IconStyle::new(palette.text_faint).stroke(1.4),
                        );
                        let text = workspace_name
                            .clone()
                            .unwrap_or_else(|| "No folder open".to_owned());
                        let galley = widgets::truncated_galley(
                            ui.ctx(),
                            &text,
                            sans(11.0),
                            palette.text_muted,
                            row_rect.width() - 58.0,
                        );
                        painter.galley(
                            pos2(
                                row_rect.left() + 38.0,
                                row_rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            Color32::PLACEHOLDER,
                        );
                    }
                    spacer(ui, 4.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 38.0), Sense::hover());
                        let button_rect = row_rect.shrink2(vec2(pad, 2.0));
                        if widgets::button(
                            ui,
                            "settings-open-folder",
                            button_rect,
                            "Open Folder…",
                            Some(Icon::Folder),
                            ButtonKind::Secondary,
                            palette,
                        )
                        .clicked()
                        {
                            action = Some(SettingsAction::OpenFolder);
                        }
                    }
                    spacer(ui, 20.0);
                    {
                        let (row_rect, _) =
                            ui.allocate_exact_size(vec2(row_width, 40.0), Sense::hover());
                        let painter = ui.painter();
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.top() + 4.0),
                            Align2::LEFT_TOP,
                            "SnowEditor 0.1.0",
                            sans(10.5),
                            palette.text_muted,
                        );
                        painter.text(
                            pos2(row_rect.left() + 16.0, row_rect.top() + 20.0),
                            Align2::LEFT_TOP,
                            "Preferences are saved automatically.",
                            sans(10.0),
                            palette.text_faint,
                        );
                    }
                    spacer(ui, 12.0);
                });
        });

        match action {
            Some(SettingsAction::Theme(theme)) => {
                let ctx = ui.ctx().clone();
                self.set_theme(theme, &ctx);
            }
            Some(SettingsAction::FontDelta(delta)) => self.adjust_font_size(delta),
            Some(SettingsAction::TabWidth(width)) => self.set_tab_width(width),
            Some(SettingsAction::Spaces(spaces)) => self.set_insert_spaces(spaces),
            Some(SettingsAction::AutoSave(enabled)) => self.set_auto_save(enabled),
            Some(SettingsAction::Shortcuts) => {
                self.shortcut_editor = Default::default();
                self.dialog = Some(Dialog::Shortcuts);
                self.suppress_editor_input = true;
            }
            Some(SettingsAction::OpenFolder) => {
                let ctx = ui.ctx().clone();
                self.open_folder_dialog(&ctx);
            }
            None => {}
        }
    }

    // ---------------------------------------------------------------------
    // Explorer context menu
    // ---------------------------------------------------------------------

    pub(super) fn show_context_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        let palette = self.palette();
        let screen = ctx.content_rect();
        let parent = if menu.is_dir {
            menu.path.clone()
        } else {
            menu.path
                .parent()
                .map(Path::to_path_buf)
                .or_else(|| self.workspace_root().map(Path::to_path_buf))
                .unwrap_or_default()
        };
        enum MenuAction {
            NewFile(PathBuf),
            NewFolder(PathBuf),
            Rename(PathBuf),
            Delete(PathBuf, bool),
            CopyPath(PathBuf),
        }
        let workspace_root = self.workspace_root().map(Path::to_path_buf);
        let is_root = workspace_root.as_deref() == Some(menu.path.as_path());
        let mut items: Vec<(&str, Icon, bool, MenuAction)> = Vec::new();
        if menu.is_dir {
            items.push((
                "New File…",
                Icon::FilePlus,
                false,
                MenuAction::NewFile(parent.clone()),
            ));
            items.push((
                "New Folder…",
                Icon::FolderPlus,
                false,
                MenuAction::NewFolder(parent.clone()),
            ));
        }
        if !is_root {
            items.push((
                "Rename…",
                Icon::Edit,
                false,
                MenuAction::Rename(menu.path.clone()),
            ));
            items.push((
                "Copy Relative Path",
                Icon::Copy,
                false,
                MenuAction::CopyPath(menu.path.clone()),
            ));
            items.push((
                "Delete",
                Icon::Trash,
                true,
                MenuAction::Delete(menu.path.clone(), menu.is_dir),
            ));
        }

        let width = 208.0;
        let item_height = 30.0;
        let padding = 6.0;
        let height = padding * 2.0 + item_height * items.len() as f32;
        let pos = pos2(
            menu.pos.x.clamp(
                screen.left() + 6.0,
                (screen.right() - width - 6.0).max(screen.left() + 6.0),
            ),
            menu.pos.y.clamp(
                screen.top() + 6.0,
                (screen.bottom() - height - 6.0).max(screen.top() + 6.0),
            ),
        );
        let menu_rect = Rect::from_min_size(pos, vec2(width, height));

        let mut close = false;
        let mut chosen: Option<MenuAction> = None;

        // Click-outside catcher. Rendered first so the menu sits above it.
        egui::Area::new(Id::new("snow-context-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let response =
                    ui.interact(screen, Id::new("snow-context-backdrop-hit"), Sense::click());
                let pointer_outside = ui.input(|input| {
                    input
                        .pointer
                        .interact_pos()
                        .is_none_or(|pointer| !menu_rect.contains(pointer))
                });
                if (response.clicked() || response.secondary_clicked()) && pointer_outside {
                    close = true;
                }
            });
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            close = true;
        }

        egui::Area::new(Id::new("snow-context-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                widgets::paint_shadow(ui, menu_rect, 10, palette);
                widgets::paint_surface(ui, menu_rect, 10, palette.overlay, palette.border_strong);
                for (index, (label, icon, danger, action)) in items.iter().enumerate() {
                    let item_rect = Rect::from_min_size(
                        pos2(pos.x + 6.0, pos.y + padding + index as f32 * item_height),
                        vec2(width - 12.0, item_height),
                    );
                    let response = ui.interact(
                        item_rect,
                        Id::new(("snow-context-item", index)),
                        Sense::click(),
                    );
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    let painter = ui.painter().with_clip_rect(item_rect);
                    if response.hovered() {
                        painter.rect_filled(
                            item_rect,
                            CornerRadius::same(6),
                            if *danger {
                                with_alpha(palette.rose, 0.14)
                            } else {
                                palette.hover
                            },
                        );
                    }
                    let color = if *danger {
                        palette.rose
                    } else if response.hovered() {
                        palette.text
                    } else {
                        palette.text_muted
                    };
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(item_rect.left() + 18.0, item_rect.center().y),
                            Vec2::splat(15.0),
                        ),
                        *icon,
                        IconStyle::new(color).stroke(1.45),
                    );
                    painter.text(
                        pos2(item_rect.left() + 36.0, item_rect.center().y),
                        Align2::LEFT_CENTER,
                        *label,
                        sans(12.0),
                        color,
                    );
                    if response.clicked() {
                        chosen = Some(match action {
                            MenuAction::NewFile(path) => MenuAction::NewFile(path.clone()),
                            MenuAction::NewFolder(path) => MenuAction::NewFolder(path.clone()),
                            MenuAction::Rename(path) => MenuAction::Rename(path.clone()),
                            MenuAction::Delete(path, is_dir) => {
                                MenuAction::Delete(path.clone(), *is_dir)
                            }
                            MenuAction::CopyPath(path) => MenuAction::CopyPath(path.clone()),
                        });
                    }
                }
            });

        if let Some(action) = chosen {
            widgets::clear_text_focus(ctx);
            match action {
                MenuAction::NewFile(parent) => {
                    self.dialog = Some(Dialog::new_entry(parent, false));
                    self.suppress_editor_input = true;
                }
                MenuAction::NewFolder(parent) => {
                    self.dialog = Some(Dialog::new_entry(parent, true));
                    self.suppress_editor_input = true;
                }
                MenuAction::Rename(path) => {
                    let current = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.dialog = Some(Dialog::rename(path, &current));
                    self.suppress_editor_input = true;
                }
                MenuAction::Delete(path, is_dir) => {
                    self.dialog = Some(Dialog::delete(path, is_dir));
                    self.suppress_editor_input = true;
                }
                MenuAction::CopyPath(path) => {
                    let text = self
                        .workspace
                        .as_ref()
                        .and_then(|workspace| {
                            let relative = workspace.index.relative(&path);
                            if relative.is_empty() {
                                None
                            } else {
                                Some(relative)
                            }
                        })
                        .unwrap_or_else(|| displayable_path(&path).display().to_string());
                    ctx.copy_text(text.clone());
                    self.push_status("Copied relative path", StatusKind::Success);
                }
            }
        } else if !close {
            self.context_menu = Some(menu);
        }
    }
}

// -------------------------------------------------------------------------
// Tree and search view models
// -------------------------------------------------------------------------

struct TreeRow {
    path: PathBuf,
    name: String,
    is_dir: bool,
    depth: usize,
    expanded: bool,
    language: Language,
    dirty: bool,
    active: bool,
    selected: bool,
}

#[allow(clippy::too_many_arguments)]
fn collect_tree_rows(
    index: &WorkspaceIndex,
    dir: &Path,
    depth: usize,
    expanded: &HashSet<PathBuf>,
    open_dirty: &HashSet<PathBuf>,
    active_path: Option<&Path>,
    selected_entry: Option<&Path>,
    out: &mut Vec<TreeRow>,
) {
    if depth > 96 {
        return;
    }
    for entry in index.children(dir) {
        let is_expanded = entry.is_dir && expanded.contains(&entry.path);
        out.push(TreeRow {
            path: entry.path.clone(),
            name: entry.name.clone(),
            is_dir: entry.is_dir,
            depth,
            expanded: is_expanded,
            language: if entry.is_dir {
                Language::PlainText
            } else {
                Language::from_path(&entry.path)
            },
            dirty: open_dirty.contains(&entry.path),
            active: !entry.is_dir && active_path == Some(entry.path.as_path()),
            selected: selected_entry == Some(entry.path.as_path()) && !entry.is_dir,
        });
        if is_expanded {
            collect_tree_rows(
                index,
                &entry.path,
                depth + 1,
                expanded,
                open_dirty,
                active_path,
                selected_entry,
                out,
            );
        }
    }
}

struct SearchGroup {
    path: PathBuf,
    relative: String,
    hits: Vec<HitView>,
}

struct HitView {
    line: usize,
    column: usize,
    match_len: usize,
    excerpt: String,
    start: usize,
    end: usize,
}

enum SearchRow {
    Group(usize),
    Hit(usize, usize),
}

fn build_search_groups(
    result: &SearchResult,
    workspace: Option<&super::WorkspaceState>,
) -> Vec<SearchGroup> {
    let mut groups: Vec<SearchGroup> = Vec::new();
    let mut index_by_path: HashMap<PathBuf, usize> = HashMap::new();
    for hit in &result.hits {
        let group_index = if let Some(index) = index_by_path.get(&hit.path) {
            *index
        } else {
            let relative = workspace
                .map(|state| state.index.relative(&hit.path))
                .unwrap_or_else(|| hit.path.display().to_string());
            let index = groups.len();
            groups.push(SearchGroup {
                path: hit.path.clone(),
                relative,
                hits: Vec::new(),
            });
            index_by_path.insert(hit.path.clone(), index);
            index
        };
        groups[group_index].hits.push(HitView {
            line: hit.line,
            column: hit.column,
            match_len: hit.end.saturating_sub(hit.start),
            excerpt: hit.line_text.clone(),
            start: hit.start,
            end: hit.end,
        });
    }
    groups
}

/// Build a one-line, ellipsized excerpt with the matched characters highlighted.
fn hit_excerpt_galley(
    ctx: &egui::Context,
    hit: &HitView,
    max_width: f32,
    palette: &Palette,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let font = mono(11.0);
    let excerpt = &hit.excerpt;
    // The sidebar is narrow, so show a window centred on the match instead of
    // the full excerpt (whose 60-character lead-in would push the match out of
    // view). The leading ellipsis tells the reader where the window begins.
    let chars: Vec<char> = excerpt.chars().collect();
    let match_start = hit.start.min(chars.len());
    let match_end = hit.end.min(chars.len()).max(match_start);
    let window_start = if match_start > 10 {
        match_start.saturating_sub(8)
    } else {
        0
    };
    let window_end = (match_start + 96).min(chars.len()).max(match_end);
    if window_start > 0 {
        job.append(
            "…",
            0.0,
            TextFormat::simple(font.clone(), palette.text_faint),
        );
    }
    let before_raw: String = chars[window_start..match_start].iter().collect();
    let before = if window_start == 0 {
        before_raw.trim_start_matches([' ', '\t'])
    } else {
        before_raw.as_str()
    };
    let matched: String = chars[match_start..match_end].iter().collect();
    let after: String = chars[match_end..window_end].iter().collect();
    if !before.is_empty() {
        job.append(
            before,
            0.0,
            TextFormat::simple(font.clone(), palette.text_muted),
        );
    }
    if !matched.is_empty() {
        let mut format = TextFormat::simple(font.clone(), palette.text);
        format.background = with_alpha(palette.amber, 0.26);
        job.append(&matched, 0.0, format);
    }
    if !after.is_empty() {
        job.append(
            &after,
            0.0,
            TextFormat::simple(font.clone(), palette.text_muted),
        );
    }
    if before.is_empty() && matched.is_empty() && after.is_empty() && window_start == 0 {
        job.append("", 0.0, TextFormat::simple(font, palette.text_muted));
    }
    ctx.fonts_mut(|fonts| fonts.layout_job(job))
}
