//! ADSR envelope as an analytic model (plan R2.4, ports `src/audio/voice/envelope.ts`, T1.2).
//!
//! In the browser the model mirrored every `AudioParam` event it scheduled. Here the model *is*
//! the signal: [`Envelope::fill`] and [`Envelope::process`] write [`Envelope::value_at`] for each
//! sample, so the rendered output equals `value_at(t)` exactly. That gives us:
//!  - early release and retrigger from the current value (hold the value, truncate any ramp
//!    in progress, then start the next segment), with no `cancelAndHoldAtTime`;
//!  - stage and progress for the UI's envelope dots ([`Envelope::stage_at`]).
//!
//! Shapes: attack is linear; decay and release are exponential (`setTargetAtTime`) with the time
//! constant chosen so the stage covers 60 dB of its distance in the stated time (RT60).
//!
//! Segments live in a fixed array, so commands and rendering never allocate. Segments that are
//! fully in the past are dropped when rendering moves on, so `value_at` is exact for the current
//! block and anything later; for times long gone it may report 0.

use synth_core::contracts::{EnvPosition, EnvStage, SampleTime};
pub use synth_core::modulation::LN_1000;

use crate::process::Process;

/// The voice is considered silent (−90 dB) after this multiple of the release time.
pub const RELEASE_TAIL: f64 = 1.5;
/// Attack never shorter than this, to keep retriggers click-free.
pub const MIN_RAMP: f64 = 0.0005;
/// Most segments kept. A gate-on adds two and a gate-off one; old ones are pruned while rendering.
pub const MAX_SEGMENTS: usize = 16;

/// Times in seconds; sustain is a fraction (0 to 1) of the peak level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvelopeShape {
    pub attack: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

impl Default for EnvelopeShape {
    fn default() -> Self {
        Self { attack: 0.005, decay: 0.2, sustain: 0.8, release: 0.3 }
    }
}

/// One piece of the envelope, valid from `t0` until the next segment starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    /// Linear from `v0` at `t0` to `v1` at `t1`, then holds `v1`.
    Linear { stage: EnvStage, t0: f64, v0: f64, t1: f64, v1: f64 },
    /// Exponential approach from `v0` at `t0` towards `target`, time constant `tau` seconds.
    Target { stage: EnvStage, t0: f64, v0: f64, target: f64, tau: f64 },
}

impl Segment {
    pub fn t0(&self) -> f64 {
        match *self {
            Segment::Linear { t0, .. } | Segment::Target { t0, .. } => t0,
        }
    }

    pub fn stage(&self) -> EnvStage {
        match *self {
            Segment::Linear { stage, .. } | Segment::Target { stage, .. } => stage,
        }
    }

    fn value_at(&self, t: f64) -> f64 {
        match *self {
            Segment::Linear { t0, v0, t1, v1, .. } => {
                if t >= t1 {
                    v1
                } else {
                    v0 + (v1 - v0) * (t - t0) / (t1 - t0)
                }
            }
            Segment::Target { t0, v0, target, tau, .. } => target + (v0 - target) * (-(t - t0) / tau).exp(),
        }
    }
}

/// An ADSR envelope generator. Output is 0 to `peak`.
#[derive(Debug, Clone)]
pub struct Envelope {
    sample_rate: f64,
    segs: [Segment; MAX_SEGMENTS],
    len: usize,
    shape: EnvelopeShape,
    peak: f64,
    gate_on_time: f64,
    gate_off_time: Option<f64>,
}

impl Envelope {
    pub fn new(sample_rate: f64) -> Self {
        let zero = Segment::Linear { stage: EnvStage::Release, t0: 0.0, v0: 0.0, t1: 0.0, v1: 0.0 };
        Self {
            sample_rate,
            segs: [zero; MAX_SEGMENTS],
            len: 0,
            shape: EnvelopeShape::default(),
            peak: 1.0,
            gate_on_time: f64::NEG_INFINITY,
            gate_off_time: None,
        }
    }

    // Queries

    /// The envelope's value at audio time `t` (seconds). Rendering writes exactly this.
    pub fn value_at(&self, t: f64) -> f64 {
        self.seg_at(t).map_or(0.0, |s| s.value_at(t))
    }

