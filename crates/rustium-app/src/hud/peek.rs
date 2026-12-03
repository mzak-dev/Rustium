//! Peek: hold Space over a Model to see what it is. A card by the pointer shows an isometric sketch of the Model, its
//! name, voxel count and position; a tap of Space leaves the card open.

use egui::{Align2, Context, Id, Key, Order, Pos2, Sense, Shape, Stroke, pos2, vec2};
use rustium_core::{NodeId, Scene};

use super::{Hud, Mode};
use crate::theme;

/// The card text for the Model under the pointer, or `None` over the ground or empty space.
fn lines(hud: &Hud<'_>) -> Option<(String, String)> {
    let node = hud.editor.hover.as_ref()?.node?;
    let scene = &hud.editor.scene;
    let name = scene.node(node)?.name().to_owned();
    let used = scene.used_voxels(node);
    let at = scene.world_transform(node).offset;
    Some((name, format!("{used} voxels · {}, {}, {}", at.x, at.y, at.z)))
}

/// Side of the square the sketch of the Model is fitted into, in points.
const SKETCH: f32 = 96.0;
/// The sketch draws at most this many voxels, picked evenly from all of them.
const MAX_CUBES: usize = 1500;

/// One voxel of the sketch: its position and sRGB Color.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cube {
    at: [i32; 3],
    color: [u8; 3],
}

/// The voxels of the first Model at or under `node`, thinned to at most [`MAX_CUBES`], far ones first.
fn cubes(scene: &Scene, node: NodeId) -> Vec<Cube> {
    let Some((_, shape)) = scene
        .descendants(node)
        .into_iter()
        .find_map(|node| scene.model_shape(node))
    else {
        return Vec::new();
    };
    let total = usize::try_from(shape.used_count()).unwrap_or(usize::MAX);
    let step = total.div_ceil(MAX_CUBES).max(1);
    let mut cubes: Vec<Cube> = shape
        .voxels()
        .step_by(step)
        .filter_map(|(at, id)| {
            let color = scene.palette().get(id)?.color;
            Some(Cube {
                at: [at.x, at.y, at.z],
                color,
            })
        })
        .collect();
    // Seen from +x, +y, +z: the larger the sum, the nearer, and nearer cubes paint over farther ones.
    cubes.sort_by_key(|cube| cube.at.iter().sum::<i32>());
    cubes
}

/// Isometric position of the corner `(x, y, z)` in voxel units, y up: x runs down to the right, z down to the left.
fn isometric(x: f32, y: f32, z: f32) -> Pos2 {
    const COS: f32 = 0.866_025_4;
    pos2((x - z) * COS, f32::midpoint(x, z) - y)
}

/// Scale and offset that fit every cube into a square of `size` points centred on the origin; `None` without cubes.
fn fit(cubes: &[Cube], size: f32) -> Option<(f32, Pos2)> {
    let mut low = pos2(f32::MAX, f32::MAX);
    let mut high = pos2(f32::MIN, f32::MIN);
    for cube in cubes {
        for corner in 0..8 {
            let [x, y, z] = [0, 1, 2].map(|axis| cube.at[axis] as f32 + ((corner >> axis) & 1) as f32);
            let at = isometric(x, y, z);
            low = low.min(at);
            high = high.max(at);
        }
    }
    if cubes.is_empty() {
        return None;
    }
    let extent = (high - low).max_elem().max(1.0);
    let scale = size / extent;
    let centre = low + (high - low) / 2.0;
    Some((scale, pos2(-centre.x * scale, -centre.y * scale)))
}

/// Paints the sketch of `cubes` centred on `centre`: each voxel as a top, a left and a right face.
fn paint_sketch(painter: &egui::Painter, centre: Pos2, cubes: &[Cube]) {
    let Some((scale, offset)) = fit(cubes, SKETCH) else {
        return;
    };
    let place = |x: f32, y: f32, z: f32| centre + isometric(x, y, z).to_vec2() * scale + offset.to_vec2();
    for cube in cubes {
        let [x, y, z] = cube.at.map(|value| value as f32);
        let base = super::effects::rgb(cube.color);
        let faces = [
            (
                [
                    place(x, y + 1.0, z),
                    place(x + 1.0, y + 1.0, z),
                    place(x + 1.0, y + 1.0, z + 1.0),
                    place(x, y + 1.0, z + 1.0),
                ],
                1.0,
            ),
            (
                [
                    place(x, y, z + 1.0),
                    place(x + 1.0, y, z + 1.0),
                    place(x + 1.0, y + 1.0, z + 1.0),
                    place(x, y + 1.0, z + 1.0),
                ],
                0.78,
            ),
            (
                [
                    place(x + 1.0, y, z),
                    place(x + 1.0, y, z + 1.0),
                    place(x + 1.0, y + 1.0, z + 1.0),
                    place(x + 1.0, y + 1.0, z),
                ],
                0.58,
            ),
        ];
        for (corners, light) in faces {
            painter.add(Shape::convex_polygon(
                corners.to_vec(),
                base.gamma_multiply(light),
                Stroke::NONE,
            ));
        }
    }
}

