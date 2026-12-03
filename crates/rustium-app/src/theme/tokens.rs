//! The colours of one theme, computed from the DS's three inputs: base (hue, chroma), accent and contrast.

use std::ops::Index;

use egui::Color32;
use egui::epaint::Shadow;
use serde::{Deserialize, Serialize};

use super::oklch::Oklch;
use super::tokens_gen::{ACCENT_PRESETS, ShadowKind, Spec, Token, defaults, shadow_spec, spec};

/// The colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum Theme {
    #[default]
    Dark,
    /// True black frame, viewport and fields, for OLED screens.
    Amoled,
    Light,
}

impl Theme {
    pub(crate) const ALL: [Self; 3] = [Self::Amoled, Self::Dark, Self::Light];

    pub(crate) fn message_key(self) -> &'static str {
        match self {
            Self::Dark => "theme-dark",
            Self::Amoled => "theme-amoled",
            Self::Light => "theme-light",
        }
    }
}

/// What the user can change about the colours; `None` keeps the theme's default.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Inputs {
    /// Hue of every grey, in degrees.
    pub(crate) base_hue: Option<f32>,
    /// Chroma of the greys: `0` is neutral grey.
    pub(crate) base_chroma: Option<f32>,
    /// Chroma and hue of the accent; its lightness always stays the theme's.
    pub(crate) accent: Option<(f32, f32)>,
    /// `0..=100`; `50` is the shipped set and `100` is high contrast.
    pub(crate) contrast: Option<f32>,
}

/// Hue and chroma of the theme's greys.
pub(super) fn base_defaults(theme: Theme) -> (f32, f32) {
    let d = defaults(theme);
    (d.base_h, d.base_c)
}

/// The accent presets of Settings (Rust orange, cyan, blue, lime) as `(chroma, hue)`.
pub(crate) fn accent_preset(index: usize) -> (f32, f32) {
    ACCENT_PRESETS[index.min(ACCENT_PRESETS.len() - 1)]
}

/// Every colour token of one theme, ready to draw with.
#[derive(Debug, Clone)]
pub(crate) struct Tokens {
    theme: Theme,
    colors: Vec<Color32>,
    shadows: [Shadow; 4],
}

impl Tokens {
    pub(crate) fn new(theme: Theme, inputs: Inputs) -> Self {
        let d = defaults(theme);
        let base_h = inputs.base_hue.unwrap_or(d.base_h);
        let base_c = inputs.base_chroma.unwrap_or(d.base_c);
        let (accent_c, accent_h) = inputs.accent.unwrap_or((d.accent_c, d.accent_h));
        let accent = Oklch::new(d.accent_l, accent_c, accent_h, 1.0);
        let k = (inputs.contrast.unwrap_or(d.contrast).clamp(0.0, 100.0) - 50.0) / 50.0;
        let colors = Token::ALL
            .iter()
            .map(|&token| resolve(token, theme, base_h, base_c, accent, k).tidy().to_color32())
            .collect();
        let shadow = |kind| {
            let spec = shadow_spec(kind, theme);
            Shadow {
                offset: spec.offset,
                blur: spec.blur,
                spread: spec.spread,
                color: Oklch::new(spec.l, spec.c, spec.h, spec.a).tidy().to_color32(),
            }
        };
        let shadows = [
            ShadowKind::Island,
            ShadowKind::Overlay,
            ShadowKind::Drag,
            ShadowKind::Dialog,
        ]
        .map(shadow);
        Self { theme, colors, shadows }
    }

    pub(crate) fn theme(&self) -> Theme {
        self.theme
    }

    /// Shadow of a floating island.
    pub(crate) fn island_shadow(&self) -> Shadow {
        self.shadows[0]
    }

    /// Shadow of menus, tooltips, toasts and popovers.
    pub(crate) fn overlay_shadow(&self) -> Shadow {
        self.shadows[1]
    }

    /// Shadow of an item being dragged.
    pub(crate) fn drag_shadow(&self) -> Shadow {
        self.shadows[2]
    }

    /// Shadow of dialogs.
    pub(crate) fn dialog_shadow(&self) -> Shadow {
        self.shadows[3]
    }
}

impl Index<Token> for Tokens {
    type Output = Color32;

    fn index(&self, token: Token) -> &Color32 {
        &self.colors[Token::ALL.iter().position(|&t| t == token).unwrap_or(0)]
    }
}

