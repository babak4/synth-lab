//! Maths behind the animated help diagrams (ports `src/core/viz/diagrams.ts`).

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HarmonicShape {
    Sine,
    Triangle,
    Sawtooth,
    Square,
}

/// Relative amplitude of harmonic `n` (1 = fundamental) of an ideal waveform: sawtooth 1/n,
/// square odd n only at 1/n, triangle odd n only at 1/n², sine only n = 1.
pub fn harmonic_amplitude(shape: HarmonicShape, n: u32) -> f64 {
    let odd = n % 2 == 1;
    let n = f64::from(n);
    match shape {
        HarmonicShape::Sine => {
            if n == 1.0 {
                1.0
            } else {
                0.0
            }
        }
        HarmonicShape::Sawtooth => 1.0 / n,
        HarmonicShape::Square => {
            if odd {
                1.0 / n
            } else {
                0.0
            }
        }
        HarmonicShape::Triangle => {
            if odd {
                1.0 / (n * n)
            } else {
                0.0
            }
        }
    }
}

/// Amplitudes of harmonics 1 to `count`.
pub fn harmonic_series(shape: HarmonicShape, count: u32) -> Vec<f64> {
    (1..=count).map(|n| harmonic_amplitude(shape, n)).collect()
}

/// One sample of the waveform at `phase` (0 to 1) rebuilt from its first `count` harmonics, with
/// the signs of the Fourier series.
pub fn additive_sample(shape: HarmonicShape, phase: f64, count: u32) -> f64 {
    (1..=count)
        .filter_map(|n| {
            let a = harmonic_amplitude(shape, n);
            if a == 0.0 {
                return None;
            }
            let sign = match shape {
                HarmonicShape::Triangle if ((n - 1) / 2) % 2 != 0 => -1.0,
                HarmonicShape::Sawtooth if n % 2 == 0 => -1.0,
                _ => 1.0,
            };
            Some(sign * a * (2.0 * PI * f64::from(n) * phase).sin())
        })
        .sum()
}

/// How much a 2-pole (12 dB/oct) low-pass at `cutoff_harmonic` lets harmonic `n` through.
pub fn low_pass_gain(n: f64, cutoff_harmonic: f64) -> f64 {
    let r = n / cutoff_harmonic.max(1e-6);
    1.0 / (1.0 + r.powi(4)).sqrt()
}

/// Beat frequency of two tones.
pub fn beat_hz(f1: f64, f2: f64) -> f64 {
    (f1 - f2).abs()
}

/// Amplitude envelope of two equal sines at `f1` and `f2` at time `t`: |cos(π·Δf·t)|.
pub fn beat_envelope(f1: f64, f2: f64, t: f64) -> f64 {
    (PI * (f2 - f1) * t).cos().abs()
}

/// Frequencies of `voices` unison copies spread ±`spread_cents` around `hz`.
pub fn unison_frequencies(hz: f64, voices: u32, spread_cents: f64) -> Vec<f64> {
    if voices <= 1 {
        return vec![hz];
    }
    let last = f64::from(voices - 1);
    (0..voices).map(|i| hz * 2f64.powf(((f64::from(i) / last) * 2.0 - 1.0) * spread_cents / 1200.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::HarmonicShape::{Sawtooth, Sine, Square, Triangle};
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    #[test]
    fn harmonic_series_match_the_ideal_waveforms() {
        assert_eq!(harmonic_series(Sawtooth, 5), [1.0, 1.0 / 2.0, 1.0 / 3.0, 1.0 / 4.0, 1.0 / 5.0]);
        assert_eq!(harmonic_series(Square, 6), [1.0, 0.0, 1.0 / 3.0, 0.0, 1.0 / 5.0, 0.0]);
        assert_eq!(harmonic_series(Triangle, 6), [1.0, 0.0, 1.0 / 9.0, 0.0, 1.0 / 25.0, 0.0]);
        assert_eq!(harmonic_series(Sine, 4), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(harmonic_amplitude(Sine, 1), 1.0);
    }

    #[test]
    fn the_additive_sum_builds_the_waveform() {
        assert!(additive_sample(Square, 0.25, 400) > 0.0);
        assert!(additive_sample(Square, 0.75, 400) < 0.0);
        assert!((additive_sample(Square, 0.25, 400) + additive_sample(Square, 0.75, 400)).abs() < 1e-6);
        let saw_a = additive_sample(Sawtooth, 0.25, 800);
        let saw_b = additive_sample(Sawtooth, 0.5, 800);
        assert!(saw_a / if saw_b == 0.0 { 1.0 } else { saw_b.abs() } > 1.0);
        assert!(additive_sample(Triangle, 0.25, 64).abs() > additive_sample(Triangle, 0.125, 64).abs());
        assert!((additive_sample(Triangle, 0.25, 64) + additive_sample(Triangle, 0.75, 64)).abs() < 1e-6);
    }

    #[test]
    fn low_pass_cuts_at_12_db_per_octave() {
        assert!(low_pass_gain(1.0, 8.0) > 0.99);
        assert!((low_pass_gain(8.0, 8.0) - FRAC_1_SQRT_2).abs() < 1e-6);
        assert!(low_pass_gain(32.0, 8.0) < 0.07);
        assert!(low_pass_gain(16.0, 8.0) / low_pass_gain(32.0, 8.0) > 3.5);
    }

    #[test]
    fn beats_at_the_difference_frequency() {
        assert_eq!(beat_hz(440.0, 442.0), 2.0);
        assert_eq!(beat_envelope(440.0, 442.0, 0.0), 1.0);
        assert!(beat_envelope(440.0, 442.0, 0.25).abs() < 1e-6);
        assert!((beat_envelope(440.0, 442.0, 0.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn unison_copies_spread_symmetrically_in_cents() {
        let f = unison_frequencies(440.0, 5, 20.0);
        assert_eq!(f.len(), 5);
        assert!((f[2] - 440.0).abs() < 1e-9);
        assert!((1200.0 * (f[4] / 440.0).log2() - 20.0).abs() < 1e-9);
        assert!((1200.0 * (f[0] / 440.0).log2() + 20.0).abs() < 1e-9);
        assert_eq!(unison_frequencies(440.0, 1, 20.0), [440.0]);
    }
}
