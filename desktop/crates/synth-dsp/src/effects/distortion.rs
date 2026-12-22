//! Distortion (`distortion.ts`): drive → tanh soft clipper (4× oversampled, polyphase FIR up and
//! down) → tone low-pass (Butterworth, Web Audio biquad formulas), crossfaded against the dry
//! signal. Off = dry only, bit-transparent.

use synth_core::db::from_db;

use super::{Glide, RAMP_TC};

/// Gain compensation after clipping so drive does not simply get louder.
pub const POST_GAIN: f64 = 0.7;
/// Curve steepness; input is clamped to ±1 first, as `WaveShaperNode` does.
pub const CURVE_K: f64 = 3.0;
/// Glide time constant for drive and tone moves.
const PARAM_TC: f64 = 0.01 / 3.0;
/// Oversampling factor and FIR length (taps at the oversampled rate).
const FACTOR: usize = 4;
const TAPS: usize = 96;
const PER_PHASE: usize = TAPS / FACTOR;

/// The shaper curve: `tanh(k·x) / tanh(k)` on `x` clamped to ±1.
#[inline]
pub fn shape(x: f64) -> f64 {
    (CURVE_K * x.clamp(-1.0, 1.0)).tanh() / CURVE_K.tanh()
}

/// Settings in registry units: drive in dB, tone in Hz, mix as a fraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DistortionSettings {
    pub on: bool,
    pub drive_db: f64,
    pub tone_hz: f64,
    pub mix: f64,
}

impl Default for DistortionSettings {
    fn default() -> Self {
        Self { on: false, drive_db: 12.0, tone_hz: 8000.0, mix: 0.5 }
    }
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..50 {
        let f = x / (2.0 * f64::from(k));
        term *= f * f;
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

/// Kaiser-windowed sinc low-pass at the oversampled rate, cut at 0.45 × the base rate, unit DC gain.
fn design_fir() -> [f64; TAPS] {
    let fc = 0.45 / FACTOR as f64; // cycles per oversampled sample
    let beta = 8.0;
    let mid = (TAPS - 1) as f64 / 2.0;
    let mut h = [0.0; TAPS];
    for (n, v) in h.iter_mut().enumerate() {
        let t = n as f64 - mid;
        let sinc = if t == 0.0 {
            2.0 * fc
        } else {
            (2.0 * std::f64::consts::PI * fc * t).sin() / (std::f64::consts::PI * t)
        };
        let r = t / mid;
        *v = sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta);
    }
    let sum: f64 = h.iter().sum();
    for v in &mut h {
        *v /= sum;
    }
    h
}

/// Direct-form-I biquad with Web Audio's low-pass formula (Q given in dB).
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn lowpass(&mut self, hz: f64, q_db: f64, sample_rate: f64) {
        let f = hz / (sample_rate / 2.0);
        if f >= 1.0 {
            self.b = [1.0, 0.0, 0.0];
            self.a = [0.0, 0.0];
            return;
        }
        let w0 = std::f64::consts::PI * f.max(0.0);
        let alpha = w0.sin() / (2.0 * 10f64.powf(q_db / 20.0));
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        let b1 = (1.0 - cos) / a0;
        self.b = [b1 / 2.0, b1, b1 / 2.0];
        self.a = [-2.0 * cos / a0, (1.0 - alpha) / a0];
    }

    #[inline]
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }

    fn reset(&mut self) {
        self.x = [0.0; 2];
        self.y = [0.0; 2];
    }
}

/// One channel of the oversampled shaper and tone filter.
#[derive(Debug, Clone, Copy)]
struct Channel {
    up: [f64; PER_PHASE],
    /// The last [`TAPS`] shaped samples, newest first from `at`. Each is kept twice, [`TAPS`]
    /// apart, so they are always one slice: shifting them on every sample was the costliest copy
    /// in the engine (plan R8.4).
    down: [f64; 2 * TAPS],
    at: usize,
    tone: Biquad,
}

impl Channel {
    fn new() -> Self {
        Self { up: [0.0; PER_PHASE], down: [0.0; 2 * TAPS], at: 0, tone: Biquad::default() }
    }

    fn reset(&mut self) {
        self.up = [0.0; PER_PHASE];
        self.down = [0.0; 2 * TAPS];
        self.tone.reset();
    }

    /// Upsample by 4, shape, downsample by 4.
    #[inline]
    fn shape_oversampled(&mut self, h: &[f64; TAPS], x: f64) -> f64 {
        self.up.copy_within(0..PER_PHASE - 1, 1);
        self.up[0] = x;
        for p in 0..FACTOR {
            let mut acc = 0.0;
            for (k, &xk) in self.up.iter().enumerate() {
                acc += h[k * FACTOR + p] * xk;
            }
            self.at = if self.at == 0 { TAPS - 1 } else { self.at - 1 };
            let y = shape(acc * FACTOR as f64);
            self.down[self.at] = y;
            self.down[self.at + TAPS] = y;
        }
        dot(&self.down[self.at..self.at + TAPS], h)
    }
}

