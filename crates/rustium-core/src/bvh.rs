//! A bounding-volume hierarchy over the world boxes of Models, so a ray visits only the few Models it can reach
//! instead of every one. Built on the CPU by median splits; ray queries come out nearest box first.

use glam::Vec3;

/// An axis-aligned box in Scene space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Smallest corner.
    pub min: Vec3,
    /// Largest corner.
    pub max: Vec3,
}

impl Aabb {
    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn centre(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Distance along the ray where it enters the box, if it does within `[0, max_t]`.
    #[must_use]
    pub fn hit(self, origin: Vec3, inverse_direction: Vec3, max_t: f32) -> Option<f32> {
        let t1 = (self.min - origin) * inverse_direction;
        let t2 = (self.max - origin) * inverse_direction;
        let near = t1.min(t2).max_element().max(0.0);
        let far = t1.max(t2).min_element().min(max_t);
        (near <= far).then_some(near)
    }
}

#[derive(Debug, Clone, Copy)]
enum Node {
    Leaf { bounds: Aabb, item: u32 },
    Branch { bounds: Aabb, left: u32, right: u32 },
}

impl Node {
    fn bounds(self) -> Aabb {
        match self {
            Self::Leaf { bounds, .. } | Self::Branch { bounds, .. } => bounds,
        }
    }
}

/// The hierarchy; items are identified by the index they had in the slice given to [`Bvh::build`].
#[derive(Debug, Clone, Default)]
pub struct Bvh {
    nodes: Vec<Node>,
}

impl Bvh {
    /// Builds the hierarchy over `boxes`.
    ///
    /// # Panics
    ///
    /// Panics when there are 2^32 boxes or more.
    #[must_use]
    #[expect(clippy::expect_used, reason = "more than 2^32 boxes cannot be indexed")]
    pub fn build(boxes: &[Aabb]) -> Self {
        let mut order: Vec<u32> = (0..u32::try_from(boxes.len()).expect("fewer than 2^32 boxes")).collect();
        let mut nodes = Vec::with_capacity(boxes.len() * 2);
        if !boxes.is_empty() {
            Self::split(boxes, &mut order, &mut nodes);
        }
        Self { nodes }
    }

