//! The DS `ColorField`: a swatch that opens the colour picker next to an editable `#RRGGBB` text.

use egui::Ui;

/// `#RRGGBB` or `RRGGBB` as bytes.
pub(crate) fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let [_, r, g, b] = value.to_be_bytes();
    Some([r, g, b])
}

/// The colour as `#RRGGBB`.
pub(crate) fn to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Draws the field; returns true when `rgb` changed.
pub(crate) fn color_field(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, rgb: &mut [u8; 3]) -> bool {
    let mut changed = false;
    let shown = to_hex(*rgb);
    if let Some(text) = super::text_field(ui, egui::IdSalt::new(salt), &shown, true, None, 84.0)
        && let Some(parsed) = parse_hex(&text)
    {
        *rgb = parsed;
        changed = true;
    }
    changed |= ui.color_edit_button_srgb(rgb).changed();
    changed
}

/// A row of preset colours; clicking one sets `rgb`. Returns true when `rgb` changed.
#[allow(
    clippy::allow_attributes,
    dead_code,
    reason = "for the colour pickers that are yet to come"
)]
pub(crate) fn swatches(ui: &mut Ui, colours: &[[u8; 3]], rgb: &mut [u8; 3]) -> bool {
    use egui::{Sense, Stroke, StrokeKind, vec2};
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for colour in colours {
            // 24 px is the smallest comfortable target.
            let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
            ui.painter().rect_filled(rect, 4, crate::theme::user_colour(*colour));
            if *colour == *rgb || response.hovered() {
                ui.painter().rect_stroke(
                    rect,
                    4,
                    Stroke::new(2.0, crate::theme::text_strong()),
                    StrokeKind::Inside,
                );
            }
            if response.on_hover_text(to_hex(*colour)).clicked() && *rgb != *colour {
                *rgb = *colour;
                changed = true;
            }
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::{parse_hex, swatches, to_hex};

    #[test]
    fn swatches_draw_without_changing_the_colour() {
        let ctx = egui::Context::default();
        let mut rgb = [1, 2, 3];
        let mut changed = true;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            changed = swatches(ui, &[[1, 2, 3], [9, 9, 9]], &mut rgb);
        });
        output.textures_delta.clear();
        assert!(!changed);
        assert_eq!(rgb, [1, 2, 3]);
    }

    #[test]
    fn hex_round_trips() {
        let colour = [0x1a, 0xc0, 0xff];
        assert_eq!(to_hex(colour), "#1AC0FF");
        assert_eq!(parse_hex("#1AC0FF"), Some(colour));
        assert_eq!(parse_hex("  1ac0ff "), Some(colour));
    }

    #[test]
    fn bad_hex_is_rejected() {
        for text in ["", "#12345", "#1234567", "#12345g", "+12345"] {
            assert_eq!(parse_hex(text), None, "{text}");
        }
    }
}
