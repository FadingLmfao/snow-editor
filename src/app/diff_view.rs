//! Unified Git diff overlay.
//!
//! Diffs are fetched with the `git diff` CLI, parsed by [`crate::git::diff`] and
//! shown in a centered, scrollable overlay with old/new line numbers and
//! coloured added/removed rows. The overlay is read-only and closes with Esc,
//! the close button or a click on the backdrop.

use std::path::Path;

use eframe::egui::{
    self, Color32, Id, Key, Rect, ScrollArea, Sense, Stroke, UiBuilder, Vec2, pos2,
    scroll_area::ScrollBarVisibility, vec2,
};

use super::widgets;
use super::{SnowApp, StatusKind, ToastKind};
use crate::git::diff::{DiffLineKind, FileDiff, parse_unified_diff};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{mono, sans, with_alpha};

pub(super) struct DiffView {
    title: String,
    diff: FileDiff,
}

impl SnowApp {
    /// Open the diff overlay from raw unified-diff text.
    pub(super) fn open_diff(&mut self, title: String, diff_text: &str) {
        let diff = parse_unified_diff(diff_text);
        if diff.lines.is_empty() {
            self.push_status("No diff to show", StatusKind::Info);
            return;
        }
        self.diff_view = Some(DiffView { title, diff });
        self.suppress_editor_input = true;
    }