    /// Stage, time in stage and level at `t`, for the UI's envelope dots.
    pub fn stage_at(&self, t: f64) -> EnvPosition {
        let level = self.value_at(t);
        let Some(s) = self.seg_at(t) else {
            return EnvPosition { stage: EnvStage::Release, elapsed: 0.0, level };
        };
        let elapsed = t - s.t0();
        if s.stage() == EnvStage::Decay {
            return if elapsed >= self.shape.decay {
                EnvPosition { stage: EnvStage::Sustain, elapsed: elapsed - self.shape.decay, level }
            } else {
                EnvPosition { stage: EnvStage::Decay, elapsed, level }
            };
        }
        EnvPosition { stage: s.stage(), elapsed, level }
    }

    pub fn is_gate_on(&self) -> bool {
        self.gate_off_time.is_none() && self.len > 0
    }

    /// Time at which the release has decayed to inaudibility, or `None` while the gate is on.
    pub fn end_time(&self) -> Option<f64> {
        self.gate_off_time.map(|t| t + self.shape.release * RELEASE_TAIL)
    }

    /// The shape used by the current (or next) gate.
    pub fn shape(&self) -> EnvelopeShape {
        self.shape
    }

    /// The segments currently modelled, oldest first.
    pub fn segments(&self) -> &[Segment] {
        &self.segs[..self.len]
    }

    // Commands

    /// Start (or restart) the envelope at `t`, from wherever it currently is. `peak` is
    /// velocity-scaled.
    pub fn gate_on(&mut self, t: f64, shape: EnvelopeShape, peak: f64) {
        let v0 = self.hold(t);
        self.shape = shape;
        self.peak = peak.max(1e-6);
        self.gate_on_time = t;
        self.gate_off_time = None;

        let attack =
            if v0 >= self.peak { 0.0 } else { MIN_RAMP.max(shape.attack * ((self.peak - v0) / self.peak)) };
        let t_a = t + attack;
        self.push(Segment::Linear { stage: EnvStage::Attack, t0: t, v0, t1: t_a, v1: self.peak });
        self.push_decay(t_a, self.peak);
    }

    /// Release from the current value at `t` (clamped to the gate-on time). Ignored when the gate
    /// is already off or was never on.
    pub fn gate_off(&mut self, t: f64) {
        if self.gate_off_time.is_some() || self.len == 0 {
            return;
        }
        let at = t.max(self.gate_on_time);
        let v0 = self.hold(at);
        let tau = self.shape.release / LN_1000;
        self.push(Segment::Target { stage: EnvStage::Release, t0: at, v0, target: 0.0, tau });
        self.gate_off_time = Some(at);
    }

    /// Live sustain change while held: glides to the new level over the decay time.
    pub fn set_sustain(&mut self, t: f64, sustain: f64) {
        self.shape.sustain = sustain;
        if !self.is_gate_on() {
            return;
        }
        // As in the TS: the last segment is normally the decay, so this branch rarely runs and a
        // change mid-attack truncates the attack and glides from there (the TS behaviour).
        if let Segment::Linear { t1, .. } = self.segs[self.len - 1]
            && t < t1
        {
            self.push_decay(t1, self.peak);
            return;
        }
        let v = self.hold(t);
        self.push_decay(t, v);
    }

    /// Update the shape used for the NEXT gate-on only (times); sustain is handled by
    /// [`Envelope::set_sustain`].
    pub fn set_shape(&mut self, shape: EnvelopeShape) {
        self.shape = shape;
    }

    /// Immediately silence (used when a voice is torn down).
    pub fn force_zero(&mut self, t: f64) {
        self.hold(t);
        self.push(Segment::Linear { stage: EnvStage::Release, t0: t, v0: 0.0, t1: t, v1: 0.0 });
    }

    // Rendering

