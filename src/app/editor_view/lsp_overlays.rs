//! Floating LSP surfaces for the editor: the completion list and the hover
//! card, plus the popup navigation keys consumed before editor input.
//!
//! The controller in `app::lsp` owns popup state and request lifecycle; this
//! module only renders the cards, turns clicks/hover into selection updates and
//! accepts, and consumes the plain keys that belong to an open completion list
//! (arrows, PageUp/PageDown, Enter/Tab, Escape) so the editor does not act on
//! them. Cards are painted in `Order::Middle`, above the editor and the find
//! widget but below dialogs, the palette, context menus and diff overlays
//! (`Order::Foreground`).
//!
//! Position/window math and the kind-badge table are pure helpers so they can
//! be unit-tested without an egui frame; hover prose layout lives in
//! `super::hover_markdown`.

use eframe::egui::{
    self, Color32, Context, CornerRadius, CursorIcon, Id, Key, Modifiers, Order, Pos2, Rect, Sense,
    Stroke, StrokeKind, Vec2, pos2, vec2,
};

use crate::app::SnowApp;
use crate::app::lsp::{COMPLETION_VISIBLE_ROWS, CompletionPopup, HoverPopup};
use crate::app::widgets;
use crate::ui::theme::{Palette, medium, mono, sans, with_alpha};

use super::hover_markdown::{
    HOVER_MAX_HEIGHT, HOVER_PAD_X, HOVER_PAD_Y, HOVER_WIDTH, build_hover_layout,
};

/// Preferred completion card width before clamping to the viewport.
const COMPLETION_WIDTH: f32 = 460.0;
const COMPLETION_ROW_HEIGHT: f32 = 28.0;
const COMPLETION_PAD_Y: f32 = 6.0;
const COMPLETION_FOOTER_HEIGHT: f32 = 26.0;
const COMPLETION_EMPTY_ROW_HEIGHT: f32 = 36.0;
/// Outer margin kept between a card and the viewport edges.
const CARD_MARGIN: f32 = 8.0;
/// Gap between the caret row and the completion card when placed below it.
const COMPLETION_GAP: f32 = 4.0;
/// Hover card offset from the pointer/caret anchor.
const HOVER_OFFSET_X: f32 = 16.0;
const HOVER_OFFSET_Y: f32 = 18.0;
/// Kind-badge column width inside a completion row.
const COMPLETION_BADGE_COLUMN: f32 = 56.0;
/// Widest the muted detail column may grow before truncating.
const COMPLETION_DETAIL_MAX_WIDTH: f32 = 180.0;
const COMPLETION_HINT: &str = "↑↓ navigate · Enter/Tab accept · Esc dismiss";

/// What the hover/completion overlay painting wants applied to popup state.
enum CompletionOutcome {
    None,
    /// Pointer hovered a row: select it but keep the card open.
    Select(usize),
    /// A row was clicked: select and accept it.
    Accept(usize),
}

// -------------------------------------------------------------------------
// Popup keys
// -------------------------------------------------------------------------

