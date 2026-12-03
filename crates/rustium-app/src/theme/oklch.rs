//! OKLCH to sRGB, as Rustium DS writes every colour token.

use egui::Color32;

/// A colour in OKLCH: lightness 0..=1, chroma, hue in degrees, alpha 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Oklch {
    pub(crate) l: f32,
    pub(crate) c: f32,
    pub(crate) h: f32,
    pub(crate) a: f32,
}

impl Oklch {
    pub(crate) const fn new(l: f32, c: f32, h: f32, a: f32) -> Self {
        Self { l, c, h, a }
    }

    /// Clamps lightness and chroma and drops the hue of a colour with (nearly) no chroma, as the DS does.
    pub(crate) fn tidy(self) -> Self {
        let l = self.l.clamp(0.0, 1.0);
        let c = self.c.max(0.0);
        if c < 0.0005 {
            return Self {
                l,
                c: 0.0,
                h: 0.0,
                a: self.a,
            };
        }
        Self {
            l,
            c,
            h: self.h.rem_euclid(360.0),
            a: self.a,
        }
    }

    /// The sRGB colour; what is outside the sRGB gamut is clipped per channel.
    pub(crate) fn to_color32(self) -> Color32 {
        let [r, g, b] = self.to_srgb();
        let byte = |value: f32| super::to_u8(value.clamp(0.0, 1.0) * 255.0);
        let alpha = byte(self.a);
        Color32::from_rgba_unmultiplied(byte(r), byte(g), byte(b), alpha)
    }

    /// Gamma-encoded sRGB, unclamped.
    #[expect(clippy::many_single_char_names, reason = "the letters of the Oklab matrices")]
    pub(crate) fn to_srgb(self) -> [f32; 3] {
        let hue = self.h.to_radians();
        let (a, b) = (self.c * hue.cos(), self.c * hue.sin());
        let l_ = self.l + 0.396_337_78 * a + 0.215_803_76 * b;
        let m_ = self.l - 0.105_561_346 * a - 0.063_854_17 * b;
        let s_ = self.l - 0.089_484_18 * a - 1.291_485_5 * b;
        let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
        let linear = [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ];
        linear.map(encode)
    }
}

fn encode(linear: f32) -> f32 {
    let clamped = linear.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    }
}

/// Parses `oklch(L C H)` or `oklch(L C H / A)`.
#[cfg(test)]
pub(crate) fn parse(text: &str) -> Option<Oklch> {
    let inner = text.trim().strip_prefix("oklch(")?.strip_suffix(')')?;
    let (colour, alpha) = match inner.split_once('/') {
        Some((colour, alpha)) => (colour, alpha.trim().parse().ok()?),
        None => (inner, 1.0),
    };
    let mut parts = colour.split_whitespace().map(str::parse::<f32>);
    let (l, c, h) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
    Some(Oklch::new(l, c, h, alpha))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_and_white_map_to_the_extremes() {
        assert_eq!(Oklch::new(0.0, 0.0, 0.0, 1.0).to_color32(), Color32::BLACK);
        assert_eq!(Oklch::new(1.0, 0.0, 0.0, 1.0).to_color32(), Color32::WHITE);
    }

    #[test]
    fn the_rust_orange_accent_is_the_mockup_orange() {
        // oklch(0.682 0.1719 39.3) is #ee6c3e in the mock-ups.
        let [r, g, b, _] = Oklch::new(0.682, 0.1719, 39.3, 1.0)
            .to_color32()
            .to_srgba_unmultiplied();
        assert!(
            r.abs_diff(0xee) <= 3 && g.abs_diff(0x6c) <= 3 && b.abs_diff(0x3e) <= 3,
            "{r:02x}{g:02x}{b:02x}"
        );
    }

    #[test]
    fn parsing_reads_alpha() {
        assert_eq!(
            parse("oklch(1.000 0.0000 0.0 / 0.14)"),
            Some(Oklch::new(1.0, 0.0, 0.0, 0.14))
        );
        assert_eq!(parse("transparent"), None);
    }

    #[test]
    fn a_colour_without_chroma_loses_its_hue() {
        let tidy = Oklch::new(0.5, 0.0001, 200.0, 1.0).tidy();
        assert_eq!((tidy.c, tidy.h), (0.0, 0.0));
    }
}
