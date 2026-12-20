//! TEMP until R2.x merged: minimal stand-ins for the oscillator (R2.2), filter (R2.3), envelope
//! and LFO (R2.4), so the voice and engine compile and their tests run before the real units are
//! merged. Every item here is replaced by the sibling module and this file is then deleted.
#![allow(clippy::many_single_char_names, clippy::manual_midpoint)]

use synth_core::contracts::{EnvPosition, EnvStage};
use synth_core::params::LfoShape;
use synth_core::viz::plots::LN_1000;

// ─── envelope (TEMP until R2.4 merged) ───────────────────────────────────────────────────────

pub const RELEASE_TAIL: f64 = 1.5;
const MIN_RAMP: f64 = 0.0005;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvShape {
    pub attack: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

#[derive(Debug, Clone, Copy)]
enum SegKind {
    Linear { t1: f64, v1: f64 },
    Target { target: f64, tau: f64 },
}

#[derive(Debug, Clone, Copy)]
struct Seg {
    kind: SegKind,
    stage: EnvStage,
    t0: f64,
    v0: f64,
}

const NO_SEG: Seg =
    Seg { kind: SegKind::Linear { t1: 0.0, v1: 0.0 }, stage: EnvStage::Release, t0: 0.0, v0: 0.0 };

/// TEMP until R2.4 merged: the analytic ADSR of `envelope.ts`, fixed capacity.
#[derive(Debug, Clone)]
pub struct Env {
    segs: [Seg; 4],
    len: usize,
    shape: EnvShape,
    peak: f64,
    gate_on_time: f64,
    gate_off: Option<f64>,
}

impl Env {
    pub fn new() -> Self {
        Self {
            segs: [NO_SEG; 4],
            len: 0,
            shape: EnvShape { attack: 0.005, decay: 0.2, sustain: 0.8, release: 0.3 },
            peak: 1.0,
            gate_on_time: f64::NEG_INFINITY,
            gate_off: None,
        }
    }

    fn seg_at(&self, t: f64) -> Option<&Seg> {
        self.segs[..self.len].iter().rev().find(|s| s.t0 <= t)
    }

    pub fn value_at(&self, t: f64) -> f64 {
        match self.seg_at(t) {
            None => 0.0,
            Some(&Seg { kind: SegKind::Linear { t1, v1 }, t0, v0, .. }) => {
                if t >= t1 {
                    v1
                } else {
                    v0 + (v1 - v0) * (t - t0) / (t1 - t0)
                }
            }
            Some(&Seg { kind: SegKind::Target { target, tau }, t0, v0, .. }) => {
                target + (v0 - target) * (-(t - t0) / tau).exp()
            }
        }
    }

    pub fn stage_at(&self, t: f64) -> EnvPosition {
        let level = self.value_at(t);
        match self.seg_at(t) {
            None => EnvPosition { stage: EnvStage::Release, elapsed: 0.0, level },
            Some(s) if s.stage == EnvStage::Decay => {
                let elapsed = t - s.t0;
                if elapsed >= self.shape.decay {
                    EnvPosition { stage: EnvStage::Sustain, elapsed: elapsed - self.shape.decay, level }
                } else {
                    EnvPosition { stage: EnvStage::Decay, elapsed, level }
                }
            }
            Some(s) => EnvPosition { stage: s.stage, elapsed: t - s.t0, level },
        }
    }

    pub fn is_gate_on(&self) -> bool {
        self.gate_off.is_none() && self.len > 0
    }

    pub fn end_time(&self) -> Option<f64> {
        self.gate_off.map(|t| t + self.shape.release * RELEASE_TAIL)
    }

    pub fn reset(&mut self) {
        *self = Self { shape: self.shape, ..Self::new() };
    }

    pub fn gate_on(&mut self, t: f64, shape: EnvShape, peak: f64) {
        let v0 = self.hold(t);
        self.shape = shape;
        self.peak = peak.max(1e-6);
        self.gate_on_time = t;
        self.gate_off = None;
        let attack =
            if v0 >= self.peak { 0.0 } else { MIN_RAMP.max(shape.attack * ((self.peak - v0) / self.peak)) };
        let ta = t + attack;
        self.push(Seg {
            kind: SegKind::Linear { t1: ta, v1: self.peak },
            stage: EnvStage::Attack,
            t0: t,
            v0,
        });
        self.push_decay(ta, self.peak);
    }

    pub fn gate_off(&mut self, t: f64) {
        if self.gate_off.is_some() || self.len == 0 {
            return;
        }
        let at = t.max(self.gate_on_time);
        let v0 = self.hold(at);
        let tau = self.shape.release / LN_1000;
        self.push(Seg { kind: SegKind::Target { target: 0.0, tau }, stage: EnvStage::Release, t0: at, v0 });
        self.gate_off = Some(at);
    }

    pub fn set_sustain(&mut self, t: f64, sustain: f64) {
        self.shape.sustain = sustain;
        if !self.is_gate_on() {
            return;
        }
        let v = self.hold(t);
        self.push_decay(t, v);
    }

    pub fn set_shape(&mut self, shape: EnvShape) {
        self.shape = shape;
    }

    fn push(&mut self, s: Seg) {
        if self.len == self.segs.len() {
            self.segs.copy_within(1.., 0);
            self.len -= 1;
        }
        self.segs[self.len] = s;
        self.len += 1;
    }

    fn push_decay(&mut self, t0: f64, v0: f64) {
        let tau = self.shape.decay.max(MIN_RAMP) / LN_1000;
        let target = self.shape.sustain * self.peak;
        let mut n = 0;
        for i in 0..self.len {
            let s = self.segs[i];
            if !(s.stage == EnvStage::Decay && s.t0 >= t0) {
                self.segs[n] = s;
                n += 1;
            }
        }
        self.len = n;
        self.push(Seg { kind: SegKind::Target { target, tau }, stage: EnvStage::Decay, t0, v0 });
    }

    fn hold(&mut self, t: f64) -> f64 {
        let v = self.value_at(t);
        while self.len > 0 && self.segs[self.len - 1].t0 >= t {
            self.len -= 1;
        }
        if self.len > 0 {
            let last = &mut self.segs[self.len - 1];
            if let SegKind::Linear { t1, v1 } = &mut last.kind
                && *t1 > t
            {
                *t1 = t;
                *v1 = v;
            }
            self.segs[0] = self.segs[self.len - 1];
            self.len = 1;
        }
        v
    }
}

// ─── oscillator and noise (TEMP until R2.2 merged) ───────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscKind {
    Off,
    Sine,
    Triangle,
    Sawtooth,
    Square,
    Pulse,
}