impl SnowApp {
    /// Consume plain keys that belong to an open completion list or hover card.
    ///
    /// Called once per frame before `handle_shortcuts` and before the editor
    /// renders. Consuming removes the key event, so neither `handle_shortcuts`
    /// nor the editor's own key handler reacts to it. Only unmodified keys are
    /// consumed: shortcuts such as Ctrl+Space (completion) and Ctrl+S stay with
    /// the command layer.
    pub(in crate::app) fn handle_lsp_popup_keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some()
            || self.palette_overlay.is_some()
            || self.context_menu.is_some()
            || self.diff_view.is_some()
        {
            return;
        }
        let Some(active_id) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.id)
        else {
            return;
        };
        let completion_matches = self
            .lsp
            .completion
            .as_ref()
            .is_some_and(|popup| popup.tab_id == active_id);
        if completion_matches {
            self.handle_completion_popup_keys(ctx);
            return;
        }
        let hover_matches = self
            .lsp
            .hover
            .as_ref()
            .is_some_and(|popup| popup.tab_id == active_id);
        if hover_matches && consume_plain_key(ctx, Key::Escape) {
            self.lsp.hover = None;
        }
    }

    fn handle_completion_popup_keys(&mut self, ctx: &egui::Context) {
        let Some(total) = self.lsp.completion.as_ref().map(|popup| popup.items.len()) else {
            return;
        };
        let rows = COMPLETION_VISIBLE_ROWS.max(1);
        // Escape dismisses the card and is consumed so it does not also collapse
        // the editor's selection.
        if consume_plain_key(ctx, Key::Escape) {
            self.lsp.completion = None;
            return;
        }
        // While a refresh is in flight with no items yet, leave Enter/Tab and
        // arrows to the editor: there is nothing to accept or navigate.
        if total == 0 {
            return;
        }
        let mut selected = self
            .lsp
            .completion
            .as_ref()
            .map_or(0, |popup| popup.selected);
        let mut moved = false;
        if consume_plain_key(ctx, Key::ArrowDown) {
            selected = move_completion_selection(selected, 1, total);
            moved = true;
        }
        if consume_plain_key(ctx, Key::ArrowUp) {
            selected = move_completion_selection(selected, -1, total);
            moved = true;
        }
        if consume_plain_key(ctx, Key::PageDown) {
            selected = page_completion_selection(selected, rows as isize, total);
            moved = true;
        }
        if consume_plain_key(ctx, Key::PageUp) {
            selected = page_completion_selection(selected, -(rows as isize), total);
            moved = true;
        }
        if moved && let Some(popup) = self.lsp.completion.as_mut() {
            popup.selected = selected;
        }
        let accept = consume_plain_key(ctx, Key::Enter) || consume_plain_key(ctx, Key::Tab);
        if accept {
            self.lsp_accept_completion();
        }
    }

    /// Paint the completion and hover cards for the active tab, if any.
    ///
    /// Called after the editor and find overlay, before dialogs and the
    /// palette. The controller dismisses popups while those overlays are open;
    /// the guard here keeps a same-frame popup from painting over them.
    pub(in crate::app) fn show_lsp_overlays(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some()
            || self.palette_overlay.is_some()
            || self.context_menu.is_some()
            || self.diff_view.is_some()
        {
            return;
        }
        let Some(active_id) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.id)
        else {
            return;
        };
        let palette = self.palette();
        let screen = ctx.content_rect();
        let caret_rect = self.lsp.caret_rect;
        let editor_rect = self.editor_rect;

        // The hover popup is taken out while it is rendered so the card rect can
        // be stored back on it without aliasing `self`; the controller reads
        // that rect next frame to keep a mouse hover open while the pointer is
        // over the card.
        if let Some(mut popup) = self.lsp.hover.take() {
            if popup.tab_id == active_id {
                popup.popup_rect = show_hover_card(ctx, &popup, palette, screen);
            }
            self.lsp.hover = Some(popup);
        }

        if let Some(mut popup) = self.lsp.completion.take() {
            let mut accept = false;
            if popup.tab_id == active_id {
                let outcome =
                    show_completion_card(ctx, &popup, caret_rect, editor_rect, palette, screen);
                match outcome {
                    CompletionOutcome::None => {}
                    CompletionOutcome::Select(index) => popup.selected = index,
                    CompletionOutcome::Accept(index) => {
                        popup.selected = index;
                        accept = true;
                    }
                }
                self.lsp.completion = Some(popup);
                if accept {
                    self.lsp_accept_completion();
                }
            } else {
                self.lsp.completion = Some(popup);
            }
        }
    }
}

// -------------------------------------------------------------------------
// Pure helpers (unit-tested in `super::tests`)
// -------------------------------------------------------------------------

