//! The directional albedo of single-scattering GGX, `E(mu, roughness)`: the share of light a metal with a white
//! Fresnel term returns for a view at cosine `mu`. The path tracer divides by it to win back the energy that
//! single scattering loses (Turquin's multiple-scattering compensation, which builds on Kulla and Conty).
//!
//! The table is computed on the CPU once, by integrating the same visible-normal sampling and height-correlated Smith
//! shadowing the shader uses, so the two stay in step: `sample_ggx_vndf`, `ggx_lambda` in `shaders/pathtracer.wgsl`.

use glam::Vec3;

/// Entries along the view cosine and along roughness.
pub(crate) const SIZE: usize = 32;
const SAMPLES: u32 = 2048;

fn lambda(w: Vec3, alpha: f32) -> f32 {
    let cos2 = (w.z * w.z).max(1e-6);
    let tan2 = (1.0 - cos2) / cos2;
    0.5 * ((1.0 + alpha * alpha * tan2).sqrt() - 1.0)
}

/// Heitz's visible-normal sample of a half vector for the view `v` (z up, unit length).
fn sample_vndf(v: Vec3, alpha: f32, u: (f32, f32)) -> Vec3 {
    let stretched = Vec3::new(alpha * v.x, alpha * v.y, v.z).normalize();
    let length_sq = stretched.x * stretched.x + stretched.y * stretched.y;
    let t1 = if length_sq > 1e-7 {
        Vec3::new(-stretched.y, stretched.x, 0.0) / length_sq.sqrt()
    } else {
        Vec3::X
    };
    let t2 = stretched.cross(t1);
    let r = u.0.sqrt();
    let phi = std::f32::consts::TAU * u.1;
    let p1 = r * phi.cos();
    let mut p2 = r * phi.sin();
    let blend = f32::midpoint(1.0, stretched.z);
    p2 = (1.0 - blend) * (1.0 - p1 * p1).max(0.0).sqrt() + blend * p2;
    let h = t1 * p1 + t2 * p2 + stretched * (1.0 - p1 * p1 - p2 * p2).max(0.0).sqrt();
    Vec3::new(alpha * h.x, alpha * h.y, h.z.max(0.0)).normalize()
}

/// Van der Corput radical inverse, base 2.
fn radical_inverse(index: u32) -> f32 {
    index.reverse_bits() as f32 * 2.328_306_4e-10_f32
}

/// `E` for a view with cosine `mu` and GGX `alpha`: the mean of `G2 / G1` over visible-normal samples whose reflection
/// stays above the surface.
pub(crate) fn albedo(mu: f32, alpha: f32) -> f32 {
    let mu = mu.clamp(1e-3, 1.0);
    let alpha = alpha.max(1e-3);
    let view = Vec3::new((1.0 - mu * mu).sqrt(), 0.0, mu);
    let lambda_v = lambda(view, alpha);
    let mut total = 0.0;
    for k in 0..SAMPLES {
        let u = ((k as f32 + 0.5) / SAMPLES as f32, radical_inverse(k));
        let h = sample_vndf(view, alpha, u);
        let l = 2.0 * view.dot(h) * h - view;
        if l.z <= 0.0 {
            continue;
        }
        total += (1.0 + lambda_v) / (1.0 + lambda_v + lambda(l, alpha));
    }
    total / SAMPLES as f32
}

/// The table, `SIZE * SIZE` floats: row `j` is roughness `(j + 0.5) / SIZE` (alpha is its square), column `i` is the
/// view cosine `(i + 0.5) / SIZE`.
pub(crate) fn table() -> Vec<f32> {
    let mut entries = Vec::with_capacity(SIZE * SIZE);
    for j in 0..SIZE {
        let roughness = (j as f32 + 0.5) / SIZE as f32;
        for i in 0..SIZE {
            let mu = (i as f32 + 0.5) / SIZE as f32;
            entries.push(albedo(mu, roughness * roughness));
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smooth_surface_returns_everything_and_a_rough_one_loses_energy() {
        assert!(albedo(0.7, 0.001) > 0.99, "{}", albedo(0.7, 0.001));
        let mut previous = 1.01;
        for roughness in [0.1_f32, 0.3, 0.5, 0.7, 1.0] {
            let e = albedo(0.7, roughness * roughness);
            assert!(e < previous, "energy falls with roughness: {e} after {previous}");
            assert!(e > 0.2, "but never collapses: {e}");
            previous = e;
        }
    }

    #[test]
    fn every_entry_is_a_valid_albedo_and_full_roughness_loses_most_at_normal_incidence() {
        // Heitz's multiple-scattering paper shows the same shape: the missing energy is largest looking straight on.
        assert!(albedo(1.0, 1.0) < albedo(0.1, 1.0));
        let entries = table();
        assert_eq!(entries.len(), SIZE * SIZE);
        assert!(
            entries.iter().all(|e| *e > 0.0 && *e <= 1.0001),
            "albedo stays in (0, 1]"
        );
    }
}
