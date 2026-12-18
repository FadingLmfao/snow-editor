//! Output drawer and task runner state.
//!
//! One task runs at a time in a background process. Its stdout/stderr stream
//! into the output drawer inside the editor card; starting a new task stops the
//! previous one, and the drawer is keyboard-free beyond its toolbar buttons and
//! the Run/Stop/Toggle Output commands.

use std::path::Path;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, Rect, ScrollArea, Stroke, Ui, UiBuilder, Vec2, pos2,
    scroll_area::ScrollBarVisibility, vec2,
};

use super::widgets;
use super::{SnowApp, StatusKind};
use crate::icons::{Icon, IconStyle, paint_icon};
use crate::task::{self, OutputStream, RunningTask, TaskEvent, TaskKind, TaskSpec};
use crate::theme::{Palette, medium, mono, sans};

const MAX_OUTPUT_LINES: usize = 5000;
const OUTPUT_ROW_HEIGHT: f32 = 17.0;

enum OutputLine {
    Command(String),
    Stdout(String),
    Stderr(String),
}

impl OutputLine {
    fn text(&self) -> &str {
        match self {
            Self::Command(text) | Self::Stdout(text) | Self::Stderr(text) => text,
        }
    }
}

enum OutputStatus {
    Idle,
    Running,
    Succeeded,
    Failed(Option<i32>),
    Stopped,
    Error(String),
}

pub(super) struct TaskPanel {
    pub visible: bool,
    run: Option<RunningTask>,
    lines: Vec<OutputLine>,
    status: OutputStatus,
    label: String,
    stop_requested: bool,
}

impl Default for TaskPanel {
    fn default() -> Self {
        Self {
            visible: false,
            run: None,
            lines: Vec::new(),
            status: OutputStatus::Idle,
            label: String::new(),
            stop_requested: false,
        }
    }
}

impl TaskPanel {
    fn is_running(&self) -> bool {
        matches!(self.status, OutputStatus::Running)
    }

    fn attach(&mut self, running: RunningTask) {
        self.visible = true;
        self.lines.clear();
        let mut command = running.spec.program.clone();
        for argument in &running.spec.args {
            command.push(' ');
            if argument.contains(' ') {
                command.push('"');
                command.push_str(argument);
                command.push('"');
            } else {
                command.push_str(argument);
            }
        }
        self.lines.push(OutputLine::Command(format!("$ {command}")));
        self.label = running.spec.label.clone();
        self.status = OutputStatus::Running;
        self.stop_requested = false;
        // Replacing `run` drops any previous RunningTask, which stops it.
        self.run = Some(running);
    }

    fn fail(&mut self, message: String) {
        self.visible = true;
        self.run = None;
        self.lines.clear();
        self.label = "Task".to_owned();
        self.status = OutputStatus::Error(message);
        self.stop_requested = false;
    }

    fn stop(&mut self) {
        if let Some(run) = &self.run {
            run.stop();
            self.stop_requested = true;
        }
    }

    fn clear(&mut self) {
        self.lines.clear();
    }

    /// Populate the drawer with representative output for UI screenshots.
    #[cfg(debug_assertions)]
    pub(super) fn fixture_demo(&mut self) {
        self.visible = true;
        self.run = None;
        self.label = "cargo check".to_owned();
        self.status = OutputStatus::Succeeded;
        self.stop_requested = false;
        self.lines = vec![
            OutputLine::Command("$ cargo check".to_owned()),
            OutputLine::Stdout("    Checking atlas v0.1.0 (samples/atlas)".to_owned()),
            OutputLine::Stderr(
                "warning: unused variable: `unused` --> src/workspace.rs:42:9".to_owned(),
            ),
            OutputLine::Stdout(
                "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.42s"
                    .to_owned(),
            ),
        ];
    }

    /// Run a tiny cross-platform probe command through the real task pipeline
    /// so screenshots can verify streaming output and exit status end to end.
    #[cfg(debug_assertions)]
    pub(super) fn fixture_run_probe(&mut self) {
        #[cfg(windows)]
        let (program, args) = (
            "cmd".to_owned(),
            vec![
                "/C".to_owned(),
                "echo probe stdout & echo probe stderr 1>&2".to_owned(),
            ],
        );
        #[cfg(not(windows))]
        let (program, args) = (
            "sh".to_owned(),
            vec![
                "-c".to_owned(),
                "echo probe stdout; echo probe stderr 1>&2".to_owned(),
            ],
        );
        let spec = TaskSpec {
            kind: TaskKind::CargoCheck,
            label: "probe".to_owned(),
            program,
            args,
            cwd: std::env::current_dir().unwrap_or_else(|_| ".".into()),
        };
        match task::spawn(&spec) {
            Ok(running) => self.attach(running),
            Err(message) => self.fail(message),
        }
    }
}

