//! Colors, fonts and frames of the viewport-first HUD.
//!
//! The colours come from Rustium DS: `tokens_gen.rs` is generated from `docs/design/tokens.json` by
//! `scripts/gen_tokens.py`, `oklch` converts them and `tokens` computes a theme from its inputs.

pub(crate) mod motion;
mod oklch;
#[allow(
    clippy::allow_attributes,
    dead_code,
    clippy::match_same_arms,
    reason = "the generated design-system tables hold more than the screens use yet"
)]
mod tokens;
#[allow(
    clippy::allow_attributes,
    dead_code,
    clippy::match_same_arms,
    reason = "the generated design-system tables hold more than the screens use yet"
)]
mod tokens_gen;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Stroke, TextStyle};
pub(crate) use tokens::{Inputs, Theme, Tokens, accent_preset};
pub(crate) use tokens_gen::{Token, metrics};

use crate::settings::{Accent, Motion, Settings};

thread_local! {
    static CURRENT: RefCell<Current> = RefCell::new(Current {
        tokens: Rc::new(Tokens::new(Theme::Dark, Inputs::default())),
        translucent: false,
    });
}

struct Current {
    tokens: Rc<Tokens>,
    translucent: bool,
}

/// The colours the interface is drawn with now (set by [`apply_style`]).
pub(crate) fn tokens() -> Rc<Tokens> {
    CURRENT.with(|current| Rc::clone(&current.borrow().tokens))
}

fn token(token: Token) -> Color32 {
    CURRENT.with(|current| current.borrow().tokens[token])
}

macro_rules! colors {
    ($($name:ident => $token:ident,)*) => {
        $(
            #[allow(clippy::allow_attributes, dead_code, reason = "the design system names more colours than the screens use yet")]
            pub(crate) fn $name() -> Color32 {
                token(Token::$token)
            }
        )*
    };
}

// Names of the colours the HUD draws with, and the DS token behind each.
colors! {
    axis_x => AxisX,
    axis_y => AxisY,
    axis_z => AxisZ,
    text => TextPrimary,
    text_strong => TextStrong,
    soft => TextBody,
    muted => TextMuted,
    subtle => TextMuted,
    disabled => TextDisabled,
    on_accent => OnAccent,
    panel_solid => Island,
    overlay => Overlay,
    raised => Raised,
    border => Border,
    border_overlay => BorderOverlay,
    hover => Hover,
    active => Selected,
    field => Field,
    field_border => BorderControl,
    divider => Divider,
    scrim => Scrim,
    accent_color => Accent,
    accent_hover => AccentHover,
    focus_ring => FocusRing,
    danger => Danger,
    warning => TintWarning,
    success => TintAdd,
    error => TintRemove,
    viewport => Viewport,
}

/// Fill of a floating island: opaque, or see-through when the user turned on translucent panels.
pub(crate) fn panel() -> Color32 {
    CURRENT.with(|current| {
        let current = current.borrow();
        current.tokens[if current.translucent {
            Token::IslandGlass
        } else {
            Token::Island
        }]
    })
}

/// A design-token size (a corner radius) as the byte egui wants; tokens are small and positive.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "design tokens are small and positive"
)]
pub(crate) fn to_u8(value: f32) -> u8 {
    value.round() as u8
}

/// Corner radius of floating islands, in points.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small positive design token"
)]
pub(crate) const ISLAND_RADIUS: u8 = metrics::RADIUS_ISLAND as u8;

/// Font family name for bold Lato (headings, active labels).
pub(crate) const BOLD: &str = "bold";

pub(crate) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// The colour of an accent preset, for the swatches in Settings.
pub(crate) fn accent(accent: Accent) -> Color32 {
    let (chroma, hue) = accent_preset(accent.preset_index());
    // The swatches are drawn in the Dark theme's accent lightness.
    oklch::Oklch::new(0.682, chroma, hue, 1.0).tidy().to_color32()
}

/// The proportional (Lato, plus a bold family for headings) and monospace (`JetBrains Mono`) families from the mockups.
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "lato".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../assets/fonts/Lato-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "lato-bold".to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Lato-Bold.ttf"))),
    );
    fonts.font_data.insert(
        "jetbrains-mono".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../assets/fonts/JetBrainsMono.ttf"
        ))),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "lato".to_owned());
    fonts.families.insert(
        FontFamily::Name(BOLD.into()),
        vec!["lato-bold".to_owned(), "lato".to_owned()],
    );
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "jetbrains-mono".to_owned());
    ctx.set_fonts(fonts);
}