    /// Write the value for each sample `t0 + i * dt` into `out`, then drop segments that are over.
    pub fn fill(&mut self, out: &mut [f32], t0: f64, dt: f64) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.value_at(t0 + i as f64 * dt) as f32;
        }
        self.prune(t0 + out.len() as f64 * dt);
    }

    /// Drop segments that ended before `t` (keeps the one active at `t`).
    pub fn prune(&mut self, t: f64) {
        let active = self.segments().iter().rposition(|s| s.t0() <= t);
        if let Some(i) = active
            && i > 0
        {
            self.segs.copy_within(i..self.len, 0);
            self.len -= i;
        }
    }

    // Internals

    fn push(&mut self, seg: Segment) {
        if self.len == MAX_SEGMENTS {
            // Full only if commands outrun rendering; the oldest segment is the least useful.
            self.segs.copy_within(1.., 0);
            self.len -= 1;
        }
        self.segs[self.len] = seg;
        self.len += 1;
    }

    fn retain(&mut self, keep: impl Fn(&Segment) -> bool) {
        let mut n = 0;
        for i in 0..self.len {
            if keep(&self.segs[i]) {
                self.segs[n] = self.segs[i];
                n += 1;
            }
        }
        self.len = n;
    }

    fn push_decay(&mut self, t0: f64, v0: f64) {
        let tau = self.shape.decay.max(MIN_RAMP) / LN_1000;
        let target = self.shape.sustain * self.peak;
        // The decay segment replaces any previous decay segment that started at or after t0.
        self.retain(|s| !(s.stage() == EnvStage::Decay && s.t0() >= t0));
        self.push(Segment::Target { stage: EnvStage::Decay, t0, v0, target, tau });
    }

    fn seg_at(&self, t: f64) -> Option<&Segment> {
        self.segments().iter().rev().find(|s| s.t0() <= t)
    }

    /// Pin the envelope at its current value from `t` on, discarding anything planned later.
    /// Returns that value. A ramp in progress at `t` is truncated to end there.
    fn hold(&mut self, t: f64) -> f64 {
        let v = self.value_at(t);
        self.retain(|s| s.t0() < t);
        if self.len > 0
            && let Segment::Linear { t1, v1, .. } = &mut self.segs[self.len - 1]
            && *t1 > t
        {
            *t1 = t;
            *v1 = v;
        }
        v
    }
}

impl Process for Envelope {
    fn process(&mut self, out: &mut [f32], start: SampleTime) {
        // Sample times as `frame / rate`, so a sample lands exactly on segment times like `i / SR`.
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.value_at((start.0 + i as u64) as f64 / self.sample_rate) as f32;
        }
        self.prune((start.0 + out.len() as u64) as f64 / self.sample_rate);
    }
}

#[cfg(test)]
mod tests {
    //! `envelope.test.ts`, ported case by case. The TS recorded the `AudioParam` calls; here the
    //! same facts are asserted on the modelled segments.
    use super::*;

    const SHAPE: EnvelopeShape = EnvelopeShape { attack: 0.1, decay: 0.2, sustain: 0.5, release: 0.4 };

    fn close(a: f64, b: f64, digits: i32) {
        assert!((a - b).abs() < 0.5 * 10f64.powi(-digits), "{a} is not close to {b} ({digits} digits)");
    }

    fn env() -> Envelope {
        Envelope::new(48000.0)
    }

    #[test]
    fn attacks_linearly_to_the_peak_then_decays_exponentially_to_sustain() {
        let mut e = env();
        e.gate_on(1.0, SHAPE, 1.0);
        assert_eq!(e.value_at(0.5), 0.0);
        assert_eq!(e.value_at(1.0), 0.0);
        close(e.value_at(1.05), 0.5, 9);
        close(e.value_at(1.1), 1.0, 9);
        // After the decay time, 60 dB of the (1 → 0.5) gap has been covered.
        close(e.value_at(1.1 + 0.2), 0.5 + 0.5 / 1000.0, 6);
        close(e.value_at(5.0), 0.5, 9);
    }

