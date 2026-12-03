use glam::Vec3;

use crate::bvh::{Aabb, Bvh};
use crate::ids::NodeId;
use crate::raycast::{HitTarget, Ray, RayHit, raycast_ground, raycast_voxels};
use crate::scene::{Placement, Scene};

/// Where a ray hit the Scene: the Model it hit, and the hit in both the Model's and the Scene's cell space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneHit {
    /// The Model that was hit; `None` when the ray hit the ground.
    pub node: Option<NodeId>,
    /// The hit in the cell coordinates of `node`'s Shape (equal to `world` for the ground).
    pub local: RayHit,
    /// The hit in Scene cell coordinates.
    pub world: RayHit,
}

/// Two hits closer than this are a tie, which the Model higher in the tree wins.
const TIE_DISTANCE: f32 = 1e-3;

/// The nearest Voxel of one Model along the already normalised `ray`, as a hit and its distance.
fn hit_placement(scene: &Scene, placement: &Placement, ray: Ray, max_distance: f32) -> Option<(SceneHit, f32)> {
    let shape = scene.shape(placement.shape)?;
    let inverse = placement.transform.inverse();
    // Rigid transforms keep the ray parameter, so distances stay comparable between Models.
    let local_ray = Ray {
        origin: inverse.point(ray.origin),
        direction: inverse.orientation.apply_float(ray.direction),
    };
    let (local, distance) = raycast_voxels(shape, local_ray, max_distance)?;
    Some((
        SceneHit {
            node: Some(placement.node),
            local,
            world: placement.transform.hit(local),
        },
        distance,
    ))
}

/// The ground as a hit, when it is nearer than `best`.
fn with_ground(best: Option<(SceneHit, f32)>, ray: Ray, max_distance: f32) -> Option<SceneHit> {
    if let Some((ground, distance)) = raycast_ground(ray, max_distance)
        && best.is_none_or(|(_, nearest)| distance < nearest)
    {
        return Some(SceneHit {
            node: None,
            local: ground,
            world: ground,
        });
    }
    best.map(|(hit, _)| hit)
}

fn normalised(ray: Ray) -> Option<Ray> {
    let direction = ray.direction.normalize_or_zero();
    (direction != Vec3::ZERO).then_some(Ray {
        origin: ray.origin,
        direction,
    })
}

/// Finds the first Voxel a ray hits among the visible, unlocked Models at or below `within`, falling back to the
/// ground plane y = 0.
///
/// Where Models overlap, the one higher in the tree (earlier in drawing order) wins. This tests every Model; use a
/// [`PickIndex`] when asking many times of the same Scene.
pub fn pick_scene(scene: &Scene, ray: Ray, max_distance: f32, within: NodeId) -> Option<SceneHit> {
    let ray = normalised(ray)?;
    let mut best: Option<(SceneHit, f32)> = None;
    for placement in scene.placements() {
        if !scene.is_ancestor_or_self(within, placement.node) || scene.is_locked(placement.node) {
            continue;
        }
        let Some((hit, distance)) = hit_placement(scene, &placement, ray, max_distance) else {
            continue;
        };
        if best.is_none_or(|(_, nearest)| distance < nearest - TIE_DISTANCE) {
            best = Some((hit, distance));
        }
    }
    with_ground(best, ray, max_distance)
}

/// The visible Models of a Scene with a bounding-volume hierarchy over their boxes, so picking visits only the Models
/// near the ray. It describes the Scene as it was built: build another after any edit (the app keys it on the
/// editor's revision).
#[derive(Debug, Clone, Default)]
pub struct PickIndex {
    placements: Vec<Placement>,
    /// For each box of the hierarchy, the index into `placements`.
    items: Vec<usize>,
    bvh: Bvh,
}

impl PickIndex {
    /// Indexes the visible Models of `scene`.
    #[must_use]
    pub fn build(scene: &Scene) -> Self {
        let placements = scene.placements();
        let mut boxes = Vec::new();
        let mut items = Vec::new();
        for (index, placement) in placements.iter().enumerate() {
            let Some(volume) = scene.shape(placement.shape).and_then(super::shape::Shape::volume) else {
                continue;
            };
            let volume = placement.transform.volume(volume);
            // A little padding keeps a ray that grazes a face from slipping past the box.
            boxes.push(Aabb {
                min: volume.min.as_vec3() - Vec3::splat(1e-3),
                max: (volume.max + 1).as_vec3() + Vec3::splat(1e-3),
            });
            items.push(index);
        }
        Self {
            placements,
            items,
            bvh: Bvh::build(&boxes),
        }
    }