/// Consume one unmodified key press and report whether it was present.
///
/// `InputState::consume_key(Modifiers::NONE, ..)` matches logically, so it also
/// swallows Shift+Arrow (selection extension) and Alt+Arrow (line moves) —
/// egui ignores Shift/Alt unless the pattern demands them. Matching modifiers
/// exactly keeps modified chords flowing to the shortcut and editor handlers,
/// as required for popup navigation.
pub(super) fn consume_plain_key(ctx: &Context, key: Key) -> bool {
    let mut consumed = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let plain = matches!(
                event,
                egui::Event::Key {
                    key: event_key,
                    pressed: true,
                    modifiers,
                    ..
                } if *event_key == key && modifiers.matches_exact(Modifiers::NONE)
            );
            consumed |= plain;
            !plain
        });
    });
    consumed
}

/// Visible window `(start, end)` into a completion list so `selected` stays on
/// screen in a window of at most `visible_rows` rows. The window is centred on
/// the selection when possible and clamped to the list ends.
pub(super) fn completion_window(
    total: usize,
    selected: usize,
    visible_rows: usize,
) -> (usize, usize) {
    if total == 0 || visible_rows == 0 {
        return (0, 0);
    }
    let rows = visible_rows.min(total);
    if total <= rows {
        return (0, total);
    }
    let selected = selected.min(total - 1);
    let half = rows / 2;
    let start = selected.saturating_sub(half).min(total - rows);
    (start, start + rows)
}

/// Move a completion selection by `delta`, wrapping around the list.
pub(super) fn move_completion_selection(current: usize, delta: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let current = current.min(total - 1) as isize;
    (current + delta).rem_euclid(total as isize) as usize
}

/// Move a completion selection by a page, clamped to the list ends.
pub(super) fn page_completion_selection(current: usize, delta: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let current = current.min(total - 1) as isize;
    (current + delta).clamp(0, total as isize - 1) as usize
}

/// Whether the hover card has anything to paint.
///
/// A mouse-dwell hover may be opened while the server is still loading the
/// project; a bare "Loading hover…" card under the pointer is more distracting
/// than helpful, so only a persistent (keyboard) hover or one with attached
/// diagnostics is shown while pending. Once any content has arrived the card
/// always paints.
pub(super) fn hover_card_should_show(
    pending: bool,
    has_hover_content: bool,
    has_diagnostics: bool,
    persistent: bool,
) -> bool {
    if has_hover_content || has_diagnostics {
        return true;
    }
    // Nothing but the loader: only keyboard hovers show it while waiting.
    pending && persistent
}

/// Whether the pending "Loading hover…" row belongs in the card. It is shown
/// for keyboard hovers; mouse hovers wait for content or diagnostics.
pub(super) fn hover_shows_loading(pending: bool, persistent: bool) -> bool {
    pending && persistent
}

/// Short badge for an LSP `CompletionItemKind` (1..=25); unknown or absent
/// kinds fall back to a neutral `sym`.
pub(super) fn completion_kind_label(kind: Option<u32>) -> &'static str {
    match kind {
        Some(1) => "txt",
        Some(2) => "meth",
        Some(3) => "fn",
        Some(4) => "ctor",
        Some(5) => "fld",
        Some(6) => "var",
        Some(7) => "cls",
        Some(8) => "iface",
        Some(9) => "mod",
        Some(10) => "prop",
        Some(11) => "unit",
        Some(12) => "val",
        Some(13) => "enum",
        Some(14) => "kw",
        Some(15) => "snip",
        Some(16) => "color",
        Some(17) => "file",
        Some(18) => "ref",
        Some(19) => "dir",
        Some(20) => "mem",
        Some(21) => "const",
        Some(22) => "struct",
        Some(23) => "evt",
        Some(24) => "op",
        Some(25) => "tparam",
        _ => "sym",
    }
}

/// Theme colour for a completion kind badge, grouped by syntax role so types,
/// callables, values and keywords read differently at a glance.
pub(super) fn completion_kind_color(palette: &Palette, kind: Option<u32>) -> Color32 {
    match kind {
        Some(2..=4) => palette.syn_function,
        Some(7 | 8 | 13 | 22 | 25) => palette.syn_type,
        Some(5 | 6 | 10 | 12 | 20) => palette.syn_property,
        Some(21) => palette.syn_constant,
        Some(14 | 15) => palette.syn_keyword,
        _ => palette.text_muted,
    }
}

