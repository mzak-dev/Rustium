//! Left island: the Tools, each with its shortcut letter.

use egui::{Align2, Context, FontId, Stroke, vec2};

use super::widgets::{self, Look};
use super::{Hud, Intro, MARGIN, Place, island};
use crate::editor::Tool;
use crate::keymap::Action;
use crate::theme;

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    island(
        ctx,
        hud,
        "toolbar",
        Place::Anchor(Align2::LEFT_CENTER, vec2(MARGIN, 0.0)),
        Intro {
            delay: 0.18,
            from: vec2(-16.0, 0.0),
        },
        theme::island(),
        |ui, hud| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.vertical(|ui| {
                for tool in tools_for(hud.ui.mode) {
                    if tool.starts_group() {
                        let (rect, _) = ui.allocate_exact_size(vec2(44.0, 7.0), egui::Sense::hover());
                        ui.painter().hline(
                            rect.x_range().shrink(8.0),
                            rect.center().y,
                            Stroke::new(1.0, theme::border()),
                        );
                    }
                    let look = if hud.editor.tool == tool {
                        Look::Accent
                    } else {
                        Look::Plain
                    };
                    let pop = if hud.settings.motion == crate::settings::Motion::Full {
                        0.18
                    } else {
                        0.0
                    };
                    let response = widgets::icon_button_with_pop(ui, tool.icon(), 44.0, look, true, pop);
                    let key = hud.settings.keymap.label(Action::Tool(tool));
                    if hud.settings.shortcut_letters {
                        let color = if look == Look::Accent {
                            theme::on_accent()
                        } else {
                            theme::muted()
                        };
                        ui.painter().text(
                            response.rect.right_bottom() - vec2(4.0, 3.0),
                            Align2::RIGHT_BOTTOM,
                            &key,
                            FontId::monospace(9.0),
                            color.gamma_multiply(0.85),
                        );
                    }
                    widgets::side_tip(&response, &hud.tr(tool.message_key()), &key, &hud.tr(tip_key(tool)));
                    if response.clicked() {
                        hud.editor.tool = tool;
                    }
                }
            });
        },
    );
}

/// Message key of the one-line description shown in the tooltip.
fn tip_key(tool: Tool) -> &'static str {
    match tool {
        Tool::SelectBox => "tip-select-box",
        Tool::SelectColor => "tip-select-color",
        Tool::Attach => "tip-attach",
        Tool::Erase => "tip-erase",
        Tool::Paint => "tip-paint",
        Tool::Fill => "tip-fill",
        Tool::Pick => "tip-pick",
        Tool::Move => "tip-move",
        Tool::Measure => "tip-measure",
    }
}

/// The Tools shown for a mode: World places whole Models, so it only has Select and Move.
fn tools_for(mode: super::Mode) -> Vec<Tool> {
    if mode == super::Mode::World {
        vec![Tool::SelectBox, Tool::Move]
    } else {
        Tool::ALL.to_vec()
    }
}
