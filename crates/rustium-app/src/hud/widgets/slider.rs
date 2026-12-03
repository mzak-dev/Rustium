//! The DS Slider: a thin track filled up to a round thumb, with the value shown beside it.

use std::ops::RangeInclusive;

use egui::{FontId, Response, Sense, Ui, pos2, vec2};

use crate::theme;

const TRACK: f32 = 4.0;
const THUMB: f32 = 7.0;

/// Position of `value` along the track, 0..=1.
pub(crate) fn fraction(value: f32, range: &RangeInclusive<f32>) -> f32 {
    let span = range.end() - range.start();
    if span <= 0.0 {
        0.0
    } else {
        ((value - range.start()) / span).clamp(0.0, 1.0)
    }
}

/// The value at `fraction` along the track, snapped to `step` when it is positive.
pub(crate) fn value_at(fraction: f32, range: &RangeInclusive<f32>, step: f32) -> f32 {
    let raw = range.start() + fraction.clamp(0.0, 1.0) * (range.end() - range.start());
    if step > 0.0 {
        ((raw / step).round() * step).clamp(*range.start(), *range.end())
    } else {
        raw
    }
}

/// Draws the slider `width` wide and the formatted value after it; the response reports `changed()`.
pub(crate) fn slider(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    width: f32,
    suffix: &str,
) -> Response {
    ui.horizontal(|ui| {
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
        if (response.dragged() || response.clicked())
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let inner = (rect.width() - 2.0 * THUMB).max(1.0);
            let next = value_at((pointer.x - rect.left() - THUMB) / inner, &range, step);
            if next.to_bits() != value.to_bits() {
                *value = next;
                response.mark_changed();
            }
        }
        let t = fraction(*value, &range);
        let x = rect.left() + THUMB + t * (rect.width() - 2.0 * THUMB);
        let y = rect.center().y;
        let track = egui::Rect::from_min_max(pos2(rect.left(), y - TRACK / 2.0), pos2(rect.right(), y + TRACK / 2.0));
        ui.painter().rect_filled(track, TRACK / 2.0, theme::divider());
        let filled = egui::Rect::from_min_max(track.min, pos2(x, track.max.y));
        ui.painter().rect_filled(filled, TRACK / 2.0, theme::accent_color());
        let hot = response.hovered() || response.dragged();
        ui.painter()
            .circle_filled(pos2(x, y), if hot { THUMB } else { THUMB - 1.0 }, theme::text_strong());
        ui.label(
            egui::RichText::new(format!("{:.0}{suffix}", *value))
                .font(FontId::monospace(11.0))
                .color(theme::soft()),
        );
        response
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_between_value_and_fraction() {
        let range = 0.0..=360.0;
        assert_eq!(fraction(90.0, &range), 0.25);
        assert_eq!(value_at(0.25, &range, 0.0), 90.0);
        assert_eq!(value_at(0.26, &range, 5.0), 95.0);
        assert_eq!(value_at(2.0, &range, 1.0), 360.0);
    }
}