    /// Show the diff for the active saved file against the repository.
    pub(super) fn show_active_file_diff(&mut self) {
        let Some(path) = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf))
        else {
            self.push_status("Open a saved file to view its diff", StatusKind::Info);
            return;
        };
        let Some(status) = self.git.status() else {
            self.push_status("Git status is still loading", StatusKind::Info);
            return;
        };
        let repo_root = status.repo_root.clone();
        let relative = path
            .strip_prefix(&repo_root)
            .ok()
            .map(|relative| relative.to_string_lossy().replace('\\', "/"));
        let Some(relative) = relative else {
            self.push_status(
                "The active file is outside the Git repository",
                StatusKind::Info,
            );
            return;
        };
        match crate::git::diff_for_path(&repo_root, &relative) {
            Ok(text) if !text.trim().is_empty() => {
                self.open_diff(format!("Git diff · {relative}"), &text);
            }
            Ok(_) => self.push_status(
                "No Git changes to show for the active file",
                StatusKind::Info,
            ),
            Err(error) => self.push_toast(ToastKind::Error, error),
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn fixture_diff_demo(&mut self) {
        const SAMPLE: &str = "\
diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -18,7 +18,9 @@ fn main() {
     let root = env::args()
         .nth(1)
         .map(PathBuf::from)
-        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT));
+        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT));
+    // Read the workspace once, then answer from memory.
+    let started = Instant::now();
 
     if let Err(error) = run(&root) {
         eprintln!(\"atlas: {error}\");
diff --git a/tasks.json b/tasks.json
new file mode 100644
--- /dev/null
+++ b/tasks.json
@@ -0,0 +1,4 @@
+{
+  \"tasks\": [
+    { \"label\": \"Build Atlas\", \"command\": \"cargo\", \"args\": [\"build\"] }
+  ]
+}
";
        self.open_diff("Git diff · src/main.rs".to_owned(), SAMPLE);
    }

    pub(super) fn show_diff_overlay(&mut self, ctx: &egui::Context) {
        let Some(view) = self.diff_view.take() else {
            return;
        };
        let palette = self.palette();
        let screen = ctx.content_rect();
        let width = (screen.width() - 80.0).clamp(560.0, 1080.0);
        let height = (screen.height() - 110.0).clamp(300.0, 660.0);
        let rect = Rect::from_center_size(screen.center(), vec2(width, height));
        let mut close = false;
        egui::Area::new(Id::new("snow-diff-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let response =
                    ui.interact(screen, Id::new("snow-diff-backdrop-hit"), Sense::click());
                ui.painter().rect_filled(screen, 0, palette.backdrop);
                let pointer_outside = ui.input(|input| {
                    input
                        .pointer
                        .interact_pos()
                        .is_none_or(|pointer| !rect.contains(pointer))
                });
                if response.clicked() && pointer_outside {
                    close = true;
                }
            });
        egui::Area::new(Id::new("snow-diff"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                widgets::paint_shadow(ui, rect, 12, palette);
                widgets::paint_surface(ui, rect, 12, palette.overlay, palette.border_strong);
                let painter = ui.painter().with_clip_rect(rect);
                let header = Rect::from_min_size(rect.min, vec2(rect.width(), 46.0));
                paint_icon(
                    &painter,
                    Rect::from_center_size(
                        pos2(header.left() + 22.0, header.center().y),
                        Vec2::splat(16.0),
                    ),
                    Icon::Diff,
                    IconStyle::new(palette.accent).stroke(1.5),
                );
                let title_galley = widgets::truncated_galley(
                    ctx,
                    &view.title,
                    crate::ui::theme::medium(12.5),
                    palette.text,
                    (header.width() - 280.0).max(120.0),
                );
                painter.galley(
                    pos2(
                        header.left() + 38.0,
                        header.center().y - title_galley.size().y / 2.0,
                    ),
                    title_galley,
                    Color32::PLACEHOLDER,
                );
                let close_rect = Rect::from_center_size(
                    pos2(header.right() - 26.0, header.center().y),
                    vec2(28.0, 28.0),
                );
                if widgets::icon_button(
                    ui,
                    "diff-close",
                    close_rect,
                    Icon::Close,
                    false,
                    Some("Close diff (Esc)"),
                    palette,
                )
                .clicked()
                {
                    close = true;
                }
                let summary = format!("+{}  -{}", view.diff.added, view.diff.removed);
                let summary_galley =
                    painter.layout_no_wrap(summary, mono(10.0), palette.text_muted);
                let summary_x = close_rect.left() - 14.0 - summary_galley.size().x;
                painter.galley(
                    pos2(summary_x, header.center().y - summary_galley.size().y / 2.0),
                    summary_galley,
                    Color32::PLACEHOLDER,
                );
                if view.diff.truncated {
                    painter.text(
                        pos2(summary_x - 10.0, header.center().y),
                        egui::Align2::RIGHT_CENTER,
                        "truncated",
                        sans(10.0),
                        palette.amber,
                    );
                }
                painter.line_segment(
                    [
                        pos2(rect.left() + 1.0, header.bottom()),
                        pos2(rect.right() - 1.0, header.bottom()),
                    ],
                    Stroke::new(1.0, palette.border),
                );
                let body = Rect::from_min_max(
                    pos2(rect.left() + 1.0, header.bottom()),
                    pos2(rect.right() - 1.0, rect.bottom() - 1.0),
                );
                let font = mono(11.0);
                let char_width = ctx
                    .fonts_mut(|fonts| fonts.glyph_width(&font, 'M'))
                    .max(1.0);
                let row_height = 18.0;
                let gutter = 42.0;
                let max_columns = view
                    .diff
                    .lines
                    .iter()
                    .map(|line| {
                        line.text.chars().count()
                            + usize::from(matches!(
                                line.kind,
                                DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context
                            ))
                    })
                    .max()
                    .unwrap_or(1)
                    .max(1);
                let content_width =
                    (18.0 + gutter * 2.0 + 16.0 + max_columns as f32 * char_width + 24.0)
                        .max(body.width());
                let content_height =
                    (view.diff.lines.len() as f32 * row_height + 16.0).max(body.height());
                ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                    ScrollArea::both()
                        .id_salt("snow-diff-scroll")
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
                        .show_viewport(ui, |ui, viewport| {
                            let origin = ui.max_rect().min;
                            ui.expand_to_include_rect(Rect::from_min_size(
                                origin,
                                vec2(content_width, content_height),
                            ));
                            let clip = body.intersect(ui.clip_rect());
                            let painter = ui.painter().with_clip_rect(clip);
                            if view.diff.lines.is_empty() {
                                return;
                            }
                            let first = ((viewport.min.y / row_height).floor().max(0.0) as usize)
                                .min(view.diff.lines.len().saturating_sub(1));
                            let last = (((viewport.max.y / row_height).ceil() as usize) + 1)
                                .min(view.diff.lines.len());
                            for (index, line) in view
                                .diff
                                .lines
                                .iter()
                                .enumerate()
                                .skip(first)
                                .take(last - first)
                            {
                                let y = origin.y + 8.0 + index as f32 * row_height;
                                let row = Rect::from_min_size(
                                    pos2(origin.x, y),
                                    vec2(content_width, row_height),
                                );
                                let (background, color) = match line.kind {
                                    DiffLineKind::Added => {
                                        (Some(with_alpha(palette.green, 0.10)), palette.green)
                                    }
                                    DiffLineKind::Removed => {
                                        (Some(with_alpha(palette.rose, 0.10)), palette.rose)
                                    }
                                    DiffLineKind::Hunk => (None, palette.accent),
                                    DiffLineKind::FileHeader | DiffLineKind::Meta => {
                                        (None, palette.text_faint)
                                    }
                                    DiffLineKind::Context => (None, palette.text_muted),
                                };
                                if let Some(background) = background {
                                    painter.rect_filled(row, 0, background);
                                }
                                let old_text = line
                                    .old_line
                                    .map(|number| number.to_string())
                                    .unwrap_or_default();
                                let old_galley = painter.layout_no_wrap(
                                    old_text,
                                    mono(10.0),
                                    palette.text_faint,
                                );
                                painter.galley(
                                    pos2(
                                        origin.x + 12.0 + 34.0 - old_galley.size().x,
                                        y + (row_height - old_galley.size().y) / 2.0,
                                    ),
                                    old_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let new_text = line
                                    .new_line
                                    .map(|number| number.to_string())
                                    .unwrap_or_default();
                                let new_galley = painter.layout_no_wrap(
                                    new_text,
                                    mono(10.0),
                                    palette.text_faint,
                                );
                                painter.galley(
                                    pos2(
                                        origin.x + 12.0 + 34.0 + 8.0 + 34.0 - new_galley.size().x,
                                        y + (row_height - new_galley.size().y) / 2.0,
                                    ),
                                    new_galley,
                                    Color32::PLACEHOLDER,
                                );
                                let text_x = origin.x + 12.0 + gutter * 2.0 + 16.0;
                                let text = match line.kind {
                                    DiffLineKind::Added => format!("+{}", line.text),
                                    DiffLineKind::Removed => format!("-{}", line.text),
                                    DiffLineKind::Context => format!(" {}", line.text),
                                    _ => line.text.clone(),
                                };
                                let galley = painter.layout_no_wrap(text, font.clone(), color);
                                painter.galley(
                                    pos2(text_x, y + (row_height - galley.size().y) / 2.0),
                                    galley,
                                    Color32::PLACEHOLDER,
                                );
                            }
                        });
                });
            });
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if close || escape {
            self.diff_view = None;
            widgets::clear_text_focus(ctx);
        } else {
            self.diff_view = Some(view);
            self.suppress_editor_input = true;
        }
    }
}
