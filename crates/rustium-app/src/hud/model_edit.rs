//! Whole-Model voxel edits of the Inspector's Edit section: Fill, Clear, rotate, flip and scale. Each is computed as
//! one `SetVoxels` batch, so it is one undo step.

use std::collections::HashMap;

use glam::IVec3;
use rustium_core::{COORD_LIMIT, ColorId, MAX_BATCH, Voxel};

/// What the Edit section does to the voxels of the selected Model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    /// Fills every empty cell of the Model's box with the color.
    Fill(ColorId),
    Clear,
    /// A quarter turn about an axis (0 = X, 1 = Y, 2 = Z).
    Rotate(usize),
    Flip(usize),
    /// Every voxel becomes a 2×2×2 block.
    Double,
    /// 2×2×2 blocks become one voxel; the first color found wins.
    Halve,
}

/// The batch for `SetVoxels` that turns `voxels` into the result of `op`: erases what moved away and sets the new
/// cells. Empty when the Model has no voxels or nothing would change.
pub(crate) fn batch(voxels: &[(IVec3, ColorId)], op: Op) -> Vec<(IVec3, Voxel)> {
    let Some(min) = voxels.iter().map(|(p, _)| *p).reduce(IVec3::min) else {
        return Vec::new();
    };
    let max = voxels.iter().map(|(p, _)| *p).fold(min, IVec3::max);
    let size = max - min + IVec3::ONE;
    // Refuse what `SetVoxels` would refuse anyway, before looping over it: a sparse Model can have a huge box.
    let count = i64::try_from(voxels.len()).unwrap_or(i64::MAX);
    let cells = match op {
        Op::Fill(_) => i64::from(size.x) * i64::from(size.y) * i64::from(size.z),
        Op::Double => count.saturating_mul(8),
        _ => count,
    };
    let reach = i64::from(size.max_element()) * 2;
    if cells > i64::try_from(MAX_BATCH).unwrap_or(i64::MAX) || reach > i64::from(COORD_LIMIT) {
        return Vec::new();
    }
    let mut after: HashMap<IVec3, ColorId> = HashMap::new();
    match op {
        Op::Fill(color) => {
            for x in min.x..=max.x {
                for y in min.y..=max.y {
                    for z in min.z..=max.z {
                        after.insert(IVec3::new(x, y, z), color);
                    }
                }
            }
            for (p, c) in voxels {
                after.insert(*p, *c);
            }
        }
        Op::Clear => {}
        Op::Rotate(axis) => {
            let turned: Vec<(IVec3, ColorId)> = voxels.iter().map(|(p, c)| (turn(p - min, axis), *c)).collect();
            let low = turned.iter().map(|(p, _)| *p).reduce(IVec3::min).unwrap_or(IVec3::ZERO);
            after.extend(turned.into_iter().map(|(p, c)| (p - low + min, c)));
        }
        Op::Flip(axis) => {
            for (p, c) in voxels {
                let mut relative = p - min;
                relative[axis] = size[axis] - 1 - relative[axis];
                after.insert(relative + min, *c);
            }
        }
        Op::Double => {
            for (p, c) in voxels {
                let base = (p - min) * 2 + min;
                for offset in 0..8 {
                    after.insert(base + IVec3::new(offset & 1, (offset >> 1) & 1, (offset >> 2) & 1), *c);
                }
            }
        }
        Op::Halve => {
            for (p, c) in voxels {
                after.entry((p - min).div_euclid(IVec3::splat(2)) + min).or_insert(*c);
            }
        }
    }
    let before: HashMap<IVec3, ColorId> = voxels.iter().copied().collect();
    let mut batch: Vec<(IVec3, Voxel)> = before
        .keys()
        .filter(|p| !after.contains_key(*p))
        .map(|p| (*p, None))
        .collect();
    batch.extend(
        after
            .into_iter()
            .filter(|(p, c)| before.get(p) != Some(c))
            .map(|(p, c)| (p, Some(c))),
    );
    batch
}

/// `p` turned a quarter about `axis`.
fn turn(p: IVec3, axis: usize) -> IVec3 {
    match axis {
        0 => IVec3::new(p.x, -p.z, p.y),
        1 => IVec3::new(p.z, p.y, -p.x),
        _ => IVec3::new(-p.y, p.x, p.z),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(n: u8) -> ColorId {
        ColorId::new(n).unwrap()
    }

    /// Applies a batch to a voxel list, as the Scene would.
    fn applied(voxels: &[(IVec3, ColorId)], batch: &[(IVec3, Voxel)]) -> HashMap<IVec3, ColorId> {
        let mut map: HashMap<IVec3, ColorId> = voxels.iter().copied().collect();
        for (p, v) in batch {
            match v {
                Some(c) => map.insert(*p, *c),
                None => map.remove(p),
            };
        }
        map
    }

    #[test]
    fn a_huge_box_is_refused_instead_of_looped_over() {
        let far = vec![(IVec3::ZERO, color(1)), (IVec3::splat(100_000), color(1))];
        assert_eq!(batch(&far, Op::Fill(color(2))).len(), 0);
    }

    #[test]
    fn four_quarter_turns_are_the_identity() {
        let voxels = vec![(IVec3::new(0, 0, 0), color(1)), (IVec3::new(2, 1, 0), color(2))];
        let mut now: HashMap<IVec3, ColorId> = voxels.iter().copied().collect();
        for _ in 0..4 {
            let list: Vec<_> = now.iter().map(|(p, c)| (*p, *c)).collect();
            now = applied(&list, &batch(&list, Op::Rotate(2)));
        }
        assert_eq!(now, voxels.into_iter().collect());
    }

    #[test]
    fn flip_mirrors_inside_the_box_and_clear_empties() {
        let voxels = vec![(IVec3::new(0, 0, 0), color(1)), (IVec3::new(2, 0, 0), color(2))];
        let flipped = applied(&voxels, &batch(&voxels, Op::Flip(0)));
        assert_eq!(flipped[&IVec3::new(0, 0, 0)], color(2));
        assert_eq!(flipped[&IVec3::new(2, 0, 0)], color(1));
        assert!(applied(&voxels, &batch(&voxels, Op::Clear)).is_empty());
    }

    #[test]
    fn double_then_halve_returns_the_model_and_fill_fills_the_box() {
        let voxels = vec![(IVec3::new(1, 1, 1), color(3)), (IVec3::new(2, 1, 1), color(4))];
        let doubled = applied(&voxels, &batch(&voxels, Op::Double));
        assert_eq!(doubled.len(), 16);
        let list: Vec<_> = doubled.iter().map(|(p, c)| (*p, *c)).collect();
        assert_eq!(
            applied(&list, &batch(&list, Op::Halve)),
            voxels.iter().copied().collect()
        );
        let filled = applied(&voxels, &batch(&voxels, Op::Fill(color(9))));
        assert_eq!(filled.len(), 2);
        let sparse = vec![(IVec3::ZERO, color(1)), (IVec3::new(2, 0, 0), color(1))];
        assert_eq!(applied(&sparse, &batch(&sparse, Op::Fill(color(9)))).len(), 3);
    }
}