    #[test]
    fn release_falls_60_db_in_the_release_time() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        e.gate_off(2.0);
        let sustain = e.value_at(2.0);
        close(e.value_at(2.0 + 0.4), sustain / 1000.0, 6);
        close(e.end_time().unwrap(), 2.0 + 0.4 * RELEASE_TAIL, 9);
        assert!(e.value_at(e.end_time().unwrap()) < sustain * 4e-5);
    }

    #[test]
    fn early_release_during_attack_holds_the_partial_ramp_value() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        e.gate_off(0.05); // halfway up the attack
        close(e.value_at(0.05), 0.5, 9);
        close(e.value_at(0.050_000_1), 0.5, 5);
        // The partial ramp is kept, truncated at the release, and the release starts from it.
        let segs = e.segments();
        assert_eq!(segs.len(), 2);
        let Segment::Linear { t1, v1, .. } = segs[0] else { panic!("attack is linear") };
        close(v1, 0.5, 9);
        assert_eq!(t1, 0.05);
        assert!(matches!(segs[1], Segment::Target { stage: EnvStage::Release, t0, .. } if t0 == 0.05));
    }

    #[test]
    fn early_release_during_decay_is_continuous() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        let before = e.value_at(0.15);
        e.gate_off(0.15);
        close(e.value_at(0.15), before, 12);
        assert_eq!(e.stage_at(0.16).stage, EnvStage::Release);
    }

    #[test]
    fn retrigger_during_release_restarts_the_attack_from_the_current_level() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        e.gate_off(1.0);
        let mid = e.value_at(1.1);
        e.gate_on(1.1, SHAPE, 1.0);
        close(e.value_at(1.1), mid, 12);
        // Attack time scales with the remaining distance, so the slope matches a fresh attack.
        let expected_attack = 0.1 * (1.0 - mid);
        close(e.value_at(1.1 + expected_attack), 1.0, 9);
        assert!(e.is_gate_on());
        assert_eq!(e.end_time(), None);
    }

    #[test]
    fn retrigger_at_the_peak_does_not_attack_at_all() {
        let mut e = env();
        let s = EnvelopeShape { sustain: 1.0, ..SHAPE };
        e.gate_on(0.0, s, 1.0);
        e.gate_on(1.0, s, 1.0);
        close(e.value_at(1.0), 1.0, 9);
        close(e.value_at(1.0006), 1.0, 9);
    }

    #[test]
    fn scales_to_the_velocity_derived_peak() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 0.4);
        close(e.value_at(0.1), 0.4, 9);
        close(e.value_at(10.0), 0.2, 9); // sustain 0.5 × peak
    }

    #[test]
    fn live_sustain_change_glides_to_the_new_level() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        e.set_sustain(0.05, 0.2); // mid-attack
        close(e.value_at(0.05), 0.5, 9);
        close(e.value_at(10.0), 0.2, 9);
        e.set_sustain(5.0, 0.9); // in sustain
        close(e.value_at(5.0), 0.2, 6);
        close(e.value_at(20.0), 0.9, 6);
    }

    #[test]
    fn reports_stage_and_progress_for_the_ui() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        let p = e.stage_at(0.05);
        assert_eq!(p.stage, EnvStage::Attack);
        close(p.elapsed, 0.05, 12);
        assert_eq!(e.stage_at(0.2).stage, EnvStage::Decay);
        assert_eq!(e.stage_at(0.1 + 0.2 + 0.5).stage, EnvStage::Sustain);
        e.gate_off(3.0);
        assert_eq!(e.stage_at(3.1).stage, EnvStage::Release);
        close(e.stage_at(3.1).elapsed, 0.1, 9);
    }

    #[test]
    fn ignores_a_second_gate_off_and_a_gate_off_before_any_gate_on() {
        let mut e = env();
        e.gate_off(1.0);
        assert_eq!(e.segments(), &[]);
        assert_eq!(e.end_time(), None);
        e.gate_on(0.0, SHAPE, 1.0);
        e.gate_off(1.0);
        let before: Vec<Segment> = e.segments().to_vec();
        e.gate_off(2.0);
        assert_eq!(e.segments(), &before[..]);
        assert_eq!(e.end_time(), Some(1.0 + 0.4 * RELEASE_TAIL));
    }

    #[test]
    fn clamps_a_gate_off_scheduled_before_its_gate_on() {
        let mut e = env();
        e.gate_on(5.0, SHAPE, 1.0);
        e.gate_off(4.0);
        close(e.end_time().unwrap(), 5.0 + 0.4 * RELEASE_TAIL, 9);
    }

    #[test]
    fn uses_time_constants_of_release_over_ln_1000() {
        let mut e = env();
        e.gate_on(0.0, SHAPE, 1.0);
        e.gate_off(1.0);
        let Some(Segment::Target { tau, .. }) = e.segments().last().copied() else {
            panic!("release is a target")
        };
        close(tau, 0.4 / LN_1000, 12);
    }

    // envelope.audio.test.ts: the rendered signal against the model. In Rust the model is the
    // signal, so the comparison is exact, sample for sample.

    const SR: f64 = 48000.0;

    fn compare(seconds: f64, script: impl FnOnce(&mut Envelope)) -> Vec<f32> {
        let mut e = Envelope::new(SR);
        script(&mut e);
        let reference = e.clone();
        let out = crate::render::render(seconds, SR, &mut e);
        for (i, &v) in out.iter().enumerate() {
            assert_eq!(v, reference.value_at(i as f64 / SR) as f32, "sample {i}");
        }
        out
    }

    #[test]
    fn rendered_plain_note_equals_value_at() {
        compare(2.0, |e| {
            e.gate_on(0.1, SHAPE, 1.0);
            e.gate_off(1.0);
        });
    }

    #[test]
    fn rendered_early_release_mid_attack_equals_value_at() {
        let out = compare(1.5, |e| {
            e.gate_on(0.1, SHAPE, 1.0);
            e.gate_off(0.15);
        });
        assert!(out[(SR * 0.15) as usize] > 0.4); // held at ~0.5, did not collapse to 0
    }

    #[test]
    fn rendered_early_release_mid_decay_equals_value_at() {
        compare(1.5, |e| {
            e.gate_on(0.0, SHAPE, 0.8);
            e.gate_off(0.2);
        });
    }

    #[test]
    fn rendered_retriggers_equal_value_at() {
        compare(2.5, |e| {
            e.gate_on(0.0, SHAPE, 1.0);
            e.gate_off(0.5);
            e.gate_on(0.7, SHAPE, 1.0); // mid-release
            e.gate_on(0.73, SHAPE, 1.0); // mid-attack of the retrigger
            e.gate_off(1.5);
        });
    }

    #[test]
    fn rendered_live_sustain_changes_equal_value_at() {
        compare(3.0, |e| {
            e.gate_on(0.0, SHAPE, 1.0);
            e.set_sustain(0.05, 0.2);
            e.set_sustain(1.0, 0.9);
            e.gate_off(2.0);
        });
    }

    #[test]
    fn commands_between_blocks_render_continuously_and_match_value_at() {
        // As the engine does it: each command at the start of the block it falls in.
        let mut e = Envelope::new(SR);
        let mut out = vec![0.0f32; 128];
        let mut prev = 0.0f32;
        let cmds: [(u64, u8); 5] = [(10, 0), (40, 1), (55, 0), (57, 2), (120, 1)];
        for block in 0..300u64 {
            let start = block * 128;
            for &(b, kind) in &cmds {
                if b == block {
                    let t = start as f64 / SR;
                    match kind {
                        0 => e.gate_on(t, SHAPE, 1.0),
                        1 => e.gate_off(t),
                        _ => e.set_sustain(t, 0.9),
                    }
                }
            }
            let mut expected = [0.0f32; 128];
            for (i, x) in expected.iter_mut().enumerate() {
                *x = e.value_at((start + i as u64) as f64 / SR) as f32;
            }
            e.process(&mut out, SampleTime(start));
            for (&v, &x) in out.iter().zip(&expected) {
                assert_eq!(v, x);
                assert!((v - prev).abs() < 0.03, "step at block {block}");
                prev = v;
            }
        }
        assert!(e.segments().len() <= 2, "old segments are pruned");
    }

    #[test]
    fn timing_attack_peak_and_60_db_release_point_within_2_ms() {
        let out = compare(2.0, |e| {
            e.gate_on(0.2, EnvelopeShape { attack: 0.05, decay: 0.1, sustain: 1.0, release: 0.3 }, 1.0);
            e.gate_off(1.0);
        });
        let ms = |n: usize| n as f64 / SR * 1000.0;
        let peak = out.iter().position(|&v| v >= 0.999).unwrap();
        assert!((ms(peak) - 250.0).abs() < 2.0);
        let rel = out.iter().enumerate().position(|(i, &v)| i > SR as usize && v <= 0.001).unwrap();
        assert!((ms(rel) - 1300.0).abs() < 2.0);
    }
}
