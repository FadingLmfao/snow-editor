//! Project search segment: query/replace inputs, option toggles and the
//! collapsed-by-file result list.
//!
//! Worker scheduling lives in `search_jobs`; this module only renders state and
//! turns clicks into intents (open a hit at its match, toggle a file group,
//! request replace). `build_search_groups` folds the flat hit list returned by
//! the workspace search into one group per file while preserving hit order.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Id, Key, Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2,
    pos2, text::TextFormat, vec2,
};

use crate::app::widgets::{self, ButtonKind, SEARCH_INPUT_ID};
use crate::app::{SnowApp, WorkspaceState};
use crate::editor::Position;
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{Palette, medium, mono, sans, with_alpha};
use crate::workspace::SearchResult;

/// Height of a result group/hit row; also the scroll unit for virtualization.
const SEARCH_RESULT_ROW_HEIGHT: f32 = 28.0;

impl SnowApp {
    // ---------------------------------------------------------------------
    // Project search
    // ---------------------------------------------------------------------

    pub(super) fn show_search_panel(&mut self, ui: &mut Ui, rect: Rect) {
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
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                pos2(input_rect.left() + 16.0, input_rect.center().y),
                Vec2::splat(14.0),
            ),
            Icon::Search,
            IconStyle::new(palette.text_faint).stroke(1.4),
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
                pos2(replace_rect.right() - 104.0, replace_rect.top() + 1.0),
                vec2(104.0, 30.0),
            );
            let replace_input_rect = Rect::from_min_max(
                replace_rect.min,
                pos2(replace_button_rect.left() - 8.0, replace_rect.max.y),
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
                Some(Icon::Replace),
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
        let case = widgets::icon_button(
            ui,
            "search-case",
            case_rect,
            Icon::CaseSensitive,
            self.search.case_sensitive,
            Some("Match case"),
            palette,
        );
        x += 34.0;
        let regex_rect = Rect::from_min_size(pos2(x, options_y), vec2(30.0, 24.0));
        let regex = widgets::icon_button(
            ui,
            "search-regex",
            regex_rect,
            Icon::Regex,
            self.search.use_regex,
            Some("Use regular expression"),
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
}

// -------------------------------------------------------------------------
// Search result view models
// -------------------------------------------------------------------------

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
    workspace: Option<&WorkspaceState>,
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
