//! The view frustum as six planes, for skipping chunks that cannot be on screen.

use glam::{Mat4, Vec3, Vec4};

/// Six planes with inward-pointing normals, taken from a view-projection matrix (clip depth `0..=1`, as in wgpu).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    /// The frustum of `view_proj` (Gribb and Hartmann).
    pub(crate) fn new(view_proj: Mat4) -> Self {
        let (x, y, z, w) = (view_proj.row(0), view_proj.row(1), view_proj.row(2), view_proj.row(3));
        let normalise = |plane: Vec4| {
            let length = plane.truncate().length();
            if length > 0.0 { plane / length } else { plane }
        };
        Self {
            planes: [w + x, w - x, w + y, w - y, z, w - z].map(normalise),
        }
    }

    /// Whether the box `min..=max` may be inside; `false` only when it is wholly outside one plane.
    pub(crate) fn may_contain(&self, min: Vec3, max: Vec3) -> bool {
        self.planes.iter().all(|plane| {
            let normal = plane.truncate();
            // The corner furthest along the plane's normal: if even that one is behind the plane, the box is out.
            let far = Vec3::select(normal.cmpge(Vec3::ZERO), max, min);
            normal.dot(far) + plane.w >= 0.0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Frustum {
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let projection = glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 1.0, 0.1, 100.0);
        Frustum::new(projection * view)
    }

    #[test]
    fn a_box_in_front_of_the_camera_is_kept() {
        assert!(camera().may_contain(Vec3::splat(-1.0), Vec3::splat(1.0)));
    }

    #[test]
    fn boxes_behind_beside_and_beyond_the_far_plane_are_culled() {
        let frustum = camera();
        assert!(
            !frustum.may_contain(Vec3::new(-1.0, -1.0, 20.0), Vec3::new(1.0, 1.0, 22.0)),
            "behind"
        );
        assert!(
            !frustum.may_contain(Vec3::new(60.0, -1.0, -1.0), Vec3::new(62.0, 1.0, 1.0)),
            "beside"
        );
        assert!(
            !frustum.may_contain(Vec3::new(-1.0, -1.0, -200.0), Vec3::new(1.0, 1.0, -190.0)),
            "beyond"
        );
    }

    #[test]
    fn a_box_straddling_an_edge_is_kept() {
        // At distance 10 the half-width of the view is 10 * tan(30 deg), about 5.77.
        assert!(camera().may_contain(Vec3::new(5.0, -1.0, -1.0), Vec3::new(8.0, 1.0, 1.0)));
    }
}