/// Place the completion card relative to the caret row: below it with a small
/// gap, flipped above when it would overflow the bottom, and clamped to the
/// viewport horizontally and vertically. The card width is clamped to the
/// viewport so it never crosses the screen edges.
pub(super) fn completion_card_rect(anchor: Rect, card_size: Vec2, screen: Rect) -> Rect {
    let width = card_size
        .x
        .min((screen.width() - CARD_MARGIN * 2.0).max(120.0));
    let height = card_size
        .y
        .min((screen.height() - CARD_MARGIN * 2.0).max(80.0));
    let min_x = screen.left() + CARD_MARGIN;
    let max_x = (screen.right() - CARD_MARGIN - width).max(min_x);
    let x = anchor.left().clamp(min_x, max_x);
    let min_y = screen.top() + CARD_MARGIN;
    let max_y = (screen.bottom() - CARD_MARGIN - height).max(min_y);
    let mut y = anchor.bottom() + COMPLETION_GAP;
    if y > max_y {
        y = anchor.top() - COMPLETION_GAP - height;
    }
    let y = y.clamp(min_y, max_y);
    Rect::from_min_size(pos2(x, y), vec2(width, height))
}

/// Place the hover card offset `(+16, +18)` from the pointer/caret anchor,
/// flipping to the left/above near the screen edges and staying inside the
/// viewport margins.
pub(super) fn hover_card_rect(anchor: Pos2, card_size: Vec2, screen: Rect) -> Rect {
    let min_x = screen.left() + CARD_MARGIN;
    let max_x = (screen.right() - CARD_MARGIN - card_size.x).max(min_x);
    let mut x = anchor.x + HOVER_OFFSET_X;
    // Flip only when the preferred side would leave the viewport; sliding the
    // card back by the margin keeps it nearer the anchor than a full flip.
    if anchor.x + HOVER_OFFSET_X + card_size.x > screen.right() {
        x = anchor.x - HOVER_OFFSET_X - card_size.x;
    }
    let x = x.clamp(min_x, max_x);
    let min_y = screen.top() + CARD_MARGIN;
    let max_y = (screen.bottom() - CARD_MARGIN - card_size.y).max(min_y);
    let mut y = anchor.y + HOVER_OFFSET_Y;
    if anchor.y + HOVER_OFFSET_Y + card_size.y > screen.bottom() {
        y = anchor.y - HOVER_OFFSET_Y - card_size.y;
    }
    let y = y.clamp(min_y, max_y);
    Rect::from_min_size(pos2(x, y), card_size)
}

/// Anchor rectangle for the completion card: the caret rect recorded by the
/// render pass, or an inset point near the editor's top-left as a fallback.
fn completion_anchor(caret_rect: Option<Rect>, editor_rect: Rect, screen: Rect) -> Rect {
    match caret_rect {
        Some(rect) => rect,
        None => {
            let base = if editor_rect.is_positive() {
                editor_rect
            } else {
                screen
            };
            Rect::from_min_size(pos2(base.left() + 24.0, base.top() + 24.0), Vec2::ZERO)
        }
    }
}

// -------------------------------------------------------------------------
// Completion card
// -------------------------------------------------------------------------

