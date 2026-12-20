//! One oscillator position in a voice (A, B or sub). Owns the crossfade that makes waveform
//! changes click-free: a new oscillator fades in while the old one fades out, then the old one
//! stops (ports `voice/osc-slot.ts`).

use synth_core::params::{SubWaveform, Waveform, WaveformOrOff};

use super::oscillator::{OscShape, Oscillator};
use crate::param::SmoothedParam;
use crate::process::BLOCK;

/// Crossfade length for waveform swaps, seconds.
pub const XFADE_S: f64 = 0.01;
/// A faded-out oscillator stops this long after its fade ends (as in the JS slot).
const STOP_PAD_S: f64 = 0.005;
/// Oscillators a slot can hold at once: the current one plus those still fading out. A swap
/// with every instance busy cuts the oldest fading one.
pub const MAX_INSTANCES: usize = 4;

/// What a slot plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Off,
    Osc(OscShape),
}

impl From<OscShape> for SlotKind {
    fn from(shape: OscShape) -> Self {
        SlotKind::Osc(shape)
    }
}

impl From<Waveform> for OscShape {
    fn from(w: Waveform) -> Self {
        match w {
            Waveform::Sine => OscShape::Sine,
            Waveform::Triangle => OscShape::Triangle,
            Waveform::Sawtooth => OscShape::Sawtooth,
            Waveform::Square => OscShape::Square,
            Waveform::Pulse => OscShape::Pulse,
        }
    }
}

impl From<Waveform> for SlotKind {
    fn from(w: Waveform) -> Self {
        SlotKind::Osc(w.into())
    }
}

impl From<WaveformOrOff> for SlotKind {
    fn from(w: WaveformOrOff) -> Self {
        match w {
            WaveformOrOff::Off => SlotKind::Off,
            WaveformOrOff::Sine => SlotKind::Osc(OscShape::Sine),
            WaveformOrOff::Triangle => SlotKind::Osc(OscShape::Triangle),
            WaveformOrOff::Sawtooth => SlotKind::Osc(OscShape::Sawtooth),
            WaveformOrOff::Square => SlotKind::Osc(OscShape::Square),
            WaveformOrOff::Pulse => SlotKind::Osc(OscShape::Pulse),
        }
    }
}

impl From<SubWaveform> for SlotKind {
    fn from(w: SubWaveform) -> Self {
        match w {
            SubWaveform::Off => SlotKind::Off,
            SubWaveform::Sine => SlotKind::Osc(OscShape::Sine),
            SubWaveform::Square => SlotKind::Osc(OscShape::Square),
        }
    }
}

/// Per-sample inputs shared by every slot in a voice. Each slice covers the block being rendered.
#[derive(Debug, Clone, Copy)]
pub struct SlotInputs<'a> {
    /// The voice's pitch in Hz (note, master tune and glide), before the slot's own detune.
    pub pitch_hz: &'a [f32],
    /// Pitch modulation in cents (LFO → pitch), added to the slot's detune.
    pub pitch_mod_cents: Option<&'a [f32]>,
    /// Pulse-width modulation (fraction), added to the slot's pulse width.
    pub pw_mod: Option<&'a [f32]>,
}

#[derive(Debug, Clone)]
struct Instance {
    osc: Oscillator,
    /// Crossfade gain.
    gain: SmoothedParam,
    start: f64,
    stop: f64,
    active: bool,
}

/// An oscillator slot. Times are audio-clock seconds; `process` is given the time of `out[0]`.
#[derive(Debug, Clone)]
pub struct OscSlot {
    kind: SlotKind,
    sample_rate: f64,
    started: bool,
    start_time: f64,
    detune_cents: f64,
    pulse_width: f64,
    detune: SmoothedParam,
    width: SmoothedParam,
    instances: [Instance; MAX_INSTANCES],
    current: Option<usize>,
    freq_buf: [f32; BLOCK],
    pw_buf: [f32; BLOCK],
    osc_buf: [f32; BLOCK],
    gain_buf: [f32; BLOCK],
}

