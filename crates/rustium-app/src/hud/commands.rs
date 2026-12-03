//! Commands the palette offers besides the keyboard actions: settings that have no shortcut (tonemapper, panorama
//! lens, view projection). Each has a label and runs against the HUD; `available` says in which mode it applies.

use fluent_bundle::FluentValue;
use rustium_render::{Projection as Panorama, Tonemapper};

use super::{Hud, Mode};
use crate::render_mode::ViewProjection;

/// A palette command without a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Tonemap(Tonemapper),
    Panorama(Panorama),
    Projection(ViewProjection),
}

impl Command {
    /// Every command, in the order the empty palette lists them.
    pub(crate) fn all() -> Vec<Self> {
        let mut all: Vec<Self> = Tonemapper::ALL.into_iter().map(Self::Tonemap).collect();
        all.extend(Panorama::ALL.into_iter().map(Self::Panorama));
        all.extend(
            [
                ViewProjection::Perspective,
                ViewProjection::Orthographic,
                ViewProjection::Isometric,
            ]
            .map(Self::Projection),
        );
        all
    }

    /// Render commands apply only in Render mode.
    #[expect(clippy::unused_self, reason = "asked of every command alike")]
    pub(crate) fn available(self, mode: Mode) -> bool {
        mode == Mode::Render
    }

    pub(crate) fn label(self, hud: &Hud<'_>) -> String {
        let (key, name) = match self {
            Self::Tonemap(Tonemapper::Aces) => ("command-tonemap", "ACES".to_owned()),
            Self::Tonemap(Tonemapper::Neutral) => ("command-tonemap", "Neutral".to_owned()),
            Self::Tonemap(Tonemapper::AgX) => ("command-tonemap", "AgX".to_owned()),
            Self::Panorama(panorama) => (
                "command-panorama",
                hud.tr(super::render_inspector::panorama_key(panorama)),
            ),
            Self::Projection(ViewProjection::Perspective) => ("command-projection", hud.tr("proj-persp")),
            Self::Projection(ViewProjection::Orthographic) => ("command-projection", hud.tr("proj-ortho")),
            Self::Projection(ViewProjection::Isometric) => ("command-projection", hud.tr("proj-iso")),
        };
        hud.i18n.tr_args(key, &[("name", FluentValue::from(name))])
    }

    pub(crate) fn run(self, hud: &mut Hud<'_>) {
        match self {
            Self::Tonemap(tonemapper) => hud.ui.render.tonemapper = tonemapper,
            Self::Panorama(panorama) => hud.ui.render.panorama = panorama,
            Self::Projection(projection) => hud.ui.render.apply_projection(hud.camera, projection),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_of_each_setting_is_a_command_and_only_render_mode_offers_them() {
        let all = Command::all();
        assert_eq!(all.len(), Tonemapper::ALL.len() + Panorama::ALL.len() + 3);
        assert!(all.iter().all(|command| command.available(Mode::Render)));
        assert!(all.iter().all(|command| !command.available(Mode::Model)));
    }
}
