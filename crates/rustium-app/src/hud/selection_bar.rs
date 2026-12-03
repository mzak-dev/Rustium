//! The action bar above the colour slots while voxels are selected: how many, and what to do with them.

use egui::{Align2, Context, vec2};
use fluent_bundle::FluentValue;
use rustium_core::{Command, Selection};

use super::widgets::{self, Look};
use super::{Hud, Intro, Place, island};
use crate::editor::SelectionEdit;
use crate::theme;

/// Distance of the bar's bottom edge from the window's bottom: the colour slots' island plus a gap.
const ABOVE_SLOTS: f32 = 84.0;

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    if hud.editor.selection.is_empty() {
        return;
    }
    let count = hud.editor.selection.len();
    let model = hud.editor.focus;
    let can_split = hud.editor.scene.model_shape(model).is_some();
    let mut split = false;
    let mut clear = false;
    island(
        ctx,
        hud,
        "selection-bar",
        Place::Anchor(Align2::CENTER_BOTTOM, vec2(0.0, -ABOVE_SLOTS)),
        Intro {
            delay: 0.0,
            from: vec2(0.0, 8.0),
        },
        theme::island().inner_margin(6),
        |ui, hud| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let text = hud.i18n.tr_args(
                    "selection-count",
                    &[("count", FluentValue::from(i64::try_from(count).unwrap_or(i64::MAX)))],
                );
                ui.label(widgets::mono(text, 12.0));
                widgets::divider(ui, 24.0);
                split = widgets::text_button(ui, &hud.tr("selection-split"), 28.0, Look::Plain, can_split).clicked();
                clear = widgets::text_button(ui, &hud.tr("selection-clear"), 28.0, Look::Plain, true).clicked();
            });
        },
    );
    if split {
        let name = hud.i18n.tr("selection-split-name");
        let created = hud.editor.execute(&Command::Split {
            model,
            selection: hud.editor.selection.clone(),
            name,
        });
        if !created.is_empty() {
            hud.editor.select_nodes(&created, SelectionEdit::Replace);
        }
    }
    if clear {
        hud.editor.selection = Selection::new();
    }
}