    /// Same answer as [`pick_scene`] for the Scene this index was built from.
    pub fn pick(&self, scene: &Scene, ray: Ray, max_distance: f32, within: NodeId) -> Option<SceneHit> {
        let ray = normalised(ray)?;
        let mut best: Option<(SceneHit, f32, u32)> = None;
        self.bvh.traverse(ray.origin, ray.direction, max_distance, |item, _| {
            let placement = &self.placements[self.items[item as usize]];
            if !scene.is_ancestor_or_self(within, placement.node) || scene.is_locked(placement.node) {
                return None;
            }
            let (hit, distance) = hit_placement(scene, placement, ray, max_distance)?;
            // Within a tie the Model higher in the tree wins, whichever the hierarchy reaches first.
            let better = best.is_none_or(|(_, nearest, rank)| {
                distance < nearest - TIE_DISTANCE || (distance <= nearest + TIE_DISTANCE && placement.rank < rank)
            });
            if better {
                best = Some((hit, distance, placement.rank));
            }
            // Boxes entered beyond a tie of this hit cannot beat it.
            best.map(|(_, nearest, _)| nearest + TIE_DISTANCE)
        });
        with_ground(best.map(|(hit, distance, _)| (hit, distance)), ray, max_distance)
    }
}

impl SceneHit {
    /// Whether the ray hit a Voxel rather than the ground.
    pub fn is_voxel(&self) -> bool {
        self.world.target == HitTarget::Voxel
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::*;
    use crate::command::{Command, VoxelTool, apply};
    use crate::face::Face;
    use crate::palette::ColorId;
    use crate::tools::{Brush, Mirror};
    use crate::transform::{Orientation, Transform};

    fn put(scene: &mut Scene, model: NodeId, at: IVec3, color: u8) {
        let command = Command::ApplyBrush {
            model,
            tool: VoxelTool::Attach,
            brush: Brush::default(),
            hit: RayHit {
                voxel: at - IVec3::Y,
                face: Face::PosY,
                target: HitTarget::Ground,
            },
            end: None,
            color: ColorId::new(color).unwrap(),
            mirror: Mirror::default(),
        };
        apply(scene, &command).unwrap();
    }

    fn down_ray(x: f32, z: f32) -> Ray {
        Ray {
            origin: Vec3::new(x, 20.0, z),
            direction: Vec3::NEG_Y,
        }
    }

    #[test]
    fn a_moved_model_is_hit_at_its_new_place_with_a_local_hit() {
        let mut scene = Scene::new();
        let model = scene.node(NodeId::ROOT).unwrap().children()[0];
        put(&mut scene, model, IVec3::ZERO, 1);
        let moved = Transform {
            orientation: Orientation::IDENTITY,
            offset: IVec3::new(10, 0, 0),
        };
        apply(
            &mut scene,
            &Command::SetTransform {
                node: model,
                transform: moved,
            },
        )
        .unwrap();
        let hit = pick_scene(&scene, down_ray(10.5, 0.5), 100.0, NodeId::ROOT).unwrap();
        assert_eq!(hit.node, Some(model));
        assert_eq!(hit.world.voxel, IVec3::new(10, 0, 0));
        assert_eq!(hit.local.voxel, IVec3::ZERO);
    }

    #[test]
    fn the_model_higher_in_the_tree_wins_where_models_overlap() {
        let mut scene = Scene::new();
        let lower = scene.node(NodeId::ROOT).unwrap().children()[0];
        put(&mut scene, lower, IVec3::ZERO, 1);
        let edit = apply(
            &mut scene,
            &Command::NewModel {
                parent: NodeId::ROOT,
                name: "Upper".to_owned(),
            },
        )
        .unwrap()
        .unwrap();
        let upper = edit.created_nodes()[0];
        put(&mut scene, upper, IVec3::ZERO, 2);
        let hit = pick_scene(&scene, down_ray(0.5, 0.5), 100.0, NodeId::ROOT).unwrap();
        assert_eq!(hit.node, Some(upper));
    }

    #[test]
    fn hidden_and_locked_models_are_not_picked() {
        let mut scene = Scene::new();
        let model = scene.node(NodeId::ROOT).unwrap().children()[0];
        put(&mut scene, model, IVec3::ZERO, 1);
        apply(
            &mut scene,
            &Command::SetLocked {
                node: model,
                locked: true,
            },
        )
        .unwrap();
        let hit = pick_scene(&scene, down_ray(0.5, 0.5), 100.0, NodeId::ROOT).unwrap();
        assert_eq!(hit.node, None);
        apply(
            &mut scene,
            &Command::SetLocked {
                node: model,
                locked: false,
            },
        )
        .unwrap();
        apply(
            &mut scene,
            &Command::SetHidden {
                node: model,
                hidden: true,
            },
        )
        .unwrap();
        let hit = pick_scene(&scene, down_ray(0.5, 0.5), 100.0, NodeId::ROOT).unwrap();
        assert_eq!(hit.node, None);
    }

    #[test]
    fn rotated_models_report_hits_in_their_own_cells() {
        let mut scene = Scene::new();
        let model = scene.node(NodeId::ROOT).unwrap().children()[0];
        put(&mut scene, model, IVec3::new(2, 0, 0), 1);
        let turned = Transform {
            orientation: Orientation::rotation(1, 1),
            offset: IVec3::ZERO,
        };
        apply(
            &mut scene,
            &Command::SetTransform {
                node: model,
                transform: turned,
            },
        )
        .unwrap();
        // A quarter turn about Y sends cell (2, 0, 0) to (0, 0, -2).
        let world_cell = turned.cell(IVec3::new(2, 0, 0));
        let hit = pick_scene(
            &scene,
            down_ray(world_cell.x as f32 + 0.5, world_cell.z as f32 + 0.5),
            100.0,
            NodeId::ROOT,
        )
        .unwrap();
        assert_eq!(hit.world.voxel, world_cell);
        assert_eq!(hit.local.voxel, IVec3::new(2, 0, 0));
        assert_eq!(hit.local.face, Face::PosY);
    }

    #[test]
    fn the_index_gives_the_same_answers_as_testing_every_model() {
        let mut scene = Scene::new();
        let first = scene.node(NodeId::ROOT).unwrap().children()[0];
        let mut models = vec![first];
        for n in 0..24 {
            let edit = apply(
                &mut scene,
                &Command::NewModel {
                    parent: NodeId::ROOT,
                    name: format!("M{n}"),
                },
            )
            .unwrap()
            .unwrap();
            models.push(edit.created_nodes()[0]);
        }
        for (n, model) in models.iter().enumerate() {
            let n = i32::try_from(n).unwrap_or(0);
            // Several cubes per Model, spread over a 5x5 grid with some overlap, every third one turned.
            put(
                &mut scene,
                *model,
                IVec3::new(0, 0, 0),
                1 + u8::try_from(n % 5).unwrap_or(0),
            );
            put(&mut scene, *model, IVec3::new(1, 0, 0), 1);
            put(&mut scene, *model, IVec3::new(0, 1, 0), 2);
            let turn = if n % 3 == 0 {
                Orientation::rotation(1, 1)
            } else {
                Orientation::IDENTITY
            };
            apply(
                &mut scene,
                &Command::SetTransform {
                    node: *model,
                    transform: Transform {
                        orientation: turn,
                        offset: IVec3::new((n % 5) * 3 - 6, 0, (n / 5) * 3 - 6),
                    },
                },
            )
            .unwrap();
        }
        apply(
            &mut scene,
            &Command::SetLocked {
                node: models[7],
                locked: true,
            },
        )
        .unwrap();
        let index = PickIndex::build(&scene);
        // A small deterministic generator, so the test needs no dependency and always asks the same rays.
        let mut state = 0x2545_f491_u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 / (1 << 24) as f32
        };
        let mut hits = 0;
        for _ in 0..600 {
            let origin = Vec3::new(next() * 24.0 - 12.0, 2.0 + next() * 10.0, next() * 24.0 - 12.0);
            let target = Vec3::new(next() * 20.0 - 10.0, next() * 2.0, next() * 20.0 - 10.0);
            let ray = Ray {
                origin,
                direction: target - origin,
            };
            let within = if next() < 0.2 { models[3] } else { NodeId::ROOT };
            let slow = pick_scene(&scene, ray, 200.0, within);
            let fast = index.pick(&scene, ray, 200.0, within);
            assert_eq!(slow, fast, "ray {ray:?} within {within:?}");
            hits += usize::from(slow.is_some_and(|hit| hit.node.is_some()));
        }
        assert!(
            hits > 100,
            "the rays must hit Models often enough to mean something ({hits})"
        );
    }
}