impl SnowApp {
    /// Poll the running task's channel. Called once per frame before drawing.
    pub(super) fn advance_task(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(run) = &self.task.run {
            loop {
                match run.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        let waiting = self.task.run.is_some();
        for event in events {
            match event {
                TaskEvent::Line { stream, text } => {
                    let line = match stream {
                        OutputStream::Stdout => OutputLine::Stdout(text),
                        OutputStream::Stderr => OutputLine::Stderr(text),
                    };
                    self.task.lines.push(line);
                    if self.task.lines.len() > MAX_OUTPUT_LINES {
                        let overflow = self.task.lines.len() - MAX_OUTPUT_LINES;
                        self.task.lines.drain(0..overflow);
                    }
                }
                TaskEvent::Finished { exit_code, success } => {
                    self.task.status = if self.task.stop_requested {
                        OutputStatus::Stopped
                    } else if success {
                        OutputStatus::Succeeded
                    } else {
                        OutputStatus::Failed(exit_code)
                    };
                }
            }
        }
        if disconnected {
            if matches!(self.task.status, OutputStatus::Running) {
                self.task.status =
                    OutputStatus::Error("The task ended without an exit status.".to_owned());
            }
            self.task.run = None;
        }
        if waiting && self.task.run.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn start_task_spec(&mut self, spec: TaskSpec) {
        match task::spawn(&spec) {
            Ok(running) => self.task.attach(running),
            Err(message) => {
                self.task.fail(message.clone());
                self.push_toast(super::ToastKind::Error, message);
            }
        }
    }

    pub(super) fn run_task(&mut self, kind: TaskKind) {
        let workspace_root = self.workspace_root().map(Path::to_path_buf);
        let active_file = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf));
        match task::resolve_task(kind, workspace_root.as_deref(), active_file.as_deref()) {
            Ok(spec) => self.start_task_spec(spec),
            Err(message) => {
                self.task.fail(message);
            }
        }
    }

    pub(super) fn run_default_task(&mut self) {
        let workspace_root = self.workspace_root().map(Path::to_path_buf);
        let active_file = self
            .active_tab_ref()
            .and_then(|tab| tab.doc.path().map(Path::to_path_buf));
        match task::default_task(workspace_root.as_deref(), active_file.as_deref()) {
            Ok(spec) => self.start_task_spec(spec),
            Err(message) => {
                self.task.fail(message);
            }
        }
    }

    pub(super) fn stop_task(&mut self) {
        if self.task.is_running() {
            self.task.stop();
            self.push_status("Stopping task…", StatusKind::Info);
        } else {
            self.push_status("No task is running", StatusKind::Info);
        }
    }

    pub(super) fn toggle_output(&mut self) {
        self.task.visible = !self.task.visible;
    }

    pub(super) fn clear_output(&mut self) {
        self.task.clear();
    }

    /// Draw the output drawer inside the editor card. The caller reserves a
    /// rect between the code surface and the footer.
    pub(super) fn show_output_drawer(&mut self, ui: &mut Ui, rect: Rect) {
        let palette = self.palette();
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, 0, palette.chrome);
        painter.line_segment(
            [
                pos2(rect.left() + 1.0, rect.top() + 0.5),
                pos2(rect.right() - 1.0, rect.top() + 0.5),
            ],
            Stroke::new(1.0, palette.border),
        );
        let header_height = 32.0;
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), header_height));
        paint_icon(
            &painter,
            Rect::from_center_size(
                pos2(header.left() + 19.0, header.center().y),
                Vec2::splat(14.0),
            ),
            Icon::Terminal,
            IconStyle::new(palette.accent).stroke(1.4),
        );
        let title = if self.task.label.is_empty() {
            "Output"
        } else {
            self.task.label.as_str()
        };
        let title_galley = painter.layout_no_wrap(title.to_owned(), medium(11.5), palette.text);
        painter.galley(
            pos2(
                header.left() + 34.0,
                header.center().y - title_galley.size().y / 2.0,
            ),
            title_galley.clone(),
            Color32::PLACEHOLDER,
        );
        let status_x = header.left() + 34.0 + title_galley.size().x + 12.0;
        self.paint_task_status(&painter, status_x, header.center().y, palette);

        // Toolbar buttons on the right.
        let mut right = header.right() - 10.0;
        let close_rect =
            Rect::from_center_size(pos2(right - 12.0, header.center().y), vec2(24.0, 24.0));
        right -= 28.0;
        let clear_rect =
            Rect::from_center_size(pos2(right - 12.0, header.center().y), vec2(24.0, 24.0));
        right -= 28.0;
        let mut close = false;
        let mut clear = false;
        let mut stop = false;
        if widgets::icon_button(
            ui,
            "output-close",
            close_rect,
            Icon::Close,
            false,
            Some("Close output"),
            palette,
        )
        .clicked()
        {
            close = true;
        }
        if widgets::icon_button(
            ui,
            "output-clear",
            clear_rect,
            Icon::Trash,
            false,
            Some("Clear output"),
            palette,
        )
        .clicked()
        {
            clear = true;
        }
        if self.task.is_running() {
            let stop_rect =
                Rect::from_center_size(pos2(right - 12.0, header.center().y), vec2(24.0, 24.0));
            if widgets::icon_button(
                ui,
                "output-stop",
                stop_rect,
                Icon::Square,
                false,
                Some("Stop task (Shift+F5)"),
                palette,
            )
            .clicked()
            {
                stop = true;
            }
        }

        let lines_rect = Rect::from_min_max(
            pos2(rect.left() + 1.0, header.bottom()),
            pos2(rect.right() - 1.0, rect.bottom()),
        );

        if self.task.lines.is_empty() {
            let message_owned;
            let (message, color) = match &self.task.status {
                OutputStatus::Error(error) => {
                    message_owned = error.clone();
                    (message_owned.as_str(), palette.rose)
                }
                _ => (
                    "Press F5 or the play button to run a task. Output streams here.",
                    palette.text_faint,
                ),
            };
            let galley = painter.layout(
                message.to_owned(),
                sans(11.5),
                color,
                (lines_rect.width() - 40.0).max(80.0),
            );
            painter.galley(
                pos2(lines_rect.left() + 18.0, lines_rect.top() + 12.0),
                galley,
                Color32::PLACEHOLDER,
            );
        } else {
            let lines = &self.task.lines;
            let font = mono(10.5);
            let char_width = ui
                .ctx()
                .fonts_mut(|fonts| fonts.glyph_width(&font, 'M'))
                .max(1.0);
            let max_columns = lines
                .iter()
                .map(|line| line.text().chars().count())
                .max()
                .unwrap_or(1)
                .max(1);
            let content_width = (max_columns as f32 * char_width + 32.0).max(lines_rect.width());
            let content_height =
                (lines.len() as f32 * OUTPUT_ROW_HEIGHT + 12.0).max(lines_rect.height());
            ui.scope_builder(UiBuilder::new().max_rect(lines_rect), |ui| {
                ScrollArea::both()
                    .id_salt("snow-output-scroll")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
                    .stick_to_bottom(true)
                    .show_viewport(ui, |ui, viewport| {
                        let origin = ui.max_rect().min;
                        let content_rect =
                            Rect::from_min_size(origin, vec2(content_width, content_height));
                        ui.expand_to_include_rect(content_rect);
                        let clip = lines_rect.intersect(ui.clip_rect());
                        let painter = ui.painter().with_clip_rect(clip);
                        let first = ((viewport.min.y / OUTPUT_ROW_HEIGHT).floor().max(0.0)
                            as usize)
                            .min(lines.len().saturating_sub(1));
                        let last = (((viewport.max.y / OUTPUT_ROW_HEIGHT).ceil() as usize) + 1)
                            .min(lines.len());
                        for (index, line) in lines.iter().enumerate().skip(first).take(last - first)
                        {
                            let color = match line {
                                OutputLine::Command(_) => palette.accent,
                                OutputLine::Stdout(_) => palette.text,
                                OutputLine::Stderr(_) => palette.rose,
                            };
                            let text = match line {
                                OutputLine::Command(text) => text.clone(),
                                OutputLine::Stdout(text) | OutputLine::Stderr(text) => text.clone(),
                            };
                            let galley = painter.layout_no_wrap(text, font.clone(), color);
                            painter.galley(
                                pos2(
                                    origin.x + 14.0,
                                    origin.y + index as f32 * OUTPUT_ROW_HEIGHT + 2.0,
                                ),
                                galley,
                                Color32::PLACEHOLDER,
                            );
                        }
                    });
            });
        }

        if stop {
            self.task.stop();
        }
        if clear {
            self.task.clear();
        }
        if close {
            self.task.visible = false;
        }
    }

    fn paint_task_status(&self, painter: &egui::Painter, x: f32, center_y: f32, palette: &Palette) {
        let (color, text, icon) = match &self.task.status {
            OutputStatus::Idle => return,
            OutputStatus::Running => (palette.accent, "running".to_owned(), None),
            OutputStatus::Succeeded => (palette.green, "done".to_owned(), Some(Icon::Check)),
            OutputStatus::Failed(Some(code)) => (
                palette.rose,
                format!("failed · exit {code}"),
                Some(Icon::Alert),
            ),
            OutputStatus::Failed(None) => (palette.rose, "failed".to_owned(), Some(Icon::Alert)),
            OutputStatus::Stopped => (palette.amber, "stopped".to_owned(), Some(Icon::Square)),
            OutputStatus::Error(_) => (palette.rose, "could not run".to_owned(), Some(Icon::Alert)),
        };
        let mut text_x = x;
        if let Some(icon) = icon {
            paint_icon(
                painter,
                Rect::from_center_size(pos2(text_x + 6.0, center_y), Vec2::splat(12.0)),
                icon,
                IconStyle::new(color).stroke(1.4),
            );
            text_x += 16.0;
        } else {
            painter.circle_filled(pos2(text_x + 3.0, center_y), 3.0, color);
            text_x += 12.0;
        }
        painter.text(
            pos2(text_x, center_y),
            Align2::LEFT_CENTER,
            text,
            sans(10.0),
            color,
        );
    }
}
