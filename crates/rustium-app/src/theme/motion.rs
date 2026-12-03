//! The DS easing curves (`easing-standard`, `easing-pop`, `easing-switch`) as CSS-style cubic béziers.

/// A `cubic-bezier(x1, y1, x2, y2)` timing function.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bezier(pub(crate) f32, pub(crate) f32, pub(crate) f32, pub(crate) f32);

/// Everything that moves into place.
#[allow(
    clippy::allow_attributes,
    dead_code,
    reason = "the system's standard curve, for the animations to come"
)]
pub(crate) const STANDARD: Bezier = Bezier(0.2, 0.8, 0.2, 1.0);
/// The one overshoot in the system: the active-tool tile.
pub(crate) const POP: Bezier = Bezier(0.3, 1.6, 0.5, 1.0);
/// The Switch knob.
pub(crate) const SWITCH: Bezier = Bezier(0.3, 1.4, 0.5, 1.0);

impl Bezier {
    fn at(a: f32, b: f32, s: f32) -> f32 {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    }

    /// Output for time `t` in 0..=1 (the curve may overshoot 1).
    pub(crate) fn ease(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..24 {
            let mid = f32::midpoint(low, high);
            if Self::at(self.0, self.2, mid) < t {
                low = mid;
            } else {
                high = mid;
            }
        }
        Self::at(self.1, self.3, f32::midpoint(low, high))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_at_zero_and_end_at_one() {
        for curve in [STANDARD, POP, SWITCH] {
            assert!(curve.ease(0.0).abs() < 1e-4);
            assert!((curve.ease(1.0) - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn only_pop_and_switch_overshoot() {
        let peak = |curve: Bezier| (0..=100).map(|i| curve.ease(i as f32 / 100.0)).fold(0.0_f32, f32::max);
        assert!(peak(STANDARD) <= 1.0001);
        assert!(peak(POP) > 1.05);
        assert!(peak(SWITCH) > 1.03);
    }
}