/// A press of Space shorter than this is a tap, which leaves the card open.
const TAP: f64 = 0.25;

/// Whether Space is held and whether a tap left the card pinned.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct State {
    down_since: Option<f64>,
    pinned: bool,
}

impl State {
    /// Feeds one frame: `down` is whether Space is held at `now`, `escape` whether Esc was pressed. Returns whether
    /// the card shows. Holding shows it while held; a tap pins it until the next tap or Esc.
    #[expect(clippy::fn_params_excessive_bools, reason = "three independent inputs of one frame")]
    fn update(&mut self, down: bool, now: f64, escape: bool) -> bool {
        match (down, self.down_since) {
            (true, None) => self.down_since = Some(now),
            (false, Some(since)) => {
                self.down_since = None;
                if now - since < TAP {
                    self.pinned = !self.pinned;
                } else {
                    self.pinned = false;
                }
            }
            _ => {}
        }
        if escape {
            self.pinned = false;
        }
        down || self.pinned
    }
}

pub(crate) fn show(ctx: &Context, hud: &mut Hud<'_>) {
    if hud.ui.mode != Mode::Model || ctx.egui_wants_keyboard_input() {
        hud.ui.peek = State::default();
        return;
    }
    let (down, now, escape) = ctx.input(|i| (i.key_down(Key::Space), i.time, i.key_pressed(Key::Escape)));
    if !hud.ui.peek.update(down, now, escape) {
        return;
    }
    let (Some((title, detail)), Some(pointer)) = (lines(hud), ctx.pointer_hover_pos()) else {
        return;
    };
    let sketch = hud
        .editor
        .hover
        .as_ref()
        .and_then(|hover| hover.node)
        .map(|node| cubes(&hud.editor.scene, node));
    egui::Area::new(Id::unique("peek"))
        .order(Order::Tooltip)
        .fixed_pos(pointer + vec2(16.0, 16.0))
        .pivot(Align2::LEFT_TOP)
        .interactable(false)
        .show(ctx, |ui| {
            theme::island().show(ui, |ui| {
                if let Some(cubes) = sketch.as_deref().filter(|cubes| !cubes.is_empty()) {
                    let (rect, _) = ui.allocate_exact_size(vec2(SKETCH, SKETCH), Sense::hover());
                    paint_sketch(ui.painter(), rect.center(), cubes);
                }
                ui.label(
                    egui::RichText::new(title)
                        .font(theme::bold(13.0))
                        .color(theme::text_strong()),
                );
                ui.label(super::widgets::mono(detail, 11.0).color(theme::soft()));
            });
        });
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::{Cube, SKETCH, State, fit, isometric};

    fn row(length: i32) -> Vec<Cube> {
        (0..length)
            .map(|x| Cube {
                at: [x, 0, 0],
                color: [200, 100, 50],
            })
            .collect()
    }

    #[test]
    fn the_sketch_fits_its_square_whatever_the_size_of_the_model() {
        for length in [1, 3, 40] {
            let cubes = row(length);
            let (scale, offset) = fit(&cubes, SKETCH).expect("cubes");
            for cube in &cubes {
                for corner in 0..8 {
                    let [x, y, z] = [0, 1, 2].map(|axis| cube.at[axis] as f32 + ((corner >> axis) & 1) as f32);
                    let at = isometric(x, y, z);
                    let at = pos2(at.x * scale + offset.x, at.y * scale + offset.y);
                    assert!(
                        at.x.abs() <= SKETCH / 2.0 + 0.01 && at.y.abs() <= SKETCH / 2.0 + 0.01,
                        "{at:?}"
                    );
                }
            }
        }
        assert!(fit(&[], SKETCH).is_none());
    }

    #[test]
    fn holding_shows_the_card_only_while_held() {
        let mut peek = State::default();
        assert!(peek.update(true, 0.0, false));
        assert!(peek.update(true, 0.5, false));
        assert!(!peek.update(false, 0.6, false), "a long press leaves nothing behind");
    }

    #[test]
    fn a_tap_pins_the_card_until_the_next_tap_or_escape() {
        let mut peek = State::default();
        assert!(peek.update(true, 0.0, false));
        assert!(peek.update(false, 0.1, false), "tapped: stays open");
        assert!(peek.update(false, 5.0, false));
        peek.update(true, 6.0, false);
        assert!(!peek.update(false, 6.1, false), "a second tap closes it");
        peek.update(true, 7.0, false);
        peek.update(false, 7.1, false);
        assert!(!peek.update(false, 7.2, true), "Esc closes it");
    }
}
