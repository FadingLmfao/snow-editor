//! Right-click menu for the explorer tree.
//!
//! The menu target (position, path, kind) is stored in `SnowApp::context_menu`
//! so any click, shortcut or file action elsewhere can dismiss it. Choosing an
//! item only opens the matching dialog or copies the relative path; the actual
//! file operations run through `SnowApp`'s dialog flow, not here.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, Id, Key, Rect, Sense, Vec2, pos2, vec2,
};

use crate::app::palette::Dialog;
use crate::app::widgets;
use crate::app::{SnowApp, StatusKind, displayable_path};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{sans, with_alpha};

impl SnowApp {
    // ---------------------------------------------------------------------
    // Explorer context menu
    // ---------------------------------------------------------------------

    pub(in crate::app) fn show_context_menu(&mut self, ctx: &egui::Context) {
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
