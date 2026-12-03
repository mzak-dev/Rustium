//! Small read-only pieces of the DS: Kbd, `HudChip` and Progress.

use egui::{Align2, FontId, Response, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::theme;

/// A key cap such as `Ctrl` or `K`.
pub(crate) fn kbd(ui: &mut Ui, key: &str) -> Response {
    let font = FontId::monospace(10.5);
    let galley = ui.painter().layout_no_wrap(key.to_owned(), font, theme::soft());
    let size = vec2((galley.size().x + 10.0).max(18.0), 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        theme::metrics::RADIUS_BADGE,
        theme::field(),
        Stroke::new(1.0, theme::border()),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, theme::soft());
    response
}

/// A pill on the viewport (frame size, camera name, sample count).
pub(crate) fn hud_chip(ui: &mut Ui, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::monospace(11.0), theme::text());
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter().rect(
        rect,
        rect.height() / 2.0,
        theme::overlay(),
        Stroke::new(1.0, theme::border_overlay()),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, theme::text());
    response
}

/// A thin progress line; `fraction` is clamped to 0..=1.
pub(crate) fn progress(ui: &mut Ui, fraction: f32, label: Option<&str>) -> Response {
    let height = if label.is_some() { 16.0 } else { 3.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let bar = egui::Rect::from_min_size(rect.left_bottom() - vec2(0.0, 3.0), vec2(rect.width(), 3.0));
    ui.painter().rect_filled(bar, 1.5, theme::divider());
    let mut filled = bar;
    filled.set_width(bar.width() * fraction.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, 1.5, theme::accent_color());
    if let Some(label) = label {
        ui.painter().text(
            rect.left_top(),
            Align2::LEFT_TOP,
            label,
            FontId::monospace(10.5),
            theme::muted(),
        );
    }
    response
}
