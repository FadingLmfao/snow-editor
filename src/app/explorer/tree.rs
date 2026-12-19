//! The Files segment: a flattened, virtualized view of the workspace tree.
//!
//! Each frame the visible tree is flattened into a `Vec<TreeRow>` so
//! `ScrollArea::show_rows` only paints what is on screen; `collect_tree_rows`
//! bounds recursion depth so pathological directory nesting cannot recurse
//! forever. Row clicks and the header actions are handled here; the right-click
//! menu itself lives in `context_menu`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder,
    Vec2, pos2, vec2,
};

use super::ContextMenuState;
use crate::app::git_view::git_status_color;
use crate::app::palette::Dialog;
use crate::app::widgets::{self, ButtonKind};
use crate::app::{SnowApp, ToastKind};
use crate::syntax::Language;
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{medium, mono, sans, with_alpha};
use crate::workspace::WorkspaceIndex;

/// Height of a single tree row; also the scroll unit for virtualization.
const TREE_ROW_HEIGHT: f32 = 28.0;

impl SnowApp {
    // ---------------------------------------------------------------------
    // Explorer: files tree
    // ---------------------------------------------------------------------

    pub(super) fn show_explorer_panel(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let ctx = ui.ctx().clone();
        let row_x = rect.left() + 12.0;
        // --- FILES header --------------------------------------------------
        let files_header_y = rect.top() + 6.0;
        let label = widgets::tracked_galley(&ctx, "FILES", medium(10.0), palette.text_muted, 1.0);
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
                // Virtualized rows use their declared height without egui's
                // additional inter-widget gap.
                ui.spacing_mut().item_spacing.y = 0.0;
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
                                if row.active { medium(12.5) } else { sans(12.5) },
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
}

// -------------------------------------------------------------------------
// Tree view model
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