impl OscSlot {
    pub fn new(kind: impl Into<SlotKind>, sample_rate: f64) -> Self {
        let idle = Instance {
            osc: Oscillator::new(OscShape::Sine, sample_rate),
            gain: SmoothedParam::new(1.0),
            start: 0.0,
            stop: f64::INFINITY,
            active: false,
        };
        let mut slot = Self {
            kind: SlotKind::Off,
            sample_rate,
            started: false,
            start_time: 0.0,
            detune_cents: 0.0,
            pulse_width: 0.5,
            detune: SmoothedParam::new(0.0),
            width: SmoothedParam::new(0.5),
            instances: std::array::from_fn(|_| idle.clone()),
            current: None,
            freq_buf: [0.0; BLOCK],
            pw_buf: [0.0; BLOCK],
            osc_buf: [0.0; BLOCK],
            gain_buf: [0.0; BLOCK],
        };
        slot.reset(kind.into());
        slot
    }

    /// Ready the slot for a new note playing `kind`: silent until [`OscSlot::start`], oscillator at
    /// phase 0, detune and pulse width at their last set values with no pending smoothing.
    pub fn reset(&mut self, kind: SlotKind) {
        for inst in &mut self.instances {
            inst.active = false;
        }
        self.started = false;
        self.start_time = 0.0;
        self.detune.set_value(self.detune_cents);
        self.width.set_value(self.pulse_width);
        self.kind = kind;
        self.current = match kind {
            SlotKind::Off => None,
            SlotKind::Osc(shape) => Some(self.build(shape, false, 0.0)),
        };
    }