/// TEMP until R2.2 merged: naive (aliasing) phase oscillator.
#[derive(Debug, Clone)]
pub struct Osc {
    pub kind: OscKind,
    phase: f64,
}

impl Osc {
    pub fn new(kind: OscKind) -> Self {
        Self { kind, phase: 0.0 }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// One sample at `hz`, advancing the phase.
    pub fn next(&mut self, hz: f64, pw: f64, sr: f64) -> f64 {
        let p = self.phase;
        self.phase = (p + hz / sr).rem_euclid(1.0);
        match self.kind {
            OscKind::Off => 0.0,
            OscKind::Sine => (std::f64::consts::TAU * p).sin(),
            OscKind::Triangle => {
                if p < 0.25 {
                    4.0 * p
                } else if p < 0.75 {
                    2.0 - 4.0 * p
                } else {
                    4.0 * p - 4.0
                }
            }
            OscKind::Sawtooth => {
                if p < 0.5 {
                    2.0 * p
                } else {
                    2.0 * p - 2.0
                }
            }
            OscKind::Square => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            OscKind::Pulse => {
                if p < pw.clamp(0.01, 0.99) {
                    1.0
                } else {
                    -1.0
                }
            }
        }
    }
}

/// TEMP until R2.2 merged: xorshift white noise.
#[derive(Debug, Clone)]
pub struct Noise(u32);

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    pub fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}

// ─── filter (TEMP until R2.3 merged) ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    Lowpass,
    Highpass,
    Bandpass,
    Notch,
}

/// TEMP until R2.3 merged: RBJ biquad; `q` is linear (Web Audio's dB Q for low/high-pass is
/// `20·log10(q)`, which gives the same alpha).
#[derive(Debug, Clone)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    pub fn new() -> Self {
        Self { b: [1.0, 0.0, 0.0], a: [0.0, 0.0], x: [0.0; 2], y: [0.0; 2] }
    }

    pub fn reset(&mut self) {
        self.x = [0.0; 2];
        self.y = [0.0; 2];
    }

    pub fn set(&mut self, kind: FilterKind, hz: f64, q: f64, sr: f64) {
        let f = hz.clamp(10.0, sr * 0.5 * 0.999);
        let w0 = std::f64::consts::TAU * f / sr;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q.max(0.01));
        let b = match kind {
            FilterKind::Lowpass => [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0],
            FilterKind::Highpass => [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
            FilterKind::Bandpass => [alpha, 0.0, -alpha],
            FilterKind::Notch => [1.0, -2.0 * c, 1.0],
        };
        let a0 = 1.0 + alpha;
        self.b = [b[0] / a0, b[1] / a0, b[2] / a0];
        self.a = [-2.0 * c / a0, (1.0 - alpha) / a0];
    }

    pub fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

// ─── LFO (TEMP until R2.4 merged) ────────────────────────────────────────────────────────────

/// TEMP until R2.4 merged: raw ±1 LFO with a phase accumulator.
#[derive(Debug, Clone)]
pub struct Lfo {
    shape: LfoShape,
    rate_hz: f64,
    phase: f64,
    held: f64,
    noise: Noise,
}

impl Lfo {
    pub fn new() -> Self {
        Self { shape: LfoShape::Sine, rate_hz: 4.0, phase: 0.0, held: 0.0, noise: Noise::new(0x1234_5678) }
    }

    pub fn set(&mut self, shape: LfoShape, rate_hz: f64) {
        self.shape = shape;
        self.rate_hz = rate_hz;
    }

    pub fn restart(&mut self) {
        self.phase = 0.0;
    }

    pub fn phase(&self) -> f64 {
        self.phase
    }

    pub fn render(&mut self, out: &mut [f32], sr: f64) {
        for o in out {
            let p = self.phase;
            let next = p + self.rate_hz / sr;
            if next >= 1.0 || p == 0.0 {
                self.held = self.noise.next();
            }
            self.phase = next.rem_euclid(1.0);
            *o = match self.shape {
                LfoShape::SampleHold => self.held,
                shape => synth_core::viz::plots::lfo_value(shape, p),
            } as f32;
        }
    }
}
