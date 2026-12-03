//! Top-centre island of World mode: New model, Duplicate, Instance and Delete, acting on the selected Nodes.

use egui::{Align2, Context, vec2};
use rustium_core::Command;

use super::widgets::{self, Look};
use super::{Hud, Intro, MARGIN, Place, TITLE_HEIGHT, island};
use crate::editor::SelectionEdit;
use crate::theme;

/// What a button of the row does to the selected node.
type NodeCommand = fn(rustium_core::NodeId) -> Command;

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    island(
        ctx,
        hud,
        "world-bar",
        Place::Anchor(Align2::CENTER_TOP, vec2(0.0, MARGIN + TITLE_HEIGHT)),
        Intro {
            delay: 0.06,
            from: vec2(0.0, -16.0),
        },
        theme::island(),
        |ui, hud| {
            ui.set_height(super::TOP_BAR_HEIGHT - 8.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let selected = hud.editor.node_selection.clone();
                let has_selection = !selected.is_empty();
                if widgets::text_button(ui, &hud.tr("scene-new-model"), 32.0, Look::Plain, true).clicked() {
                    let name = hud.tr("node-new-model-name");
                    let created = hud.editor.execute(&Command::NewModel {
                        parent: hud.editor.focus,
                        name,
                    });
                    hud.editor.select_nodes(&created, SelectionEdit::Replace);
                }
                let each: [(&str, NodeCommand); 3] = [
                    ("node-duplicate", |node| Command::Duplicate { node }),
                    ("node-duplicate-instance", |node| Command::DuplicateAsInstance { node }),
                    ("node-delete", |node| Command::Delete { node }),
                ];
                for (key, make) in each {
                    if widgets::text_button(ui, &hud.tr(key), 32.0, Look::Plain, has_selection).clicked() {
                        let mut made = Vec::new();
                        for node in &selected {
                            made.extend(hud.editor.execute(&make(*node)));
                        }
                        if !made.is_empty() {
                            hud.editor.select_nodes(&made, SelectionEdit::Replace);
                        }
                    }
                }
            });
        },
    );
}
