//! Polynomial band-limited step and ramp residuals (two samples wide).

/// Band-limited step residual for a step of height 2, as in the pulse worklet: `t` is the phase
/// since the discontinuity in `[0, 1)`, `dt` the phase increment per sample. A step of `h` adds
/// `h / 2 * poly_blep(t, dt)`.
#[inline]
pub fn poly_blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        return x + x - x * x - 1.0;
    }
    if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        return x * x + x + x + 1.0;
    }
    0.0
}

/// Band-limited ramp residual, the integral over samples of a unit step's residual: a slope change
/// of `s` per sample adds `s * poly_blamp(t, dt)`. `t` and `dt` are as for [`poly_blep`].
#[inline]
pub fn poly_blamp(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt - 1.0;
        return -x * x * x / 6.0;
    }
    if t > 1.0 - dt {
        let x = (t - 1.0) / dt + 1.0;
        return x * x * x / 6.0;
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn residuals_are_continuous_and_vanish_outside_two_samples() {
        let dt = 0.01;
        assert_eq!(poly_blep(0.5, dt), 0.0);
        assert_eq!(poly_blamp(0.5, dt), 0.0);
        // Either side of the edge the step residual is ∓1 (it halves the jump), and both tend to 0.
        assert!((poly_blep(0.0, dt) + 1.0).abs() < 1e-12);
        assert!((poly_blep(1.0 - 1e-12, dt) - 1.0).abs() < 1e-6);
        assert!(poly_blep(dt * 0.999, dt).abs() < 1e-5);
        // The ramp residual is continuous across the corner.
        assert!((poly_blamp(0.0, dt) - poly_blamp(1.0 - 1e-12, dt)).abs() < 1e-6);
        assert!(poly_blamp(dt * 0.999, dt).abs() < 1e-6);
    }
}