fn resolve(token: Token, theme: Theme, base_h: f32, base_c: f32, accent: Oklch, k: f32) -> Oklch {
    match spec(token, theme) {
        Spec::Neutral { l, cf, a, kl, ka } => {
            let alpha = if a < 1.0 {
                (a * (1.0 + ka * k)).clamp(0.0, 1.0)
            } else {
                a
            };
            Oklch::new(l + kl * k, base_c * cf, base_h, alpha)
        }
        Spec::Accent { dl, cm, dh, a } => Oklch::new(accent.l + dl, accent.c * cm, accent.h + dh, a),
        Spec::AccentAlpha(share) => Oklch { a: share, ..accent },
        Spec::AccentOverBlack(share) => Oklch::new(accent.l * share, accent.c * share, accent.h, 1.0),
        Spec::Fixed { l, c, h, a } => Oklch::new(l, c, h, a),
        Spec::Clear => Oklch::new(0.0, 0.0, 0.0, 0.0),
        Spec::Alias(target) => resolve(target, theme, base_h, base_c, accent, k),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::oklch::parse;
    use super::*;

    const TOKENS_JSON: &str = include_str!("../../../../docs/design/tokens.json");

    fn close(a: Color32, b: Color32) -> bool {
        a.to_srgba_unmultiplied()
            .iter()
            .zip(b.to_srgba_unmultiplied())
            .all(|(x, y)| x.abs_diff(y) <= 2)
    }

    #[test]
    fn the_default_inputs_give_the_values_in_tokens_json() {
        let json: Value = serde_json::from_str(TOKENS_JSON).expect("tokens.json parses");
        let tokens = json["color"]["tokens"].as_array().expect("tokens");
        let mut checked = 0;
        for theme in Theme::ALL {
            let computed = Tokens::new(theme, Inputs::default());
            let key = match theme {
                Theme::Dark => "dark",
                Theme::Amoled => "amoled",
                Theme::Light => "light",
            };
            for entry in tokens {
                let name = entry["name"].as_str().expect("name");
                let Some(text) = entry["value"][key].as_str() else {
                    continue;
                };
                let Some(expected) = parse(text) else { continue };
                let token = Token::ALL
                    .iter()
                    .copied()
                    .find(|t| t.name() == name)
                    .expect("token known");
                let expected = expected.tidy().to_color32();
                assert!(
                    close(computed[token], expected),
                    "{name} in {key}: {:?} is not {expected:?}",
                    computed[token]
                );
                checked += 1;
            }
        }
        assert!(checked > 150, "only {checked} values compared");
    }

    #[test]
    fn amoled_is_true_black_where_the_ds_says_so() {
        let amoled = Tokens::new(Theme::Amoled, Inputs::default());
        for token in [Token::Frame, Token::Viewport, Token::Field] {
            assert_eq!(amoled[token], Color32::BLACK);
        }
        assert_eq!(amoled.island_shadow().color.a(), 0);
    }

    #[test]
    fn aliases_follow_their_target() {
        let t = Tokens::new(Theme::Dark, Inputs::default());
        assert_eq!(t[Token::AxisX], t[Token::TintRemove]);
        assert_eq!(t[Token::StatusSuccess], t[Token::TintAdd]);
        assert_eq!(t[Token::SplitterHover], t[Token::BorderControl]);
    }

    #[test]
    fn contrast_moves_the_text_away_from_the_island() {
        let luma = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        let low = Tokens::new(
            Theme::Dark,
            Inputs {
                contrast: Some(0.0),
                ..Inputs::default()
            },
        );
        let high = Tokens::new(
            Theme::Dark,
            Inputs {
                contrast: Some(100.0),
                ..Inputs::default()
            },
        );
        assert!(luma(high[Token::TextBody]) > luma(low[Token::TextBody]));
    }

    #[test]
    fn a_new_accent_changes_the_accent_and_what_follows_it() {
        let cyan = Tokens::new(
            Theme::Dark,
            Inputs {
                accent: Some(accent_preset(1)),
                ..Inputs::default()
            },
        );
        let rust = Tokens::new(Theme::Dark, Inputs::default());
        assert_ne!(cyan[Token::Accent], rust[Token::Accent]);
        assert_eq!(cyan[Token::FocusRing], cyan[Token::Accent]);
        assert_ne!(cyan[Token::DropTarget], rust[Token::DropTarget]);
    }

    fn luminance(color: Color32) -> f32 {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    /// `top` laid over the opaque `under`.
    fn over(top: Color32, under: Color32) -> Color32 {
        let alpha = f32::from(top.a()) / 255.0;
        let mix = |t: u8, u: u8| crate::theme::to_u8(f32::from(t) * alpha + f32::from(u) * (1.0 - alpha));
        let [tr, tg, tb, _] = top.to_srgba_unmultiplied();
        Color32::from_rgb(mix(tr, under.r()), mix(tg, under.g()), mix(tb, under.b()))
    }

    fn ratio(a: Color32, b: Color32) -> f32 {
        let (hi, lo) = (luminance(a).max(luminance(b)), luminance(a).min(luminance(b)));
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn text_and_outlines_keep_their_contrast_in_every_theme_and_contrast_setting() {
        for theme in Theme::ALL {
            for contrast in [0.0, 50.0, 100.0] {
                let t = Tokens::new(
                    theme,
                    Inputs {
                        contrast: Some(contrast),
                        ..Inputs::default()
                    },
                );
                for surface in [Token::Island, Token::Raised, Token::Overlay] {
                    let ground = t[surface];
                    for text in [Token::TextStrong, Token::TextPrimary, Token::TextBody] {
                        let value = ratio(t[text], ground);
                        assert!(
                            value >= 4.5,
                            "{theme:?} contrast {contrast}: {} on {} is {value:.2}",
                            text.name(),
                            surface.name()
                        );
                    }
                    if contrast >= 50.0 {
                        let muted = ratio(t[Token::TextMuted], ground);
                        assert!(
                            muted >= 4.5,
                            "{theme:?} contrast {contrast}: text-muted on {} is {muted:.2}",
                            surface.name()
                        );
                    }
                }
                if contrast >= 50.0 {
                    let outline = ratio(over(t[Token::BorderControl], t[Token::Island]), t[Token::Island]);
                    assert!(
                        outline >= 3.0,
                        "{theme:?} contrast {contrast}: border-control is {outline:.2}"
                    );
                    let accent = ratio(t[Token::Accent], t[Token::Island]);
                    assert!(accent >= 3.0, "{theme:?} contrast {contrast}: accent is {accent:.2}");
                }
            }
        }
    }
}