    #[expect(clippy::expect_used, reason = "items is never empty and nodes stay under 2^32")]
    fn split(boxes: &[Aabb], items: &mut [u32], nodes: &mut Vec<Node>) -> u32 {
        let bounds = items
            .iter()
            .map(|i| boxes[*i as usize])
            .reduce(Aabb::union)
            .expect("at least one item");
        let at = u32::try_from(nodes.len()).expect("fewer than 2^32 nodes");
        if let [item] = items {
            nodes.push(Node::Leaf { bounds, item: *item });
            return at;
        }
        // Split at the median along the longest axis of the centres.
        let extent = bounds.max - bounds.min;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        items.sort_by(|a, b| {
            boxes[*a as usize].centre()[axis]
                .partial_cmp(&boxes[*b as usize].centre()[axis])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        nodes.push(Node::Leaf { bounds, item: 0 }); // Placeholder, replaced below.
        let (left_items, right_items) = items.split_at_mut(items.len() / 2);
        let left = Self::split(boxes, left_items, nodes);
        let right = Self::split(boxes, right_items, nodes);
        nodes[at as usize] = Node::Branch { bounds, left, right };
        at
    }

    /// Calls `visit(item, entry_distance)` for the boxes the ray enters within `max_t`, nearest box first. `visit`
    /// returns the distance of a real hit inside the item, which shrinks the search: boxes entered beyond it are
    /// skipped. Return `None` for no hit.
    pub fn traverse(&self, origin: Vec3, direction: Vec3, max_t: f32, mut visit: impl FnMut(u32, f32) -> Option<f32>) {
        if self.nodes.is_empty() {
            return;
        }
        let inverse = direction.recip();
        let mut limit = max_t;
        let mut stack = vec![0u32];
        while let Some(index) = stack.pop() {
            let node = self.nodes[index as usize];
            let Some(entry) = node.bounds().hit(origin, inverse, limit) else {
                continue;
            };
            match node {
                Node::Leaf { item, .. } => {
                    if let Some(hit) = visit(item, entry) {
                        limit = limit.min(hit);
                    }
                }
                Node::Branch { left, right, .. } => {
                    let left_entry = self.nodes[left as usize].bounds().hit(origin, inverse, limit);
                    let right_entry = self.nodes[right as usize].bounds().hit(origin, inverse, limit);
                    // Push the farther child first so the nearer one is popped next.
                    match (left_entry, right_entry) {
                        (Some(l), Some(r)) if l <= r => stack.extend([right, left]),
                        (Some(_), Some(_)) => stack.extend([left, right]),
                        (Some(_), None) => stack.push(left),
                        (None, Some(_)) => stack.push(right),
                        (None, None) => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(x: f32, y: f32, z: f32) -> Aabb {
        Aabb {
            min: Vec3::new(x, y, z),
            max: Vec3::new(x + 1.0, y + 1.0, z + 1.0),
        }
    }

    fn brute_force(boxes: &[Aabb], origin: Vec3, direction: Vec3, max_t: f32) -> Vec<u32> {
        let inverse = direction.recip();
        let mut hits: Vec<(f32, u32)> = boxes
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                b.hit(origin, inverse, max_t)
                    .map(|t| (t, u32::try_from(i).unwrap_or(u32::MAX)))
            })
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.into_iter().map(|(_, i)| i).collect()
    }

    #[test]
    fn traversal_finds_exactly_the_boxes_brute_force_does_and_never_visits_a_miss() {
        let boxes: Vec<Aabb> = (0..200)
            .map(|i| {
                cube(
                    (i * 7 % 23) as f32 * 3.0,
                    (i * 5 % 11) as f32 * 3.0,
                    (i * 3 % 17) as f32 * 3.0,
                )
            })
            .collect();
        let bvh = Bvh::build(&boxes);
        for k in 0..60 {
            let origin = Vec3::new(-5.0, (k % 11) as f32 * 3.0 + 0.5, (k % 17) as f32 * 3.0 + 0.5);
            let direction = Vec3::new(1.0, 0.01 * (k % 5) as f32, 0.02 * (k % 7) as f32).normalize();
            let mut found = Vec::new();
            bvh.traverse(origin, direction, 1000.0, |item, _| {
                found.push(item);
                None
            });
            let mut expected = brute_force(&boxes, origin, direction, 1000.0);
            found.sort_unstable();
            expected.sort_unstable();
            assert_eq!(found, expected, "ray {k}");
        }
    }

    #[test]
    fn a_hit_closer_than_a_farther_box_skips_that_box() {
        let boxes = [cube(0.0, 0.0, 0.0), cube(10.0, 0.0, 0.0), cube(20.0, 0.0, 0.0)];
        let bvh = Bvh::build(&boxes);
        let mut visited = Vec::new();
        bvh.traverse(Vec3::new(-2.0, 0.5, 0.5), Vec3::X, 100.0, |item, entry| {
            visited.push(item);
            Some(entry + 0.5)
        });
        assert_eq!(visited, [0], "the first box was a real hit, the rest lie beyond it");
    }

    #[test]
    fn empty_and_single_hierarchies_work() {
        let mut calls = 0;
        Bvh::build(&[]).traverse(Vec3::ZERO, Vec3::X, 10.0, |_, _| {
            calls += 1;
            None
        });
        assert_eq!(calls, 0);
        let single = Bvh::build(&[cube(2.0, 0.0, 0.0)]);
        single.traverse(Vec3::new(0.0, 0.5, 0.5), Vec3::X, 10.0, |item, entry| {
            assert_eq!(item, 0);
            assert!((entry - 2.0).abs() < 1e-5);
            calls += 1;
            None
        });
        assert_eq!(calls, 1);
    }
}
