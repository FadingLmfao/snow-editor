//! Debug-only UI fixtures used to capture deterministic screenshots.
//!
//! Enabled only in debug builds when `SNOW_UI_FIXTURE` is set, and only when
//! the process is launched with an explicit workspace. It is not reachable in
//! release builds and is never consulted during normal startup.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{ColorImage, Context, Event, UserData, ViewportCommand, vec2};

use super::palette::{Dialog, PaletteMode};
use super::{Activity, PendingClose, SnowApp, WorkspaceState, displayable_path};
use crate::editor::Position;
use crate::ui::theme::ThemeKind;
use crate::workspace;

pub(super) struct FixtureScreenshot {
    pub path: PathBuf,
    pub deadline: Instant,
    pub requested: bool,
}

/// Debug-only LSP interaction fired once the language server is ready, so
/// fixture screenshots can exercise hover/completion/definition/formatting.
#[derive(Clone, Copy, Debug)]
pub(super) enum FixtureLspAction {
    Hover,
    Completion,
    Definition,
    Format,
    Save,
}

impl SnowApp {
    /// Fire a pending fixture LSP action once the server has had time to load
    /// the workspace (rust-analyzer returns empty results while loading).
    pub(super) fn advance_fixture_lsp(&mut self) {
        let Some(action) = self.fixture_lsp else {
            return;
        };
        let Some(index) = self.active_tab else {
            return;
        };
        let Some(path) = self.tabs[index].doc.path().map(Path::to_path_buf) else {
            return;
        };
        let ready = self.lsp.is_ready_for(&path);
        if !ready {
            return;
        }
        let since = *self.fixture_lsp_ready.get_or_insert_with(Instant::now);
        // rust-analyzer answers Ready before the workspace is loaded and returns
        // empty hover/completion results during that window; wait until the
        // project has had time to load before firing the screenshot action.
        if since.elapsed() < Duration::from_millis(10_000) {
            return;
        }
        self.fixture_lsp = None;
        match action {
            FixtureLspAction::Hover => self.lsp_show_hover_at_caret(),
            FixtureLspAction::Completion => self.lsp_trigger_completion(),
            FixtureLspAction::Definition => self.lsp_go_to_definition(),
            FixtureLspAction::Format => self.lsp_format_document(),
            FixtureLspAction::Save => self.save_active(),
        }
    }

