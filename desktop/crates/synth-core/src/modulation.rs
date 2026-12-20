//! Modulation constants and shapes shared by the audio engine (`synth-dsp`) and the plots
//! (`viz::plots`), so what the plots draw is by construction what the engine does. Ports
//! `src/core/dsp/modulation.ts`.

use std::f64::consts::PI;

use crate::params::{LfoDestination, LfoShape};

/// Filter envelope at +100% sweeps this many cents (6 octaves).
pub const FILTER_ENV_CENTS: f64 = 6.0 * 1200.0;
/// Full LFO depth on the pitch gives ±2 semitones of vibrato.
pub const LFO_PITCH_CENTS: f64 = 200.0;
/// Full LFO depth on the cutoff sweeps ±4 octaves.
pub const LFO_CUTOFF_CENTS: f64 = 4800.0;
/// Tremolo swings between 1 − depth and 1 (the 0.5 is applied to an `(lfo − 1)` signal).
pub const LFO_AMP_SCALE: f64 = 0.5;
/// Pulse width moves ±0.45 around its set value, staying inside 5 to 95%.
pub const LFO_PULSE_WIDTH: f64 = 0.45;
/// Decay and release cover 60 dB of their distance in the stated time (the engine's RT60).
pub const LN_1000: f64 = 6.907_755_278_982_137;

/// Fixed staircase drawn for sample-and-hold, which is random in the engine.
pub const SH_STAIRCASE: [f64; 8] = [0.6, -0.3, 0.9, -0.8, 0.2, -0.5, 0.7, -0.1];

/// What full (100%) LFO depth means for each destination (`LFO_SCALE` in the TS).
pub const fn lfo_scale(destination: LfoDestination) -> f64 {
    match destination {
        LfoDestination::Pitch => LFO_PITCH_CENTS,
        LfoDestination::Cutoff => LFO_CUTOFF_CENTS,
        LfoDestination::Amp => LFO_AMP_SCALE,
        LfoDestination::PulseWidth => LFO_PULSE_WIDTH,
    }
}

/// LFO value (-1 to 1) at cycle position `phase`, matching the engine's waveforms: all start at
/// 0 except the square (+1), and the first half-cycle is positive. Sample-and-hold is random in
/// the engine, so this returns a fixed illustrative staircase for it.
pub fn lfo_value(shape: LfoShape, phase: f64) -> f64 {
    let p = phase - phase.floor();
    match shape {
        LfoShape::Sine => (2.0 * PI * p).sin(),
        LfoShape::Triangle if p < 0.25 => 4.0 * p,
        LfoShape::Triangle if p < 0.75 => 2.0 - 4.0 * p,
        LfoShape::Triangle => 4.0 * p - 4.0,
        LfoShape::Sawtooth if p < 0.5 => 2.0 * p,
        LfoShape::Sawtooth => 2.0 * p - 2.0,
        LfoShape::Square if p < 0.5 => 1.0,
        LfoShape::Square => -1.0,
        LfoShape::SampleHold => {
            let n = SH_STAIRCASE.len();
            SH_STAIRCASE[((p * n as f64).floor() as usize).min(n - 1)]
        }
    }
}

/// `(1 − s) + s·(velocity/127)`: sensitivity 0 ignores velocity, 1 is fully proportional.
pub fn velocity_scale(velocity: f64, sensitivity: f64) -> f64 {
    1.0 - sensitivity + sensitivity * (velocity / 127.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ln_1000_is_exact() {
        assert_eq!(LN_1000, 1000f64.ln());
    }

    #[test]
    fn velocity_scale_blends() {
        // Ported from envelope.test.ts "velocityScale".
        assert_eq!(velocity_scale(1.0, 0.0), 1.0);
        assert_eq!(velocity_scale(127.0, 1.0), 1.0);
        assert!((velocity_scale(64.0, 1.0) - 64.0 / 127.0).abs() < 1e-9);
        assert!((velocity_scale(0.0, 0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn lfo_scale_matches_the_ts_table() {
        assert_eq!(lfo_scale(LfoDestination::Pitch), 200.0);
        assert_eq!(lfo_scale(LfoDestination::Cutoff), 4800.0);
        assert_eq!(lfo_scale(LfoDestination::Amp), 0.5);
        assert_eq!(lfo_scale(LfoDestination::PulseWidth), 0.45);
    }
}
