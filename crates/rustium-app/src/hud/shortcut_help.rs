//! Ctrl /: every shortcut for the current mode, grouped as in Settings → Input.

use egui::Context;

use super::widgets::chip::kbd;
use super::{Glass, Hud};
use crate::keymap::{Action, Group, Scope};

/// Draws the sheet while `hud.ui.shortcut_help` is set; Esc or Ctrl / closes it.
pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>, scope: Scope) {
    if !hud.ui.shortcut_help {
        return;
    }
    let screen = ctx.content_rect();
    let title = hud.tr("shortcut-help");
    let mut open = true;
    let card = super::widgets::dialog::dialog(ctx, "shortcut-help", &title, 480.0, &mut open, |ui| {
        ui.label(super::widgets::muted(hud.tr("shortcut-help-close")));
        egui::ScrollArea::vertical()
            .max_height(screen.height() * 0.6)
            .show(ui, |ui| {
                for group in Group::ALL {
                    let actions: Vec<Action> = Action::all()
                        .iter()
                        .copied()
                        .filter(|a| a.group() == group && a.scope().applies_in(scope))
                        .filter(|a| hud.settings.keymap.chord(*a).is_some())
                        .collect();
                    if actions.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(super::widgets::muted(hud.tr(group.message_key())).strong());
                    for action in actions {
                        ui.horizontal(|ui| {
                            ui.label(super::command_palette::action_label(hud, action));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if let Some(chord) = hud.settings.keymap.chord(action) {
                                    for key in chord.to_string().split(' ').rev() {
                                        kbd(ui, key);
                                    }
                                }
                            });
                        });
                    }
                }
            });
    });
    if let Some(rect) = card {
        hud.glass.push(Glass {
            rect: screen,
            radius: 0.0,
        });
        let _ = rect;
    }
    hud.ui.shortcut_help = open;
}
