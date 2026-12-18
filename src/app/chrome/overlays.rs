//! Toast notification overlay. Toasts are transient `SnowApp` state; this
//! module only renders and dismisses them.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Vec2, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use super::super::widgets;
use super::super::{SnowApp, TITLEBAR_HEIGHT, ToastKind};
use crate::ui::icons::{Icon, IconStyle, paint_icon};
use crate::ui::theme::{sans, with_alpha};

impl SnowApp {
    pub(in crate::app) fn show_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.palette();
        let screen = ctx.content_rect();
        let width = 350.0_f32.min(screen.width() - 24.0);
        let mut y = TITLEBAR_HEIGHT + 12.0;
        let mut dismiss: Option<usize> = None;
        for (index, toast) in self.toasts.iter().enumerate() {
            let (color, icon) = match toast.kind {
                ToastKind::Info => (palette.accent, Icon::Info),
                ToastKind::Success => (palette.green, Icon::Check),
                ToastKind::Warning => (palette.amber, Icon::Alert),
                ToastKind::Error => (palette.rose, Icon::Alert),
            };
            let text_width = width - 62.0;
            let galley = ctx.fonts_mut(|fonts| {
                let mut job = LayoutJob::default();
                job.wrap = TextWrapping {
                    max_width: text_width,
                    ..Default::default()
                };
                job.append(
                    &toast.message,
                    0.0,
                    TextFormat::simple(sans(12.0), palette.text),
                );
                fonts.layout_job(job)
            });
            let height = (galley.size().y + 26.0).max(46.0);
            let pos = pos2(screen.right() - width - 14.0, y);
            let toast_rect = Rect::from_min_size(pos, vec2(width, height));
            egui::Area::new(Id::new(("snow-toast", index)))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    widgets::paint_shadow(ui, toast_rect, 10, palette);
                    widgets::paint_surface(
                        ui,
                        toast_rect,
                        10,
                        palette.overlay,
                        with_alpha(color, 0.5),
                    );
                    let painter = ui.painter().with_clip_rect(toast_rect);
                    painter.rect_filled(
                        Rect::from_min_max(
                            toast_rect.min,
                            pos2(toast_rect.left() + 3.0, toast_rect.bottom()),
                        ),
                        CornerRadius::same(2),
                        color,
                    );
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            pos2(toast_rect.left() + 24.0, toast_rect.top() + 23.0),
                            Vec2::splat(16.0),
                        ),
                        icon,
                        IconStyle::new(color).stroke(1.5),
                    );
                    painter.galley(
                        pos2(toast_rect.left() + 42.0, toast_rect.top() + 13.0),
                        galley.clone(),
                        Color32::PLACEHOLDER,
                    );
                    let response = ui.interact(
                        toast_rect,
                        Id::new(("snow-toast-hit", index)),
                        Sense::click(),
                    );
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    if response.clicked() {
                        dismiss = Some(index);
                    }
                    let _ = response.on_hover_text("Dismiss");
                });
            y += height + 8.0;
        }
        if let Some(index) = dismiss
            && index < self.toasts.len()
        {
            self.toasts.remove(index);
        }
    }
}
