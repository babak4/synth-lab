//! One band-limited oscillator, driven by a per-sample frequency buffer.

use std::f64::consts::TAU;

use super::blep::{poly_blamp, poly_blep};

/// Chromium peak-normalises its built-in band-limited sawtooth (2047 partials sum to a Gibbs peak
/// of 1.1785), so the native saw plays at this fraction of ±1. Matching it keeps presets' levels.
pub const SAW_LEVEL: f32 = 0.848_54;
/// The same normalisation for the native square (Gibbs peak 1.1790).
pub const SQUARE_LEVEL: f32 = 0.848_19;

/// Pulse widths closer than this to 0 or 1 never reach the output (two edges per sample).
const MIN_EDGE_GAP: f64 = 2.0;

/// Waveforms an [`Oscillator`] can play (the registry's `Waveform` options).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscShape {
    Sine,
    Triangle,
    Sawtooth,
    Square,
    /// Variable-width pulse: the pulse worklet's polyBLEP algorithm, flat-topped ±1.
    Pulse,
}

/// A phase accumulator plus a waveform. Phase is in cycles, `[0, 1)`, kept in `f64` so long notes
/// stay in tune.
#[derive(Debug, Clone)]
pub struct Oscillator {
    shape: OscShape,
    phase: f64,
    inv_sample_rate: f64,
    nyquist: f64,
}

impl Oscillator {
    pub fn new(shape: OscShape, sample_rate: f64) -> Self {
        Self { shape, phase: 0.0, inv_sample_rate: 1.0 / sample_rate, nyquist: sample_rate / 2.0 }
    }

    pub fn shape(&self) -> OscShape {
        self.shape
    }

    /// Change the waveform without a crossfade, keeping the phase (use [`super::OscSlot`] for
    /// click-free swaps).
    pub fn set_shape(&mut self, shape: OscShape) {
        self.shape = shape;
    }

    /// Phase in cycles, `[0, 1)`.
    pub fn phase(&self) -> f64 {
        self.phase
    }

    pub fn set_phase(&mut self, phase: f64) {
        self.phase = phase.rem_euclid(1.0);
    }

    /// Back to phase 0 (note start).
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// Render `out.len()` samples. `freq` is Hz per sample (negative runs as its absolute value,
    /// like the worklet; capped at Nyquist). `pulse_width` is the pulse's duty cycle per sample
    /// (fraction, ignored by other shapes; `None` means 0.5). Both slices must be at least as long
    /// as `out`.
    pub fn process(&mut self, freq: &[f32], pulse_width: Option<&[f32]>, out: &mut [f32]) {
        let freq = &freq[..out.len()];
        match self.shape {
            OscShape::Sine => self.run(freq, out, |p, _| (TAU * p).sin()),
            OscShape::Sawtooth => self.run(freq, out, |p, dt| {
                // Web Audio's saw is 0 at phase 0 and falls from +1 to −1 at phase 0.5.
                let t = wrap(p + 0.5);
                (2.0 * t - 1.0 - poly_blep(t, dt)) * f64::from(SAW_LEVEL)
            }),
            OscShape::Square => self.run(freq, out, |p, dt| pulse(p, 0.5, dt) * f64::from(SQUARE_LEVEL)),
            OscShape::Triangle => self.run(freq, out, |p, dt| {
                let naive = if p < 0.25 {
                    4.0 * p
                } else if p < 0.75 {
                    2.0 - 4.0 * p
                } else {
                    4.0 * p - 4.0
                };
                // Slope changes by ∓8 per cycle (∓8·dt per sample) at the peak and the trough.
                naive + 8.0 * dt * (poly_blamp(wrap(p - 0.75), dt) - poly_blamp(wrap(p - 0.25), dt))
            }),
            OscShape::Pulse => {
                let mut phase = self.phase;
                for (i, (o, &f)) in out.iter_mut().zip(freq).enumerate() {
                    let dt = self.dt(f);
                    let w = pulse_width.map_or(0.5, |pw| f64::from(pw[i]));
                    // Keep both edges at least one sample apart so corrections never overlap.
                    let gap = dt * MIN_EDGE_GAP;
                    let w = if w < gap { gap } else { w.min(1.0 - gap) };
                    *o = pulse(phase, w, dt) as f32;
                    phase = advance(phase, dt);
                }
                self.phase = phase;
            }
        }
    }

    #[inline]
    fn dt(&self, f: f32) -> f64 {
        f64::from(f).abs().min(self.nyquist) * self.inv_sample_rate
    }

    #[inline]
    fn run(&mut self, freq: &[f32], out: &mut [f32], wave: impl Fn(f64, f64) -> f64) {
        let mut phase = self.phase;
        for (o, &f) in out.iter_mut().zip(freq) {
            let dt = self.dt(f);
            *o = wave(phase, dt) as f32;
            phase = advance(phase, dt);
        }
        self.phase = phase;
    }
}

/// The worklet's pulse: rising edge at phase 0, falling edge at `w`.
#[inline]
fn pulse(phase: f64, w: f64, dt: f64) -> f64 {
    let v = if phase < w { 1.0 } else { -1.0 };
    v + poly_blep(phase, dt) - poly_blep(wrap(phase - w), dt)
}

#[inline]
fn wrap(p: f64) -> f64 {
    if p >= 1.0 {
        p - 1.0
    } else if p < 0.0 {
        p + 1.0
    } else {
        p
    }
}

#[inline]
fn advance(phase: f64, dt: f64) -> f64 {
    let p = phase + dt;
    if p >= 1.0 { p - 1.0 } else { p }
}
