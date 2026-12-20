//! Tuning helpers (ports `tuning.ts` and the voice's `applyTuning`). Pitch offsets are cents, so
//! they add; frequencies are Hz.

pub use synth_core::pitch::{ftom, mtof};

/// Frequency ratio of `cents`.
#[inline]
pub fn cents_to_ratio(cents: f64) -> f64 {
    (cents / 1200.0).exp2()
}

/// An oscillator's offset from the played note: octave, semitone and fine controls in cents.
pub fn osc_cents(octave: f64, semitone: f64, fine: f64) -> f64 {
    octave * 1200.0 + semitone * 100.0 + fine
}

/// The sub-oscillator follows oscillator A (`a_cents` from [`osc_cents`]) down `sub_octave`
/// octaves (−1 or −2).
pub fn sub_cents(a_cents: f64, sub_octave: f64) -> f64 {
    a_cents + sub_octave * 1200.0
}

/// Hz of MIDI `pitch` with A4 at `master_tune` Hz.
pub fn note_hz(pitch: f64, master_tune: f64) -> f64 {
    mtof(pitch, master_tune)
}

/// Multiply each frequency by the ratio of the matching `cents` (per-sample detune, for example
/// LFO pitch modulation). Slices must be the same length.
pub fn apply_cents(freq: &mut [f32], cents: &[f32]) {
    for (f, &c) in freq.iter_mut().zip(cents) {
        if c != 0.0 {
            *f *= (c / 1200.0).exp2();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_add_in_cents_and_master_tune_moves_a4() {
        assert_eq!(osc_cents(1.0, -2.0, 7.0), 1007.0);
        assert_eq!(sub_cents(osc_cents(0.0, 7.0, 0.0), -2.0), -1700.0);
        assert!((cents_to_ratio(1200.0) - 2.0).abs() < 1e-12);
        assert!((cents_to_ratio(-100.0) - 2f64.powf(-1.0 / 12.0)).abs() < 1e-12);
        assert_eq!(note_hz(69.0, 432.0), 432.0);
        assert!((note_hz(60.0, 440.0) - 261.625_565).abs() < 1e-5);
        let mut f = [440.0f32, 440.0];
        apply_cents(&mut f, &[0.0, 1200.0]);
        assert_eq!(f, [440.0, 880.0]);
    }
}