fn show_completion_card(
    ctx: &Context,
    popup: &CompletionPopup,
    caret_rect: Option<Rect>,
    editor_rect: Rect,
    palette: &Palette,
    screen: Rect,
) -> CompletionOutcome {
    let width = COMPLETION_WIDTH.min((screen.width() - CARD_MARGIN * 2.0).max(240.0));
    let rows = COMPLETION_VISIBLE_ROWS.max(1);
    let total = popup.items.len();
    let selected = if total == 0 {
        0
    } else {
        popup.selected.min(total - 1)
    };
    let (start, end) = completion_window(total, selected, rows);
    let visible = end - start;
    let list_height = if total == 0 {
        COMPLETION_EMPTY_ROW_HEIGHT
    } else {
        visible as f32 * COMPLETION_ROW_HEIGHT
    };
    let height = COMPLETION_PAD_Y + list_height + COMPLETION_FOOTER_HEIGHT;
    let anchor = completion_anchor(caret_rect, editor_rect, screen);
    let card = completion_card_rect(anchor, vec2(width, height), screen);
    let inner_left = card.left() + 6.0;
    let inner_width = card.width() - 12.0;
    let list_top = card.top() + COMPLETION_PAD_Y;
    let footer_top = list_top + list_height;
    // Hover only changes the selection while the pointer is actually moving,
    // so a stationary pointer does not fight keyboard navigation.
    let pointer_moved = ctx.input(|input| input.pointer.delta() != Vec2::ZERO);
    let mut outcome = CompletionOutcome::None;
    let mut hover_selection: Option<usize> = None;

    egui::Area::new(Id::new("snow-completion-card"))
        .order(Order::Middle)
        .fixed_pos(card.min)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let _ = ui.allocate_rect(card, Sense::hover());
            // Swallow clicks on the card background, padding and footer so they
            // never fall through to the editor text underneath.
            let _ = ui.interact(
                card,
                Id::new(("snow-completion-card-bg", popup.token)),
                Sense::click(),
            );
            widgets::paint_shadow(ui, card, 10, palette);
            widgets::paint_surface(ui, card, 10, palette.overlay, palette.border_strong);
            let painter = ui.painter().with_clip_rect(card.shrink(1.0));

            if total == 0 {
                let (text, color) = if popup.pending {
                    ("Loading suggestions…", palette.text_muted)
                } else {
                    ("No suggestions", palette.text_faint)
                };
                let galley = painter.layout_no_wrap(text.to_owned(), sans(12.0), color);
                painter.galley(
                    pos2(
                        inner_left + 10.0,
                        list_top + (list_height - galley.size().y) / 2.0,
                    ),
                    galley,
                    Color32::PLACEHOLDER,
                );
            } else {
                for index in start..end {
                    let Some(item) = popup.items.get(index) else {
                        continue;
                    };
                    let row_offset = index - start;
                    let row_top = list_top + row_offset as f32 * COMPLETION_ROW_HEIGHT;
                    let row_rect = Rect::from_min_size(
                        pos2(inner_left, row_top),
                        vec2(inner_width, COMPLETION_ROW_HEIGHT),
                    );
                    let row_bg = row_rect.shrink2(vec2(0.0, 1.0));
                    let response = ui
                        .interact(
                            row_rect,
                            Id::new(("snow-completion-row", popup.token, index)),
                            Sense::click(),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand);
                    let hovered = response.hovered();
                    let is_selected = index == selected;
                    if is_selected {
                        painter.rect_filled(row_bg, CornerRadius::same(6), palette.raised);
                        painter.rect_stroke(
                            row_bg,
                            CornerRadius::same(6),
                            Stroke::new(1.0, with_alpha(palette.accent, 0.42)),
                            StrokeKind::Inside,
                        );
                        let bar = Rect::from_min_size(
                            pos2(row_bg.left() + 2.0, row_bg.center().y - 7.0),
                            vec2(2.5, 14.0),
                        );
                        painter.rect_filled(bar, CornerRadius::same(1), palette.accent);
                    } else if hovered {
                        painter.rect_filled(row_bg, CornerRadius::same(6), palette.hover);
                    }

                    // Kind badge in a fixed column, then label and muted detail.
                    let badge = completion_kind_label(item.kind);
                    let badge_color = completion_kind_color(palette, item.kind);
                    let badge_galley =
                        painter.layout_no_wrap(badge.to_owned(), mono(9.0), badge_color);
                    painter.galley(
                        pos2(
                            row_bg.left() + 10.0,
                            row_bg.center().y - badge_galley.size().y / 2.0,
                        ),
                        badge_galley,
                        Color32::PLACEHOLDER,
                    );
                    let label_x = row_bg.left() + COMPLETION_BADGE_COLUMN;
                    let detail = item
                        .detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|detail| !detail.is_empty());
                    let detail_galley = detail.map(|detail| {
                        widgets::truncated_galley(
                            ctx,
                            detail,
                            mono(10.0),
                            palette.text_faint,
                            COMPLETION_DETAIL_MAX_WIDTH,
                        )
                    });
                    let detail_width = detail_galley.as_ref().map_or(0.0, |galley| galley.size().x);
                    let label_right = if detail_galley.is_some() {
                        row_bg.right() - 10.0 - detail_width - 10.0
                    } else {
                        row_bg.right() - 10.0
                    };
                    let label_max = (label_right - label_x).max(40.0);
                    let label_galley = widgets::truncated_galley(
                        ctx,
                        &item.label,
                        medium(12.5),
                        palette.text,
                        label_max,
                    );
                    painter.galley(
                        pos2(label_x, row_bg.center().y - label_galley.size().y / 2.0),
                        label_galley,
                        Color32::PLACEHOLDER,
                    );
                    if let Some(detail_galley) = detail_galley {
                        let detail_x = row_bg.right() - 10.0 - detail_galley.size().x;
                        painter.galley(
                            pos2(detail_x, row_bg.center().y - detail_galley.size().y / 2.0),
                            detail_galley,
                            Color32::PLACEHOLDER,
                        );
                    }
                    if hovered && pointer_moved {
                        hover_selection = Some(index);
                    }
                    if response.clicked() {
                        outcome = CompletionOutcome::Accept(index);
                    }
                }

                // Thin scroll indicator when more items exist than the window
                // shows; the footer also reports "start–end of total".
                if total > visible {
                    let track = Rect::from_min_max(
                        pos2(card.right() - 7.0, list_top + 3.0),
                        pos2(card.right() - 4.0, list_top + list_height - 3.0),
                    );
                    painter.rect_filled(
                        track,
                        CornerRadius::same(2),
                        with_alpha(palette.border_strong, 0.35),
                    );
                    let track_height = track.height();
                    let thumb_height =
                        (track_height * visible as f32 / total as f32).clamp(18.0, track_height);
                    let max_start = (total - visible) as f32;
                    let ratio = if max_start > 0.0 {
                        start as f32 / max_start
                    } else {
                        0.0
                    };
                    let thumb_top = track.top() + (track_height - thumb_height) * ratio;
                    let thumb = Rect::from_min_size(
                        pos2(track.left(), thumb_top),
                        vec2(track.width(), thumb_height),
                    );
                    painter.rect_filled(
                        thumb,
                        CornerRadius::same(2),
                        with_alpha(palette.accent, 0.75),
                    );
                }
            }

            // Footer: window position when windowed, key hints on the right.
            let footer_line_y = footer_top + 0.5;
            painter.line_segment(
                [
                    pos2(card.left() + 8.0, footer_line_y),
                    pos2(card.right() - 8.0, footer_line_y),
                ],
                Stroke::new(1.0, palette.border),
            );
            let footer_center = footer_top + COMPLETION_FOOTER_HEIGHT / 2.0;
            if total > visible {
                let count = format!("{}–{} of {}", start + 1, end, total);
                let count_galley = painter.layout_no_wrap(count, mono(9.5), palette.text_faint);
                painter.galley(
                    pos2(
                        card.left() + 12.0,
                        footer_center - count_galley.size().y / 2.0,
                    ),
                    count_galley,
                    Color32::PLACEHOLDER,
                );
            }
            let hint_galley =
                painter.layout_no_wrap(COMPLETION_HINT.to_owned(), sans(10.0), palette.text_faint);
            painter.galley(
                pos2(
                    card.right() - 12.0 - hint_galley.size().x,
                    footer_center - hint_galley.size().y / 2.0,
                ),
                hint_galley,
                Color32::PLACEHOLDER,
            );
        });

    match outcome {
        CompletionOutcome::None => match hover_selection {
            Some(index) => CompletionOutcome::Select(index),
            None => CompletionOutcome::None,
        },
        other => other,
    }
}

