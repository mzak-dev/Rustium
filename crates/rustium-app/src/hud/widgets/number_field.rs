//! The DS `NumberField`: drag anywhere on the field to scrub (4 px per step), click without moving to type. Typed text
//! may be arithmetic (`2+3*2`) and may carry the unit.

use egui::{Color32, FontId, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2};

use super::expression;
use crate::theme;

const PIXELS_PER_STEP: f32 = 4.0;
const HEIGHT: f32 = 28.0;

/// What a [`number_field`] looks like.
#[derive(Clone, Copy)]
pub(crate) struct NumberSpec<'a> {
    pub(crate) step: f64,
    pub(crate) range: (f64, f64),
    pub(crate) decimals: usize,
    pub(crate) unit: &'a str,
    /// A coloured axis letter that doubles as the grip (`Vec3Field`).
    pub(crate) grip: Option<(&'a str, Color32)>,
}

impl Default for NumberSpec<'_> {
    fn default() -> Self {
        Self {
            step: 0.1,
            range: (f64::MIN, f64::MAX),
            decimals: 2,
            unit: "",
            grip: None,
        }
    }
}

/// The value after a drag of `pixels` (positive right), clamped to the range.
pub(crate) fn scrubbed(value: f64, pixels: f32, spec: &NumberSpec<'_>) -> f64 {
    (value + f64::from(pixels / PIXELS_PER_STEP) * spec.step).clamp(spec.range.0, spec.range.1)
}

/// The value typed as `text`: arithmetic with an optional trailing unit, clamped to the range.
pub(crate) fn parsed(text: &str, spec: &NumberSpec<'_>) -> Option<f64> {
    let text = text.trim();
    let text = if spec.unit.is_empty() {
        text
    } else {
        text.strip_suffix(spec.unit).unwrap_or(text)
    };
    expression::evaluate(text).map(|v| v.clamp(spec.range.0, spec.range.1))
}

/// Draws the field; returns true when `value` changed.
pub(crate) fn number_field(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut f64,
    spec: NumberSpec<'_>,
    width: f32,
) -> bool {
    let id = ui.make_persistent_id(egui::Id::unique(salt));
    let editing_id = id.with("editing");
    let editing = ui.data(|d| d.get_temp::<bool>(editing_id)).unwrap_or(false);
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click_and_drag());
    let mut changed = false;

    if editing {
        changed |= edit(ui, id, rect, value, &spec);
    } else {
        if response.dragged() {
            let next = scrubbed(*value, response.drag_delta().x, &spec);
            changed = next.to_bits() != value.to_bits();
            *value = next;
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if response.clicked() {
            ui.data_mut(|d| {
                d.insert_temp(editing_id, true);
                d.insert_temp(id.with("buffer"), format!("{:.*}", spec.decimals, *value));
            });
            ui.memory_mut(|m| m.request_focus(id));
        }
        paint(ui, rect, &response, *value, &spec);
    }
    changed
}

fn edit(ui: &mut Ui, id: Id, rect: Rect, value: &mut f64, spec: &NumberSpec<'_>) -> bool {
    let editing_id = id.with("editing");
    let buffer_id = id.with("buffer");
    let mut text = ui.data(|d| d.get_temp::<String>(buffer_id)).unwrap_or_default();
    let response = ui.put(
        rect,
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .desired_width(rect.width())
            .font(FontId::monospace(12.0)),
    );
    let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let mut changed = false;
    if response.lost_focus() || cancelled {
        if !cancelled && let Some(next) = parsed(&text, spec) {
            changed = next.to_bits() != value.to_bits();
            *value = next;
        }
        ui.data_mut(|d| {
            d.remove_temp::<bool>(editing_id);
            d.remove_temp::<String>(buffer_id);
        });
    } else {
        ui.data_mut(|d| d.insert_temp(buffer_id, text));
    }
    changed
}

fn paint(ui: &Ui, rect: Rect, response: &Response, value: f64, spec: &NumberSpec<'_>) {
    let radius = theme::metrics::RADIUS_CONTROL;
    let border = if response.dragged() {
        theme::accent_color()
    } else {
        theme::field_border()
    };
    ui.painter().rect(
        rect,
        radius,
        theme::field(),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let left = rect.left() + 8.0;
    if let Some((letter, colour)) = spec.grip {
        let galley = ui
            .painter()
            .layout_no_wrap(letter.to_owned(), FontId::monospace(11.0), colour);
        let width = galley.size().x;
        ui.painter().galley(
            egui::pos2(left, rect.center().y - galley.size().y / 2.0),
            galley,
            colour,
        );
        let _ = width;
    }
    let text = format!("{:.*}{}", spec.decimals, value, spec.unit);
    ui.painter().text(
        egui::pos2(rect.right() - 8.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        text,
        FontId::monospace(12.0),
        theme::text(),
    );
}

/// Three number fields whose grips are the axis letters; returns true when any changed.
pub(crate) fn vec3_field(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    value: &mut [f64; 3],
    spec: NumberSpec<'_>,
) -> bool {
    let mut changed = false;
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - gap * 2.0) / 3.0).max(40.0);
    ui.horizontal(|ui| {
        for (axis, (letter, colour)) in [("X", theme::axis_x()), ("Y", theme::axis_y()), ("Z", theme::axis_z())]
            .into_iter()
            .enumerate()
        {
            let spec = NumberSpec {
                grip: Some((letter, colour)),
                ..spec
            };
            changed |= number_field(ui, (salt, axis), &mut value[axis], spec, width);
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_pixels_make_one_step() {
        let spec = NumberSpec {
            step: 0.5,
            range: (0.0, 10.0),
            ..NumberSpec::default()
        };
        assert_eq!(scrubbed(1.0, 8.0, &spec), 2.0);
        assert_eq!(scrubbed(1.0, -400.0, &spec), 0.0);
        assert_eq!(scrubbed(9.0, 400.0, &spec), 10.0);
    }

    #[test]
    fn typed_text_takes_arithmetic_and_unit() {
        let spec = NumberSpec {
            unit: "°",
            range: (0.0, 360.0),
            ..NumberSpec::default()
        };
        assert_eq!(parsed("45°", &spec), Some(45.0));
        assert_eq!(parsed("90+90", &spec), Some(180.0));
        assert_eq!(parsed("999", &spec), Some(360.0));
        assert_eq!(parsed("x", &spec), None);
    }
}
