//! Biquad magnitude response for the filter plot (ports `src/core/dsp/biquad.ts`): the RBJ
//! cookbook filters that Web Audio's `BiquadFilterNode` uses, 12 dB per octave.
//!
//! The engine's own coefficients are in `synth-dsp`, which this crate cannot see, so the plot keeps
//! this small copy, as the JS plot does. `q` is the registry's linear Q for every type, as in the JS
//! plot; the engine converts it to dB for low- and high-pass, which gives the same filter.

use std::f64::consts::PI;

use synth_core::params::FilterType;
use synth_core::viz::Point;
use synth_core::viz::spectrum::{SPECTRUM_MAX_HZ, SPECTRUM_MIN_HZ, db_to_y, freq_x, x_to_freq};

/// Linear magnitude at `hz` of a `kind` filter at `cutoff_hz` with linear `q`.
pub fn biquad_magnitude(kind: FilterType, cutoff_hz: f64, q: f64, hz: f64, sample_rate: f64) -> f64 {
    let f0 = cutoff_hz.max(1.0).min(sample_rate / 2.0 - 1.0);
    let w0 = 2.0 * PI * f0 / sample_rate;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / (2.0 * q.max(1e-3));
    let (b0, b1, b2) = match kind {
        FilterType::Lowpass => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
        FilterType::Highpass => (f64::midpoint(1.0, cos), -(1.0 + cos), f64::midpoint(1.0, cos)),
        FilterType::Bandpass => (alpha, 0.0, -alpha),
        FilterType::Notch => (1.0, -2.0 * cos, 1.0),
    };
    let (a0, a1, a2) = (1.0 + alpha, -2.0 * cos, 1.0 - alpha);
    let w = 2.0 * PI * hz / sample_rate;
    let (s1, c1) = w.sin_cos();
    let (s2, c2) = (2.0 * w).sin_cos();
    let nr = b0 + b1 * c1 + b2 * c2;
    let ni = -(b1 * s1 + b2 * s2);
    let dr = a0 + a1 * c1 + a2 * c2;
    let di = -(a1 * s1 + a2 * s2);
    ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
}

/// Magnitude in dB, floored at -120 dB.
pub fn magnitude_to_db(m: f64) -> f64 {
    20.0 * m.max(1e-6).log10()
}

/// `n` log-spaced frequencies across the spectrum axis (20 Hz to 20 kHz).
pub fn log_frequencies(n: usize) -> impl Iterator<Item = f64> {
    let last = n.saturating_sub(1).max(1) as f64;
    (0..n).map(move |i| x_to_freq(i as f64 / last, SPECTRUM_MIN_HZ, SPECTRUM_MAX_HZ))
}

/// The response curve in plot coordinates: x on the spectrum's log axis, y from `min_db` (0) to
/// `max_db` (1), `n` points.
pub fn response_curve(
    kind: FilterType,
    cutoff_hz: f64,
    q: f64,
    sample_rate: f64,
    n: usize,
    (min_db, max_db): (f64, f64),
) -> Vec<Point> {
    log_frequencies(n)
        .map(|hz| Point {
            x: freq_x(hz),
            y: db_to_y(
                magnitude_to_db(biquad_magnitude(kind, cutoff_hz, q, hz, sample_rate)),
                min_db,
                max_db,
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48000.0;

    fn db(kind: FilterType, q: f64, hz: f64) -> f64 {
        magnitude_to_db(biquad_magnitude(kind, 1000.0, q, hz, SR))
    }

    #[test]
    fn lowpass_passes_lows_peaks_at_q_and_falls_12_db_per_octave() {
        assert!(db(FilterType::Lowpass, 0.707, 20.0).abs() < 0.01);
        assert!((biquad_magnitude(FilterType::Lowpass, 1000.0, 4.0, 1000.0, SR) - 4.0).abs() < 1e-6);
        let lp = |hz| magnitude_to_db(biquad_magnitude(FilterType::Lowpass, 100.0, 0.707, hz, SR));
        let slope = lp(1600.0) - lp(3200.0);
        assert!((slope - 12.0).abs() < 1.0, "{slope}");
    }

    #[test]
    fn highpass_band_and_notch_have_their_shapes() {
        assert!(db(FilterType::Highpass, 0.707, 15000.0).abs() < 0.1);
        assert!(db(FilterType::Highpass, 0.707, 50.0) < -40.0);
        assert!(db(FilterType::Bandpass, 2.0, 1000.0).abs() < 1e-6);
        assert!(db(FilterType::Bandpass, 2.0, 100.0) < -20.0);
        assert!(db(FilterType::Notch, 2.0, 1000.0) < -60.0);
        assert!(db(FilterType::Notch, 2.0, 100.0).abs() < 0.1);
    }

    #[test]
    fn cutoff_is_clamped_below_nyquist() {
        let m = biquad_magnitude(FilterType::Lowpass, 1e9, 1.0, 1000.0, SR);
        assert!(m.is_finite());
    }

    #[test]
    fn frequencies_span_the_axis_and_the_curve_stays_in_the_unit_square() {
        let f: Vec<f64> = log_frequencies(160).collect();
        assert_eq!(f.len(), 160);
        assert!((f[0] - 20.0).abs() < 1e-9 && (f[159] - 20000.0).abs() < 1e-6);
        let curve = response_curve(FilterType::Lowpass, 500.0, 10.0, SR, 160, (-36.0, 24.0));
        assert!(curve.windows(2).all(|w| w[1].x > w[0].x));
        assert!(curve.iter().all(|p| (0.0..=1.0).contains(&p.y)));
        assert!((curve[0].y - 0.6).abs() < 1e-3, "0 dB sits at 36/60");
    }
}