// -------------------------------------------------------------------------
// Hover card
// -------------------------------------------------------------------------

fn show_hover_card(
    ctx: &Context,
    popup: &HoverPopup,
    palette: &Palette,
    screen: Rect,
) -> Option<Rect> {
    let card_width = HOVER_WIDTH.min((screen.width() - CARD_MARGIN * 2.0).max(220.0));
    let inner_width = (card_width - HOVER_PAD_X * 2.0).max(80.0);
    let has_hover = popup.hover.as_ref().is_some_and(|hover| {
        hover
            .contents
            .iter()
            .any(|content| !content.text.trim().is_empty())
    });
    let has_diagnostics = !popup.diagnostics.is_empty();
    // A mouse-dwell hover can be opened while the server is still loading the
    // project. Do not flash a loading card under the pointer: only the explicit
    // keyboard hover shows the loader. Diagnostics known at the anchor are
    // painted immediately, with or without the loader.
    if !hover_card_should_show(popup.pending, has_hover, has_diagnostics, popup.persistent) {
        return None;
    }
    let show_loading = hover_shows_loading(popup.pending, popup.persistent);
    let layout = build_hover_layout(
        ctx,
        popup.hover.as_ref(),
        &popup.diagnostics,
        show_loading,
        inner_width,
        palette,
    );
    // Nothing to say (no diagnostics, no hover content, not loading): do not
    // paint an empty card and clear the stored rect so the controller can drop
    // the popup.
    if layout.is_empty() {
        return None;
    }
    let max_height = (screen.height() - CARD_MARGIN * 2.0).clamp(120.0, HOVER_MAX_HEIGHT);
    let full_height = layout.height + HOVER_PAD_Y * 2.0;
    let card_height = full_height.min(max_height);
    let card = hover_card_rect(popup.screen_anchor, vec2(card_width, card_height), screen);
    let content_rect = Rect::from_min_size(
        pos2(card.left() + HOVER_PAD_X, card.top() + HOVER_PAD_Y),
        vec2(inner_width, (card.height() - HOVER_PAD_Y * 2.0).max(0.0)),
    );
    let clipped = full_height > card_height + 0.5;

    egui::Area::new(Id::new("snow-hover-card"))
        .order(Order::Middle)
        .fixed_pos(card.min)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let _ = ui.allocate_rect(card, Sense::hover());
            // Clicking the card must not move the caret; the controller treats
            // "pointer inside popup_rect" as staying on the card.
            let _ = ui.interact(
                card,
                Id::new(("snow-hover-card-bg", popup.token)),
                Sense::click(),
            );
            widgets::paint_shadow(ui, card, 10, palette);
            widgets::paint_surface(ui, card, 10, palette.overlay, palette.border_strong);
            let painter = ui.painter().with_clip_rect(content_rect);
            layout.paint(&painter, content_rect.min, inner_width, palette);
            if clipped {
                paint_bottom_fade(ui.painter(), content_rect, palette);
            }
        });
    Some(card)
}

/// Soft fade at the bottom of a clipped hover card, hinting that more content
/// exists below.
fn paint_bottom_fade(painter: &egui::Painter, content_rect: Rect, palette: &Palette) {
    let fade_height = 24.0_f32.min(content_rect.height());
    if fade_height <= 0.0 {
        return;
    }
    let top = content_rect.bottom() - fade_height;
    let bottom = content_rect.bottom();
    let transparent = with_alpha(palette.overlay, 0.0);
    let opaque = palette.overlay;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(pos2(content_rect.left(), top), transparent);
    mesh.colored_vertex(pos2(content_rect.right(), top), transparent);
    mesh.colored_vertex(pos2(content_rect.left(), bottom), opaque);
    mesh.colored_vertex(pos2(content_rect.right(), bottom), opaque);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter
        .with_clip_rect(content_rect)
        .add(egui::Shape::mesh(mesh));
}