    /// Debug-only framebuffer screenshot capture. Reads the OpenGL framebuffer
    /// through egui's `Screenshot` viewport command, writes a BMP, then exits.
    /// This works even when the window is occluded by other applications.
    pub(super) fn advance_fixture_screenshot(&mut self, ctx: &Context) {
        let Some(shot) = &mut self.fixture_screenshot else {
            return;
        };
        let captured = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = captured {
            let path = shot.path.clone();
            match write_bmp(&path, &image) {
                Ok(()) => eprintln!("fixture screenshot saved: {}", path.display()),
                Err(error) => eprintln!(
                    "fixture screenshot failed for `{}`: {error}",
                    path.display()
                ),
            }
            std::process::exit(0);
        }
        if !shot.requested && Instant::now() >= shot.deadline {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
            shot.requested = true;
        }
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    pub(super) fn apply_ui_fixture(&mut self, path: Option<&Path>, fixture: &str, ctx: &Context) {
        let tokens: Vec<&str> = fixture
            .split(',')
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .collect();

        if let Some(path) = path {
            if path.is_dir() {
                match workspace::scan_workspace(path) {
                    Ok(index) => {
                        let root = index.root.clone();
                        self.expanded_dirs.clear();
                        self.expanded_dirs.insert(root.clone());
                        self.workspace_generation = self.workspace_generation.wrapping_add(1);
                        self.workspace = Some(WorkspaceState {
                            index: Arc::new(index),
                        });
                        self.refresh_tree_watch_snapshot();
                        self.reload_workspace_tasks();
                        self.last_tree_poll = Instant::now();
                        self.active_activity = Activity::Explorer;
                        self.sidebar_visible = true;
                        self.settings.remember_folder(&displayable_path(&root));
                        self.persist_settings();
                    }
                    Err(error) => {
                        self.push_toast(
                            super::ToastKind::Error,
                            format!("Fixture could not scan `{}`: {error}", path.display()),
                        );
                    }
                }
            } else if path.is_file() {
                self.open_file(path);
            }
        }

        let root = self
            .workspace
            .as_ref()
            .map(|state| state.index.root.clone())
            .unwrap_or_default();

        for token in tokens {
            if token == "empty" {
                continue;
            }
            if token == "settings" {
                self.open_settings();
                continue;
            }
            if token == "shortcuts" {
                self.dialog = Some(Dialog::Shortcuts);
                self.suppress_editor_input = true;
                continue;
            }
            if token == "expandall" {
                if let Some(workspace) = &self.workspace {
                    self.expanded_dirs
                        .extend(workspace.index.dirs.keys().cloned());
                }
                continue;
            }
            if token == "newfile" {
                self.dialog = Some(Dialog::new_entry(root.clone(), false));
                self.suppress_editor_input = true;
                continue;
            }
            if token == "newfolder" {
                self.dialog = Some(Dialog::new_entry(root.clone(), true));
                self.suppress_editor_input = true;
                continue;
            }
            if token == "delete" {
                self.dialog = Some(Dialog::delete(root.join("README.md"), false));
                self.suppress_editor_input = true;
                continue;
            }
            if token == "unsaved" {
                self.new_untitled();
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc
                        .insert_text("// A draft that has not been saved yet.\nfn main() {}\n");
                }
                if let Some(tab) = self.active_tab_ref() {
                    let id = tab.id;
                    let name = tab.title.clone();
                    self.dialog = Some(Dialog::unsaved(id, PendingClose::Tab(id), name));
                    self.suppress_editor_input = true;
                }
                continue;
            }
            if let Some(theme) = token.strip_prefix("theme:") {
                let theme = match theme {
                    "paper" | "porcelain" => ThemeKind::PaperSnow,
                    _ => ThemeKind::GlacierNight,
                };
                self.set_theme(theme, ctx);
                continue;
            }
            if let Some(relative) = token.strip_prefix("expand:") {
                self.expanded_dirs.insert(root.join(relative));
                continue;
            }
            if let Some(relative) = token.strip_prefix("select:") {
                self.selected_entry = Some(root.join(relative));
                continue;
            }
            if let Some(size) = token.strip_prefix("size:") {
                if let Some((width, height)) = size.split_once('x')
                    && let (Ok(width), Ok(height)) = (width.parse::<f32>(), height.parse::<f32>())
                {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(width, height)));
                }
                continue;
            }
            if let Some(size) = token.strip_prefix("font:") {
                if let Ok(size) = size.parse::<f32>() {
                    self.settings.font_size =
                        size.clamp(crate::config::MIN_FONT_SIZE, crate::config::MAX_FONT_SIZE);
                }
                continue;
            }
            if let Some(relative) = token.strip_prefix("file:") {
                self.open_file(&root.join(relative));
                continue;
            }
            if let Some(query) = token.strip_prefix("palette:") {
                self.open_palette(PaletteMode::Files);
                if let Some(state) = &mut self.palette_overlay {
                    state.query = query.to_owned();
                    state.selected = 0;
                }
                continue;
            }
            if let Some(query) = token.strip_prefix("commands:") {
                self.open_palette(PaletteMode::Commands);
                if let Some(state) = &mut self.palette_overlay {
                    state.query = query.to_owned();
                    state.selected = 0;
                }
                continue;
            }
            if let Some(query) = token.strip_prefix("symbols:") {
                self.open_palette(PaletteMode::Symbols);
                if let Some(state) = &mut self.palette_overlay {
                    state.query = query.to_owned();
                    state.selected = 0;
                }
                continue;
            }
            if let Some(query) = token.strip_prefix("find:") {
                if let Some(tab) = self.active_tab_mut() {
                    tab.find.open = true;
                    tab.find.replace_open = false;
                    tab.find.query = query.to_owned();
                    tab.find.needs_focus = false;
                    tab.find.invalidate();
                    tab.find.refresh(&tab.doc);
                    tab.find.step(&mut tab.doc, true);
                    tab.reveal_cursor = true;
                    tab.blink_reset = Instant::now();
                }
                continue;
            }
            if let Some(query) = token.strip_prefix("replace:") {
                if let Some(tab) = self.active_tab_mut() {
                    tab.find.open = true;
                    tab.find.replace_open = true;
                    tab.find.query = query.to_owned();
                    tab.find.replacement = "document".to_owned();
                    tab.find.needs_focus = false;
                    tab.find.invalidate();
                    tab.find.refresh(&tab.doc);
                    tab.find.step(&mut tab.doc, true);
                    tab.reveal_cursor = true;
                    tab.blink_reset = Instant::now();
                }
                continue;
            }
            if let Some(query) = token.strip_prefix("search:") {
                self.active_activity = Activity::Search;
                self.sidebar_visible = true;
                self.search.query = query.to_owned();
                self.search.needs_focus = false;
                self.force_search();
                continue;
            }
            if let Some(spec) = token.strip_prefix("searchreplace:") {
                if let Some((query, replacement)) = spec.split_once(':') {
                    self.active_activity = Activity::Search;
                    self.sidebar_visible = true;
                    self.search.query = query.to_owned();
                    self.search.replace_query = replacement.to_owned();
                    self.search.replace_open = true;
                    self.search.replace_needs_focus = false;
                    self.search.needs_focus = false;
                    self.force_search();
                }
                continue;
            }
            if let Some(spec) = token.strip_prefix("replacedialog:") {
                if let Some((query, replacement)) = spec.split_once(':') {
                    self.active_activity = Activity::Search;
                    self.sidebar_visible = true;
                    self.search.query = query.to_owned();
                    self.search.replace_query = replacement.to_owned();
                    self.search.replace_open = true;
                    self.search.replace_needs_focus = false;
                    self.search.needs_focus = false;
                    self.force_search();
                    self.dialog = Some(Dialog::ReplaceAll {
                        query: query.to_owned(),
                        replacement: replacement.to_owned(),
                        case_sensitive: false,
                        use_regex: false,
                        hits: 4,
                        files: 2,
                    });
                    self.suppress_editor_input = true;
                }
                continue;
            }
            if let Some(spec) = token.strip_prefix("applyreplace:") {
                if let Some((query, replacement)) = spec.split_once(':') {
                    self.start_project_replace(
                        query.to_owned(),
                        replacement.to_owned(),
                        false,
                        false,
                    );
                }
                continue;
            }
            if let Some(line) = token.strip_prefix("cursor:") {
                if let Ok(line) = line.parse::<usize>()
                    && self.jump_to_line(line).is_ok()
                    && let Some(tab) = self.active_tab_mut()
                {
                    tab.blink_reset = Instant::now();
                }
                continue;
            }
            if let Some(spec) = token.strip_prefix("caret:") {
                if let Some((line, column)) = spec.split_once(':')
                    && let (Ok(line), Ok(column)) = (line.parse::<usize>(), column.parse::<usize>())
                    && let Some(tab) = self.active_tab_mut()
                {
                    tab.doc
                        .set_cursor(Position::new(line.saturating_sub(1), column), false);
                    tab.reveal_cursor = true;
                    tab.blink_reset = Instant::now();
                }
                continue;
            }
            if let Some(text) = token.strip_prefix("status:") {
                self.push_status(text.to_owned(), super::StatusKind::Success);
                continue;
            }
            if token == "lsp-hover" {
                self.fixture_lsp = Some(FixtureLspAction::Hover);
                self.fixture_lsp_ready = None;
                continue;
            }
            if token == "lsp-completion" {
                self.fixture_lsp = Some(FixtureLspAction::Completion);
                self.fixture_lsp_ready = None;
                continue;
            }
            if token == "lsp-definition" {
                self.fixture_lsp = Some(FixtureLspAction::Definition);
                self.fixture_lsp_ready = None;
                continue;
            }
            if token == "lsp-format" {
                self.fixture_lsp = Some(FixtureLspAction::Format);
                self.fixture_lsp_ready = None;
                continue;
            }
            if token == "lsp-save" {
                self.fixture_lsp = Some(FixtureLspAction::Save);
                self.fixture_lsp_ready = None;
                continue;
            }
            if token == "taskdemo" {
                self.task.fixture_demo();
                continue;
            }
            if token == "taskpicker" {
                self.open_palette(PaletteMode::Tasks);
                continue;
            }
            if let Some(label) = token.strip_prefix("wstask:") {
                if let Some(index) = self
                    .task_config
                    .tasks
                    .iter()
                    .position(|task| task.label == label)
                {
                    self.run_workspace_task(index);
                }
                continue;
            }
            if token == "runprobe" {
                self.task.fixture_run_probe();
                continue;
            }
            if token == "output" {
                self.toggle_output();
                continue;
            }
            if token == "gitdemo" {
                let root = self.workspace_root().map(Path::to_path_buf);
                self.git.fixture_demo(root.as_deref());
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                continue;
            }
            if token == "gittree" {
                let root = self.workspace_root().map(Path::to_path_buf);
                self.git.fixture_demo(root.as_deref());
                self.active_activity = Activity::Explorer;
                self.sidebar_visible = true;
                continue;
            }
            if token == "git" {
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                self.request_git_refresh();
                continue;
            }
            if token == "gitcommit" {
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                self.request_git_commit_dialog();
                continue;
            }
            if token == "gitdiff" {
                let root = self.workspace_root().map(Path::to_path_buf);
                self.git.fixture_demo(root.as_deref());
                self.active_activity = Activity::Git;
                self.sidebar_visible = true;
                self.fixture_diff_demo();
                continue;
            }
            if token == "revert" {
                self.request_revert_active_file();
                continue;
            }
            if token == "diskconflict" {
                if let Some(tab) = self.active_tab_mut() {
                    tab.disk_conflict = true;
                }
                continue;
            }
            if token == "autosave" {
                self.settings.auto_save = true;
                self.auto_save_last = Instant::now() - Duration::from_secs(5);
                continue;
            }
            if let Some(text) = token.strip_prefix("type:") {
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.insert_text(text);
                    tab.reveal_cursor = true;
                }
                continue;
            }
            if let Some(text) = token.strip_prefix("untitled:") {
                self.new_untitled();
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.insert_text(text);
                    tab.reveal_cursor = true;
                }
                continue;
            }
            if let Some(command) = token.strip_prefix("console:") {
                self.task.visible = true;
                self.task.console_input = command.to_owned();
                self.submit_console_command();
                continue;
            }
        }
    }
}