    pub fn kind(&self) -> SlotKind {
        self.kind
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    /// True while any oscillator can still sound (started and not past its stop time).
    pub fn is_active(&self) -> bool {
        self.instances.iter().any(|i| i.active)
    }

    /// Start sounding at `when` (phase 0 at that sample). Only the first call counts.
    pub fn start(&mut self, when: f64) {
        if self.started {
            return;
        }
        self.started = true;
        self.start_time = when;
        if let Some(c) = self.current {
            self.instances[c].start = when;
        }
    }

    /// Change the waveform at `at`. Before the slot starts this swaps silently; once sounding, the
    /// new oscillator fades in over [`XFADE_S`] while the old one fades out.
    pub fn set_kind(&mut self, kind: impl Into<SlotKind>, at: f64) {
        let kind = kind.into();
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        let old = self.current.take();
        if !self.started {
            if let Some(o) = old {
                self.instances[o].active = false;
            }
            if let SlotKind::Osc(shape) = kind {
                self.current = Some(self.build(shape, false, 0.0));
            }
            return;
        }
        let when = at.max(self.start_time);
        if let Some(o) = old {
            let inst = &mut self.instances[o];
            let from = inst.gain.value_at(when);
            inst.gain.cancel_scheduled_values(when);
            inst.gain.set_value_at_time(from, when);
            inst.gain.linear_ramp_to_value_at_time(0.0, when + XFADE_S);
            inst.stop = inst.stop.min(when + XFADE_S + STOP_PAD_S);
        }
        if let SlotKind::Osc(shape) = kind {
            self.current = Some(self.build(shape, true, when));
        }
    }

    /// Detune in cents. Once sounding it glides there (time constant `smooth_s / 3`); before, it
    /// jumps, so a note never starts with a pitch chirp.
    pub fn set_detune(&mut self, cents: f64, at: f64, smooth_s: f64) {
        self.detune_cents = cents;
        Self::smooth_to(&mut self.detune, self.started, cents, at, smooth_s);
    }

    /// Pulse width (fraction), smoothed like [`OscSlot::set_detune`]. Only pulse shapes use it.
    pub fn set_pulse_width(&mut self, width: f64, at: f64, smooth_s: f64) {
        self.pulse_width = width;
        Self::smooth_to(&mut self.width, self.started, width, at, smooth_s);
    }

    /// Stop every oscillator at `when`.
    pub fn stop(&mut self, when: f64) {
        for inst in self.instances.iter_mut().filter(|i| i.active) {
            inst.stop = inst.stop.min(when);
        }
    }

    /// Render into `out` (overwriting it); `t0` is the audio time of `out[0]`. Input slices must
    /// be at least `out.len()` long.
    pub fn process(&mut self, inputs: SlotInputs<'_>, out: &mut [f32], t0: f64) {
        out.fill(0.0);
        if !self.started || !self.is_active() {
            return;
        }
        let dt = 1.0 / self.sample_rate;
        for (k, chunk) in out.chunks_mut(BLOCK).enumerate() {
            let off = k * BLOCK;
            let n = chunk.len();
            let tc = t0 + off as f64 * dt;
            self.fill_inputs(&inputs, off, n, tc, dt);
            for inst in self.instances.iter_mut().filter(|i| i.active) {
                let from = sample_index(inst.start, tc, dt, n);
                let to = sample_index(inst.stop, tc, dt, n);
                if to < n {
                    inst.active = false;
                }
                if from >= to {
                    continue;
                }
                let gain = &mut self.gain_buf[..n];
                inst.gain.fill(gain, tc, dt);
                let osc = &mut self.osc_buf[from..to];
                inst.osc.process(&self.freq_buf[from..to], Some(&self.pw_buf[from..to]), osc);
                for ((o, &s), &g) in chunk[from..to].iter_mut().zip(osc.iter()).zip(&gain[from..to]) {
                    *o += s * g;
                }
            }
        }
        if let Some(c) = self.current
            && !self.instances[c].active
        {
            self.current = None;
        }
    }

    fn fill_inputs(&mut self, inputs: &SlotInputs<'_>, off: usize, n: usize, tc: f64, dt: f64) {
        let freq = &mut self.freq_buf[..n];
        self.detune.fill(freq, tc, dt);
        let pitch = &inputs.pitch_hz[off..off + n];
        match inputs.pitch_mod_cents {
            Some(m) => {
                for ((f, &p), &c) in freq.iter_mut().zip(pitch).zip(&m[off..off + n]) {
                    *f = p * ((*f + c) / 1200.0).exp2();
                }
            }
            None => {
                for (f, &p) in freq.iter_mut().zip(pitch) {
                    *f = p * (*f / 1200.0).exp2();
                }
            }
        }
        let pw = &mut self.pw_buf[..n];
        self.width.fill(pw, tc, dt);
        if let Some(m) = inputs.pw_mod {
            for (w, &d) in pw.iter_mut().zip(&m[off..off + n]) {
                *w += d;
            }
        }
    }

    fn smooth_to(p: &mut SmoothedParam, started: bool, value: f64, at: f64, smooth_s: f64) {
        if started {
            // `SmoothedParam::prune` never folds a target curve, so repeated knob moves would pile
            // up events. Settle the curve at `at` first (exact from `at` on; before it the value
            // is held, a difference far below one smoothing step).
            let from = p.value_at(at);
            p.set_value(from);
            p.set_target_at_time(value, at, smooth_s / 3.0);
        } else {
            p.set_value(value);
        }
    }

    /// Claim an instance for a new oscillator. Prefers an idle one; otherwise cuts the fading one
    /// that ends first.
    fn build(&mut self, shape: OscShape, fade_in: bool, when: f64) -> usize {
        let i = self.instances.iter().position(|i| !i.active).unwrap_or_else(|| {
            let mut best = 0;
            for (j, inst) in self.instances.iter().enumerate() {
                if Some(j) != self.current && inst.stop < self.instances[best].stop {
                    best = j;
                }
            }
            best
        });
        let inst = &mut self.instances[i];
        inst.osc.set_shape(shape);
        inst.osc.reset();
        inst.start = when;
        inst.stop = f64::INFINITY;
        inst.active = true;
        if fade_in {
            inst.gain.set_value(0.0);
            inst.gain.set_value_at_time(0.0, when);
            inst.gain.linear_ramp_to_value_at_time(1.0, when + XFADE_S);
        } else {
            inst.gain.set_value(1.0);
        }
        i
    }
}

/// First sample index in a block starting at `tc` whose time is at or after `t`, in `0..=n`.
/// A small tolerance keeps times that fall on a sample from rounding to the next one.
fn sample_index(t: f64, tc: f64, dt: f64, n: usize) -> usize {
    if t == f64::INFINITY {
        return n;
    }
    let i = ((t - tc) / dt - 1e-6).ceil();
    if i <= 0.0 { 0 } else { (i as usize).min(n) }
}
