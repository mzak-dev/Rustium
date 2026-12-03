//! The material rows of the palette popover: Roughness, Transparency, IOR and Emit of the active colour.

use egui::{DragValue, Ui};
use rustium_core::{ColorId, Command, Scene, SurfaceConstants};

use super::{Hud, effects, widgets};

/// The commands that give colour `id` the Surface constants `surface`. A colour on the built-in Default material gets
/// a Material of its own first (the Default is locked); one that has a Material has that Material edited, which every
/// colour sharing it follows.
pub(crate) fn commands(scene: &Scene, id: ColorId, surface: SurfaceConstants) -> Vec<Command> {
    let graph = scene.palette().get(id).map_or(0, |color| color.graph);
    if graph == 0 {
        let next = u32::try_from(scene.material_graphs().len()).unwrap_or(u32::MAX);
        vec![
            Command::CreateGraph {
                name: format!("Color {}", id.get()),
                surface,
            },
            Command::AssignGraph { id, graph: next },
        ]
    } else {
        vec![Command::EditGraph { index: graph, surface }]
    }
}

/// The constants the active colour's Material has now.
pub(crate) fn current(scene: &Scene, id: ColorId) -> SurfaceConstants {
    let graph = scene.palette().get(id).map_or(0, |color| color.graph);
    scene
        .material_graphs()
        .get(graph as usize)
        .map_or(SurfaceConstants::MATTE, rustium_core::MaterialGraph::surface_constants)
}

/// Draws the four rows for the active colour and applies a change when a drag ends or a typed value is confirmed, so a
/// drag is one History step and not a hundred.
pub(crate) fn rows(ui: &mut Ui, hud: &mut Hud<'_>) {
    let id = hud.editor.color();
    let mut surface = current(&hud.editor.scene, id);
    let before = surface;
    let labels = [
        hud.tr("material-roughness"),
        hud.tr("material-transparency"),
        hud.tr("material-ior"),
        hud.tr("material-emit"),
    ];
    let mut commit = false;
    ui.spacing_mut().interact_size.y = 24.0;
    egui::Grid::new("palette-material")
        .num_columns(2)
        .spacing(egui::vec2(8.0, 4.0))
        .show(ui, |ui| {
            let mut field = |ui: &mut Ui, label: &str, drag: DragValue<'_>| {
                ui.label(widgets::muted(label).size(11.0));
                let response = ui.add(drag);
                commit |= response.drag_stopped() || (response.changed() && !response.dragged());
                ui.end_row();
            };
            field(
                ui,
                &labels[0],
                DragValue::new(&mut surface.roughness)
                    .range(0.0..=1.0)
                    .speed(0.005)
                    .fixed_decimals(2),
            );
            field(
                ui,
                &labels[1],
                DragValue::new(&mut surface.transmission)
                    .range(0.0..=1.0)
                    .speed(0.005)
                    .fixed_decimals(2),
            );
            field(
                ui,
                &labels[2],
                DragValue::new(&mut surface.ior)
                    .range(SurfaceConstants::IOR_RANGE.0..=SurfaceConstants::IOR_RANGE.1)
                    .speed(0.01)
                    .fixed_decimals(2),
            );
            field(
                ui,
                &labels[3],
                DragValue::new(&mut surface.emission_strength)
                    .range(0.0..=SurfaceConstants::MAX_EMISSION)
                    .speed(0.05)
                    .fixed_decimals(1),
            );
        });
    if commit && surface != before {
        for command in commands(&hud.editor.scene, id, surface) {
            if !effects::command(hud, &command) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rustium_core::apply;

    use super::*;

    fn color(scene: &Scene) -> ColorId {
        scene.palette().iter().next().map(|(id, _)| id).unwrap()
    }

    #[test]
    fn a_colour_on_the_default_material_gets_a_material_of_its_own() {
        let mut scene = Scene::new();
        let id = color(&scene);
        assert_eq!(current(&scene, id), SurfaceConstants::MATTE);
        let glossy = SurfaceConstants {
            roughness: 0.2,
            ..SurfaceConstants::MATTE
        };
        let before = scene.material_graphs().len();
        for command in commands(&scene, id, glossy) {
            apply(&mut scene, &command).unwrap();
        }
        assert_eq!(scene.material_graphs().len(), before + 1);
        assert!((current(&scene, id).roughness - 0.2).abs() < 1e-6);
    }

    #[test]
    fn a_colour_with_a_material_edits_it_in_place() {
        let mut scene = Scene::new();
        let id = color(&scene);
        for command in commands(&scene, id, SurfaceConstants::MATTE) {
            apply(&mut scene, &command).unwrap();
        }
        let count = scene.material_graphs().len();
        let again = SurfaceConstants {
            transmission: 0.6,
            ior: 1.8,
            emission_strength: 3.0,
            ..SurfaceConstants::MATTE
        };
        let commands = commands(&scene, id, again);
        assert_eq!(commands.len(), 1, "an existing Material is edited, not copied");
        for command in &commands {
            apply(&mut scene, command).unwrap();
        }
        assert_eq!(scene.material_graphs().len(), count);
        let now = current(&scene, id);
        assert!((now.transmission - 0.6).abs() < 1e-6 && (now.ior - 1.8).abs() < 1e-6);
        assert!((now.emission_strength - 3.0).abs() < 1e-6);
    }
}