/// Write a 24-bit bottom-up BMP. Only used by the debug fixture; keeping it
/// dependency-free avoids adding an image encoder just for screenshots.
fn write_bmp(path: &Path, image: &ColorImage) -> Result<(), String> {
    let [width, height] = image.size;
    if width == 0 || height == 0 || image.pixels.len() != width * height {
        return Err("invalid framebuffer image".to_owned());
    }
    let row_stride = (width * 3).div_ceil(4) * 4;
    let pixel_bytes = row_stride
        .checked_mul(height)
        .ok_or_else(|| "screenshot is too large".to_owned())?;
    let file_size = 54u32
        .checked_add(u32::try_from(pixel_bytes).map_err(|_| "screenshot is too large".to_owned())?)
        .ok_or_else(|| "screenshot is too large".to_owned())?;
    let mut writer = BufWriter::new(
        File::create(path).map_err(|error| format!("create `{}`: {error}", path.display()))?,
    );
    let mut header = Vec::with_capacity(54);
    header.extend_from_slice(b"BM");
    header.extend_from_slice(&file_size.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&54u32.to_le_bytes());
    header.extend_from_slice(&40u32.to_le_bytes());
    header.extend_from_slice(&(width as i32).to_le_bytes());
    header.extend_from_slice(&(height as i32).to_le_bytes()); // positive = bottom-up
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&24u16.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    header.extend_from_slice(&2835i32.to_le_bytes());
    header.extend_from_slice(&2835i32.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    writer
        .write_all(&header)
        .map_err(|error| format!("write BMP header: {error}"))?;
    let mut row = vec![0u8; row_stride];
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = image.pixels[y * width + x];
            row[x * 3] = pixel.b();
            row[x * 3 + 1] = pixel.g();
            row[x * 3 + 2] = pixel.r();
        }
        writer
            .write_all(&row)
            .map_err(|error| format!("write BMP pixels: {error}"))?;
    }
    writer
        .flush()
        .map_err(|error| format!("flush BMP: {error}"))?;
    Ok(())
}