/// Smallest window, in points at 100 % scale, that the HUD islands are laid out for.
const MIN_POINTS: (f32, f32) = (960.0, 640.0);

/// The interface scale to use: the chosen percentage, lowered so the window still holds [`MIN_POINTS`] points.
///
/// `physical` is the window's inner size in pixels and `native` the display scale factor.
pub(crate) fn effective_zoom(percent: u32, physical: (u32, u32), native: f32) -> f32 {
    let wanted = percent as f32 / 100.0;
    let native = native.max(0.1);
    let fit = (physical.0 as f32 / native / MIN_POINTS.0).min(physical.1 as f32 / native / MIN_POINTS.1);
    // A window that is not laid out yet reports a zero size; leave the scale alone then.
    if fit <= 0.0 { wanted } else { wanted.min(fit.max(1.0)) }
}

/// Chroma that the Settings' Tint slider calls 100 %.
pub(crate) const MAX_BASE_CHROMA: f32 = 0.03;

/// The theme's own base hue and chroma, what the Settings sliders start from.
pub(crate) fn default_inputs(theme: Theme) -> DefaultInputs {
    let (base_hue, base_chroma) = tokens::base_defaults(theme);
    DefaultInputs { base_hue, base_chroma }
}

/// See [`default_inputs`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DefaultInputs {
    pub(crate) base_hue: f32,
    pub(crate) base_chroma: f32,
}

/// The colour inputs the Settings describe.
pub(crate) fn inputs(settings: &Settings) -> Inputs {
    Inputs {
        base_hue: settings.base_hue,
        base_chroma: settings.base_chroma,
        accent: Some(match settings.accent_hue {
            Some(hue) => (accent_preset(settings.accent.preset_index()).0, hue),
            None => accent_preset(settings.accent.preset_index()),
        }),
        contrast: Some(settings.contrast),
    }
}

/// Applies colors, sizes and timing from `settings` to egui's style.
pub(crate) fn apply_style(ctx: &egui::Context, settings: &Settings) {
    let tokens = Rc::new(Tokens::new(settings.theme, inputs(settings)));
    CURRENT.with(|current| {
        *current.borrow_mut() = Current {
            tokens: Rc::clone(&tokens),
            translucent: settings.translucent_panels,
        };
    });
    let accent = tokens[Token::Accent];
    ctx.set_zoom_factor(settings.ui_scale_percent as f32 / 100.0);
    ctx.set_theme(match settings.theme {
        Theme::Light => egui::Theme::Light,
        Theme::Dark | Theme::Amoled => egui::Theme::Dark,
    });
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(metrics::FS_CAPTION)),
            (TextStyle::Body, FontId::proportional(metrics::FS_BODY)),
            (TextStyle::Button, FontId::proportional(metrics::FS_BODY)),
            (TextStyle::Monospace, FontId::monospace(metrics::FS_LABEL)),
            (TextStyle::Heading, FontId::proportional(metrics::FS_TITLE)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(metrics::SPACE_4, metrics::SPACE_4);
        style.spacing.button_padding = egui::vec2(metrics::SPACE_8, metrics::SPACE_4);
        style.spacing.interact_size.y = metrics::SIZE_FIELD;
        style.interaction.tooltip_delay = settings.tooltip_delay_seconds;
        style.animation_time = match settings.motion {
            Motion::Full => metrics::DURATION_BASE_SECONDS,
            Motion::Reduced => metrics::DURATION_FAST_SECONDS,
            Motion::Off => 0.0,
        };

        let visuals = &mut style.visuals;
        *visuals = if settings.theme == Theme::Light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        };
        visuals.override_text_color = Some(tokens[Token::TextPrimary]);
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = tokens[Token::Island];
        visuals.window_stroke = Stroke::new(1.0, tokens[Token::BorderOverlay]);
        visuals.window_corner_radius = CornerRadius::same(to_u8(metrics::RADIUS_DIALOG));
        visuals.menu_corner_radius = CornerRadius::same(to_u8(metrics::RADIUS_ISLAND));
        visuals.popup_shadow = tokens.overlay_shadow();
        visuals.window_shadow = tokens.dialog_shadow();
        visuals.extreme_bg_color = tokens[Token::Field];
        visuals.selection.bg_fill = accent;
        visuals.selection.stroke = Stroke::new(1.0, tokens[Token::OnAccent]);
        visuals.hyperlink_color = tokens[Token::TextMuted];
        let widgets = &mut visuals.widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            state.corner_radius = CornerRadius::same(to_u8(metrics::RADIUS_CONTROL));
            state.bg_stroke = Stroke::NONE;
        }
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, tokens[Token::Divider]);
        widgets.noninteractive.fg_stroke = Stroke::new(1.0, tokens[Token::TextMuted]);
        widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        widgets.inactive.bg_fill = tokens[Token::Field];
        widgets.inactive.fg_stroke = Stroke::new(1.5, tokens[Token::TextMuted]);
        widgets.hovered.weak_bg_fill = tokens[Token::HoverStrong];
        widgets.hovered.bg_fill = tokens[Token::HoverStrong];
        widgets.hovered.fg_stroke = Stroke::new(1.5, tokens[Token::TextStrong]);
        widgets.active.weak_bg_fill = tokens[Token::Selected];
        widgets.active.bg_fill = tokens[Token::Selected];
        widgets.active.fg_stroke = Stroke::new(1.5, tokens[Token::TextStrong]);
        widgets.open.weak_bg_fill = tokens[Token::Selected];
    });
}