/// The sum of the products, in four running totals: one total makes every addition wait for the
/// one before it.
#[inline]
fn dot(a: &[f64], b: &[f64; TAPS]) -> f64 {
    let mut sums = [0.0; 4];
    for (a, b) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for i in 0..4 {
            sums[i] += a[i] * b[i];
        }
    }
    (sums[0] + sums[1]) + (sums[2] + sums[3])
}

/// Distortion effect; see the module docs.
#[derive(Debug, Clone)]
pub struct Distortion {
    sample_rate: f64,
    h: [f64; TAPS],
    ch: [Channel; 2],
    pre: Glide,
    tone_hz: Glide,
    wet: Glide,
    dry: Glide,
    settings: DistortionSettings,
    idle: bool,
}

impl Distortion {
    pub fn new(sample_rate: f64) -> Self {
        let mut d = Self {
            sample_rate,
            h: design_fir(),
            ch: [Channel::new(); 2],
            pre: Glide::new(0.5 * from_db(12.0)),
            tone_hz: Glide::new(8000.0),
            wet: Glide::new(0.0),
            dry: Glide::new(1.0),
            settings: DistortionSettings::default(),
            idle: true,
        };
        d.set(DistortionSettings::default(), true);
        d
    }

    pub fn settings(&self) -> DistortionSettings {
        self.settings
    }

    /// Apply settings; `immediate` sets values outright instead of gliding.
    pub fn set(&mut self, s: DistortionSettings, immediate: bool) {
        let sr = self.sample_rate;
        self.settings = s;
        // Drive is applied before the shaper; 0.5 leaves headroom for a ±2 voice sum.
        self.pre.set(0.5 * from_db(s.drive_db), PARAM_TC, sr, immediate);
        self.tone_hz.set(s.tone_hz, PARAM_TC, sr, immediate);
        self.wet.set(if s.on { s.mix } else { 0.0 }, RAMP_TC, sr, immediate);
        self.dry.set(if s.on { 1.0 - s.mix } else { 1.0 }, RAMP_TC, sr, immediate);
    }

    /// True while the wet path is fully closed (output is the input, bit for bit).
    pub fn is_bypassed(&self) -> bool {
        self.wet.settled_at(0.0) && self.dry.settled_at(1.0)
    }

    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.is_bypassed() {
            self.idle = true;
            return;
        }
        if self.idle {
            self.ch.iter_mut().for_each(Channel::reset);
            self.idle = false;
        }
        // Tone is k-rate: coefficients follow the glide once per block.
        let hz = self.tone_hz.value();
        for c in &mut self.ch {
            c.tone.lowpass(hz, -3.0103, self.sample_rate);
        }
        for _ in 0..left.len() {
            self.tone_hz.next();
        }
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let pre = self.pre.next();
            let wet = self.wet.next();
            let dry = self.dry.next();
            for (c, s) in self.ch.iter_mut().zip([&mut *l, &mut *r]) {
                let x = f64::from(*s);
                let shaped = c.shape_oversampled(&self.h, x * pre) * POST_GAIN;
                *s = (c.tone.tick(shaped) * wet + x * dry) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The oversampled shaper written plainly: shift both delay lines and sum in order. The one the
    /// audio thread runs must give the same samples.
    fn plain(h: &[f64; TAPS], up: &mut [f64; PER_PHASE], down: &mut [f64; TAPS], x: f64) -> f64 {
        up.copy_within(0..PER_PHASE - 1, 1);
        up[0] = x;
        for p in 0..FACTOR {
            let acc: f64 = up.iter().enumerate().map(|(k, &xk)| h[k * FACTOR + p] * xk).sum();
            down.copy_within(0..TAPS - 1, 1);
            down[0] = shape(acc * FACTOR as f64);
        }
        down.iter().zip(h).map(|(s, c)| s * c).sum()
    }

    #[test]
    fn the_oversampled_shaper_matches_the_plain_form() {
        let h = design_fir();
        let mut channel = Channel::new();
        let (mut up, mut down) = ([0.0; PER_PHASE], [0.0; TAPS]);
        let mut seed = 1u32;
        for round in 0..2 {
            for n in 0..5000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let x = (f64::from(seed) / f64::from(u32::MAX) - 0.5) * 3.0;
                let want = plain(&h, &mut up, &mut down, x);
                let got = channel.shape_oversampled(&h, x);
                assert!((got - want).abs() < 1e-12, "round {round}, sample {n}: {got} {want}");
            }
            // And again after a reset.
            channel.reset();
            (up, down) = ([0.0; PER_PHASE], [0.0; TAPS]);
        }
    }
}
