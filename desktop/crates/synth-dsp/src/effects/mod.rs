//! Effects (plan R2.5, ports `src/audio/effects/` and `worklets/delay.worklet.js`, plan T1.6):
//! distortion → delay → track fader → post-fader reverb send into a shared [`ReverbHub`].
//!
//! Everything is stereo and processes in place (`left/right: &mut [f32]`). Parameter setters take
//! effect from the next processed sample; the real-time host splits blocks at command timestamps.
//! Anything that allocates (building a convolver) happens in constructors or
//! [`ReverbHub::attach`], never in `process`.

pub mod chain;
pub mod convolver;
pub mod delay;
pub mod distortion;
pub mod impulse;
pub mod reverb;
pub mod reverb_hub;

pub use chain::{ChainWithHub, EffectsChain, FX_PARAM_IDS, is_fx_param};
pub use convolver::{Convolver, PARTITION};
pub use delay::{Delay, MAX_DELAY_S, MAX_FEEDBACK, StereoDelay};
pub use distortion::{Distortion, DistortionSettings};
pub use impulse::{IMPULSE_SPECS, ImpulseSpec, TAIL_FACTOR, generate_impulse, measure_rt60, spec};
pub use reverb::ReverbSend;
pub use reverb_hub::{ReverbHub, ReverbPort};

use synth_core::contracts::engine::smoothing::RAMP_MS;
use synth_core::params::Division;

/// Largest block `process` accepts on the reverb path (scratch buffers are this long).
pub const MAX_BLOCK: usize = 4096;

/// Time constant giving a ~15 ms ramp for bypass / mix moves (`fx-common.ts` `RAMP_TC`).
pub const RAMP_TC: f64 = RAMP_MS / 1000.0 / 3.0;

/// Length of `division` in quarter-note beats: 1/1 = 4 … 1/32 = 0.125 (`modulation/rate.ts`).
pub fn division_beats(division: Division) -> f64 {
    let denominator = match division {
        Division::Whole => 1.0,
        Division::Half => 2.0,
        Division::Quarter => 4.0,
        Division::Eighth => 8.0,
        Division::Sixteenth => 16.0,
        Division::ThirtySecond => 32.0,
    };
    4.0 / denominator
}

/// Duration in seconds of `division` at `bpm` (synced delay time).
pub fn synced_seconds(bpm: f64, division: Division) -> f64 {
    60.0 / bpm * division_beats(division)
}

/// A per-sample exponential approach, equivalent to `AudioParam.setTargetAtTime` started now.
/// Snaps to the target once within 1e-6 (as Chromium does), so a bypassed path is bit-exact.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Glide {
    value: f64,
    target: f64,
    coeff: f64,
}

impl Glide {
    pub(crate) fn new(value: f64) -> Self {
        Self { value, target: value, coeff: 1.0 }
    }

    /// Glide towards `target` with time constant `tc` seconds, or jump if `immediate`.
    pub(crate) fn set(&mut self, target: f64, tc: f64, sample_rate: f64, immediate: bool) {
        self.target = target;
        if immediate || tc <= 0.0 {
            self.value = target;
        } else {
            self.coeff = 1.0 - (-1.0 / (tc * sample_rate)).exp();
        }
    }

    #[inline]
    pub(crate) fn next(&mut self) -> f64 {
        if self.value != self.target {
            self.value += (self.target - self.value) * self.coeff;
            if (self.target - self.value).abs() < 1e-6 {
                self.value = self.target;
            }
        }
        self.value
    }

    pub(crate) fn value(&self) -> f64 {
        self.value
    }

    pub(crate) fn settled_at(&self, v: f64) -> bool {
        self.value == v && self.target == v
    }
}

#[cfg(test)]
mod tests;