/// The rounded frame every floating island uses: opaque (see-through with translucent panels), with a hairline.
pub(crate) fn island() -> Frame {
    let tokens = tokens();
    Frame::new()
        .fill(panel())
        .stroke(Stroke::new(1.0, tokens[Token::Border]))
        .corner_radius(ISLAND_RADIUS)
        .inner_margin(4)
        .shadow(tokens.island_shadow())
}

/// A colour the user chose (a palette entry, a background): content, not chrome, so it does not come from a theme.
#[must_use]
#[allow(
    clippy::allow_attributes,
    dead_code,
    reason = "for the colour pickers that are yet to come"
)]
pub(crate) fn user_colour([r, g, b]: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::effective_zoom;

    /// Files that still draw with colour literals: data colours (palette, wires, cursors), colours over the 3D view,
    /// and panels that have not moved to tokens yet. A file leaves this list when its literals are gone; a file may not
    /// join it, so a new panel has to take its colours from `theme`.
    const LITERAL_COLOURS: [&str; 17] = [
        "cursor.rs",
        "edit_anim.rs",
        "hud.rs",
        "hud/effects.rs",
        "hud/effects_bars.rs",
        "hud/effects_canvas.rs",
        "hud/effects_inspector.rs",
        "hud/hotbar.rs",
        "hud/render_bottom.rs",
        "hud/render_inspector.rs",
        "hud/render_tools.rs",
        "hud/render_viewport.rs",
        "hud/viewport.rs",
        "hud/widgets.rs",
        "settings_input.rs",
        "settings_window.rs",
        "splash.rs",
    ];

    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("source directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn new_files_take_their_colours_from_the_theme() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let literal = [
            "Color32::from_rgb",
            "Color32::from_rgba",
            "Color32::from_white_alpha",
            "Color32::from_black_alpha",
            "Color32::WHITE",
            "Color32::BLACK",
        ];
        for file in files {
            let relative = file
                .strip_prefix(&root)
                .expect("inside src")
                .to_string_lossy()
                .replace('\\', "/");
            if relative == "theme.rs" || relative.starts_with("theme/") {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("readable");
            let production = text.split("#[cfg(test)]").next().unwrap_or_default();
            if literal.iter().any(|needle| production.contains(needle)) {
                assert!(
                    LITERAL_COLOURS.contains(&relative.as_str()),
                    "{relative} draws with a colour literal; take the colour from `theme` (see tokens.json)"
                );
            }
        }
    }

    #[test]
    fn a_large_scale_is_lowered_until_the_window_fits_the_layout() {
        assert!((effective_zoom(200, (960, 640), 1.0) - 1.0).abs() < 1e-6);
        assert!((effective_zoom(150, (1920, 1200), 1.0) - 1.5).abs() < 1e-6);
        assert!((effective_zoom(200, (1440, 900), 1.0) - 1.40625).abs() < 1e-4);
    }

    #[test]
    fn a_small_scale_is_kept_and_an_empty_window_is_ignored() {
        assert!((effective_zoom(80, (960, 640), 1.0) - 0.8).abs() < 1e-6);
        assert!((effective_zoom(150, (0, 0), 1.0) - 1.5).abs() < 1e-6);
    }
}
