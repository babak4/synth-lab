//! Voice (ports `src/audio/voice/voice.ts`, plan T1.2): the full per-note signal chain.
//!
//! ```text
//!   pitch ──► oscA ──► mixA ┐
//!        ├──► oscB ──► mixB ┤
//!        ├──► sub  ──► mixS ┼─► filter ─► ampEnv ─► tremolo ─► out (steal fade)
//!   noise ─────────────► mixN ┘     ▲
//!   filterEnv ─► amount (cents) ────┤ cutoff offset in cents
//!   key tracking, LFO (cents) ──────┘
//! ```
//!
//! Voices live in the allocator's fixed pool and are reused: [`AllocVoice::start`] begins a new
//! life (new id, fresh state) and the voice ends itself once its retire time has been rendered.
//! Every patch parameter is pushed to every pool voice, so a voice that starts later already has
//! the current patch. Times are audio-clock seconds; the engine calls note methods at the exact
//! frame the command belongs to, so they always act on "now".
//!
//! Rendering ([`Voice::render`]) adds at most [`BLOCK`] frames into the caller's buffer and never
//! allocates. Filter coefficients are k-rate: computed once per call, as Web Audio does per
//! render quantum.

use std::sync::atomic::{AtomicU32, Ordering};

use synth_core::contracts::{Seconds, VoiceState};
use synth_core::params::{
    FilterType, LfoDestination, LfoShape, ParamId, PatchParams, SubWaveform, Waveform, WaveformOrOff,
};
use synth_core::pitch::mtof;
use synth_core::viz::plots::{FILTER_ENV_CENTS, LFO_CUTOFF_CENTS};

use crate::allocator::{AllocVoice, TriggerOpts};
use crate::param::SmoothedParam;
use crate::process::BLOCK;
// TEMP until R2.x merged: swap these for the real oscillator, filter, envelope and LFO.
use crate::stand_in::{Biquad, Env, EnvShape, FilterKind, Lfo, Noise, Osc, OscKind};

/// Pitch glide reaches about 99% of the way in the glide time.
const GLIDE_TAU_DIV: f64 = 4.6;
/// Time constant for live parameter changes (`setTargetAtTime(v, t, 0.01 / 3)`).
const SMOOTH: f64 = 0.01 / 3.0;
/// After a steal fade, the voice ends this much later.
const STEAL_TAIL: f64 = 0.002;

/// What full LFO depth means per destination (`LFO_SCALE` in `core/dsp/modulation.ts`).
pub const LFO_PITCH_CENTS: f64 = 200.0;
pub const LFO_AMP_SCALE: f64 = 0.5;
pub const LFO_PW_SCALE: f64 = 0.45;

/// `setTargetAtTime` for a change that happens now (`t` is the frame being rendered next): pins
/// the current value first, so the timeline holds one event however many changes arrive.
/// (`SmoothedParam::prune` keeps target curves, so plain `set_target_at_time` calls would pile up.)
fn retarget(p: &mut SmoothedParam, target: f64, t: f64, tau: f64) {
    p.set_value(p.value_at(t));
    p.set_target_at_time(target, t, tau);
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// `(1 − s) + s·velocity/127`: sensitivity 0 ignores velocity.
pub fn velocity_scale(velocity: u8, sensitivity: f64) -> f64 {
    1.0 - sensitivity + sensitivity * (f64::from(velocity) / 127.0)
}

fn kind_a(w: Waveform) -> OscKind {
    match w {
        Waveform::Sine => OscKind::Sine,
        Waveform::Triangle => OscKind::Triangle,
        Waveform::Sawtooth => OscKind::Sawtooth,
        Waveform::Square => OscKind::Square,
        Waveform::Pulse => OscKind::Pulse,
    }
}

fn kind_b(w: WaveformOrOff) -> OscKind {
    match w {
        WaveformOrOff::Off => OscKind::Off,
        WaveformOrOff::Sine => OscKind::Sine,
        WaveformOrOff::Triangle => OscKind::Triangle,
        WaveformOrOff::Sawtooth => OscKind::Sawtooth,
        WaveformOrOff::Square => OscKind::Square,
        WaveformOrOff::Pulse => OscKind::Pulse,
    }
}

fn kind_sub(w: SubWaveform) -> OscKind {
    match w {
        SubWaveform::Off => OscKind::Off,
        SubWaveform::Sine => OscKind::Sine,
        SubWaveform::Square => OscKind::Square,
    }
}

fn filter_kind(t: FilterType) -> FilterKind {
    match t {
        FilterType::Lowpass => FilterKind::Lowpass,
        FilterType::Highpass => FilterKind::Highpass,
        FilterType::Bandpass => FilterKind::Bandpass,
        FilterType::Notch => FilterKind::Notch,
    }
}

fn amp_shape(p: &PatchParams) -> EnvShape {
    EnvShape {
        attack: p.amp_env_attack,
        decay: p.amp_env_decay,
        sustain: p.amp_env_sustain,
        release: p.amp_env_release,
    }
}

fn filter_shape(p: &PatchParams) -> EnvShape {
    EnvShape {
        attack: p.filter_env_attack,
        decay: p.filter_env_decay,
        sustain: p.filter_env_sustain,
        release: p.filter_env_release,
    }
}

/// Per-sample control signals, filled once per render call.
#[derive(Debug, Clone)]
struct Scratch {
    hz: [f32; BLOCK],
    det_a: [f32; BLOCK],
    det_b: [f32; BLOCK],
    det_sub: [f32; BLOCK],
    pw_a: [f32; BLOCK],
    pw_b: [f32; BLOCK],
    mix_a: [f32; BLOCK],
    mix_b: [f32; BLOCK],
    mix_sub: [f32; BLOCK],
    mix_noise: [f32; BLOCK],
    out_gain: [f32; BLOCK],
    lfo: [f32; BLOCK],
}

impl Scratch {
    fn new() -> Self {
        let z = [0.0; BLOCK];
        Self {
            hz: z,
            det_a: z,
            det_b: z,
            det_sub: z,
            pw_a: z,
            pw_b: z,
            mix_a: z,
            mix_b: z,
            mix_sub: z,
            mix_noise: z,
            out_gain: z,
            lfo: z,
        }
    }
}

/// One note's signal chain. See the module docs.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct Voice {
    sample_rate: f64,
    params: PatchParams,
    id: u32,
    pitch: Option<u8>,
    velocity: u8,
    held: bool,
    /// Started and not yet ended.
    active: bool,
    triggered: bool,
    retire_at: Option<f64>,

    hz: SmoothedParam,
    det_a: SmoothedParam,
    det_b: SmoothedParam,
    det_sub: SmoothedParam,
    pw_a: SmoothedParam,
    pw_b: SmoothedParam,
    mix_a: SmoothedParam,
    mix_b: SmoothedParam,
    mix_sub: SmoothedParam,
    mix_noise: SmoothedParam,
    cutoff: SmoothedParam,
    q: SmoothedParam,
    key_track: SmoothedParam,
    env_amount: SmoothedParam,
    out_gain: SmoothedParam,

    amp_env: Env,
    filter_env: Env,
    osc_a: Osc,
    osc_b: Osc,
    sub: Osc,
    noise: Noise,
    filter: Biquad,
    filter_type: FilterKind,
    own_lfo: Lfo,
    uses_own_lfo: bool,
    scratch: Box<Scratch>,
}

impl Voice {
    /// An idle voice (reports itself ended) for the allocator's pool.
    pub fn new(params: &PatchParams, sample_rate: f64) -> Self {
        let p = *params;
        let mut v = Self {
            sample_rate,
            params: p,
            id: 0,
            pitch: None,
            velocity: 0,
            held: false,
            active: false,
            triggered: false,
            retire_at: None,
            hz: SmoothedParam::new(0.0),
            det_a: SmoothedParam::new(0.0),
            det_b: SmoothedParam::new(0.0),
            det_sub: SmoothedParam::new(0.0),
            pw_a: SmoothedParam::new(p.osc_a_pulse_width),
            pw_b: SmoothedParam::new(p.osc_b_pulse_width),
            mix_a: SmoothedParam::new(p.mix_osc_a),
            mix_b: SmoothedParam::new(p.mix_osc_b),
            mix_sub: SmoothedParam::new(p.mix_sub),
            mix_noise: SmoothedParam::new(p.mix_noise),
            cutoff: SmoothedParam::new(p.filter_cutoff),
            q: SmoothedParam::new(p.filter_resonance),
            key_track: SmoothedParam::new(0.0),
            env_amount: SmoothedParam::new(p.filter_env_amount * FILTER_ENV_CENTS),
            out_gain: SmoothedParam::new(1.0),
            amp_env: Env::new(),
            filter_env: Env::new(),
            osc_a: Osc::new(kind_a(p.osc_a_waveform)),
            osc_b: Osc::new(kind_b(p.osc_b_waveform)),
            sub: Osc::new(kind_sub(p.sub_waveform)),
            noise: Noise::new(1),
            filter: Biquad::new(),
            filter_type: filter_kind(p.filter_type),
            own_lfo: Lfo::new(),
            uses_own_lfo: false,
            scratch: Box::new(Scratch::new()),
        };
        v.reset_from_params();
        v
    }

    /// Stable for one life of the voice (a new note in a reused pool slot gets a new id).
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn pitch(&self) -> Option<u8> {
        self.pitch
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    /// True while the voice renders (started and not yet ended).
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether this voice runs its own (retriggered) LFO rather than the engine's shared one.
    pub fn uses_own_lfo(&self) -> bool {
        self.uses_own_lfo
    }

    /// 0 to 1 position of the voice's own LFO.
    pub fn own_lfo_phase(&self) -> f64 {
        self.own_lfo.phase()
    }

    /// UI snapshot at audio time `t`. `shared_lfo_phase` is used unless the voice has its own LFO.
    pub fn state(&self, t: f64, shared_lfo_phase: f64) -> VoiceState {
        VoiceState {
            id: self.id,
            pitch: self.pitch.unwrap_or(0),
            velocity: self.velocity,
            held: self.held,
            amp: self.amp_env.stage_at(t),
            filter: self.filter_env.stage_at(t),
            lfo_phase: if self.uses_own_lfo { self.own_lfo.phase() } else { shared_lfo_phase },
        }
    }

    /// Updates the voice's own LFO (only audible when it uses one).
    pub fn set_lfo(&mut self, shape: LfoShape, rate_hz: f64) {
        self.own_lfo.set(shape, rate_hz);
    }

    /// Applies patch parameter `id` from `params` (the engine's whole patch) at time `t`.
    /// Parameters a voice does not use (voicing, effects, LFO settings) only update the copy.
    pub fn set_param(&mut self, id: ParamId, params: &PatchParams, t: f64) {
        self.params = *params;
        let p = &self.params;
        match id {
            ParamId::OscAWaveform => self.osc_a.kind = kind_a(p.osc_a_waveform),
            ParamId::OscBWaveform => self.osc_b.kind = kind_b(p.osc_b_waveform),
            ParamId::SubWaveform => self.sub.kind = kind_sub(p.sub_waveform),
            ParamId::OscAOctave
            | ParamId::OscASemitone
            | ParamId::OscAFine
            | ParamId::OscBOctave
            | ParamId::OscBSemitone
            | ParamId::OscBFine
            | ParamId::SubOctave => self.apply_tuning(t, true),
            ParamId::OscAPulseWidth => retarget(&mut self.pw_a, p.osc_a_pulse_width, t, SMOOTH),
            ParamId::OscBPulseWidth => retarget(&mut self.pw_b, p.osc_b_pulse_width, t, SMOOTH),
            ParamId::MixOscA => retarget(&mut self.mix_a, p.mix_osc_a, t, SMOOTH),
            ParamId::MixOscB => retarget(&mut self.mix_b, p.mix_osc_b, t, SMOOTH),
            ParamId::MixSub => retarget(&mut self.mix_sub, p.mix_sub, t, SMOOTH),
            ParamId::MixNoise => retarget(&mut self.mix_noise, p.mix_noise, t, SMOOTH),
            ParamId::FilterType => {
                self.filter_type = filter_kind(p.filter_type);
                self.q.set_value(p.filter_resonance);
            }
            ParamId::FilterCutoff => retarget(&mut self.cutoff, p.filter_cutoff, t, SMOOTH),
            ParamId::FilterResonance => retarget(&mut self.q, p.filter_resonance, t, SMOOTH),
            ParamId::FilterEnvAmount => {
                retarget(&mut self.env_amount, p.filter_env_amount * FILTER_ENV_CENTS, t, SMOOTH);
            }
            ParamId::FilterKeyTracking => {
                if let Some(pitch) = self.pitch {
                    let c = self.key_track_cents(pitch);
                    retarget(&mut self.key_track, c, t, SMOOTH);
                }
            }
            ParamId::AmpEnvSustain => self.amp_env.set_sustain(t, p.amp_env_sustain),
            ParamId::FilterEnvSustain => self.filter_env.set_sustain(t, p.filter_env_sustain),
            ParamId::AmpEnvAttack | ParamId::AmpEnvDecay | ParamId::AmpEnvRelease => {
                self.amp_env.set_shape(amp_shape(p));
            }
            ParamId::FilterEnvAttack | ParamId::FilterEnvDecay | ParamId::FilterEnvRelease => {
                self.filter_env.set_shape(filter_shape(p));
            }
            ParamId::MasterTune => {
                if let Some(pitch) = self.pitch {
                    retarget(&mut self.hz, mtof(f64::from(pitch), p.master_tune), t, SMOOTH);
                }
            }
            // Read when needed (velocity at the next trigger, LFO depth and destination per
            // sample, retrigger when the voice starts) or handled by the engine.
            ParamId::AmpEnvVelocity
            | ParamId::FilterEnvVelocity
            | ParamId::LfoShape
            | ParamId::LfoSync
            | ParamId::LfoRate
            | ParamId::LfoDivision
            | ParamId::LfoDepth
            | ParamId::LfoDestination
            | ParamId::LfoRetrigger
            | ParamId::VoiceMode
            | ParamId::VoiceCount
            | ParamId::VoiceGlide
            | ParamId::DistOn
            | ParamId::DistDrive
            | ParamId::DistTone
            | ParamId::DistMix
            | ParamId::DelayOn
            | ParamId::DelaySync
            | ParamId::DelayTime
            | ParamId::DelayDivision
            | ParamId::DelayFeedback
            | ParamId::DelayPingpong
            | ParamId::DelayMix
            | ParamId::ReverbOn
            | ParamId::ReverbSize
            | ParamId::ReverbMix
            | ParamId::MasterVolume
            | ParamId::KbdOctave
            | ParamId::KbdVelocity => {}
        }
    }

    /// Adds up to [`BLOCK`] frames starting at audio time `t0` into `out`. `shared_lfo` holds the
    /// engine LFO's raw ±1 output for the same frames.
    #[allow(clippy::many_single_char_names)]
    pub fn render(&mut self, out: &mut [f32], t0: f64, shared_lfo: &[f32]) {
        if !self.active {
            return;
        }
        let n = out.len().min(BLOCK);
        let sr = self.sample_rate;
        let dt = 1.0 / sr;
        let s = &mut *self.scratch;
        self.hz.fill(&mut s.hz[..n], t0, dt);
        self.det_a.fill(&mut s.det_a[..n], t0, dt);
        self.det_b.fill(&mut s.det_b[..n], t0, dt);
        self.det_sub.fill(&mut s.det_sub[..n], t0, dt);
        self.pw_a.fill(&mut s.pw_a[..n], t0, dt);
        self.pw_b.fill(&mut s.pw_b[..n], t0, dt);
        self.mix_a.fill(&mut s.mix_a[..n], t0, dt);
        self.mix_b.fill(&mut s.mix_b[..n], t0, dt);
        self.mix_sub.fill(&mut s.mix_sub[..n], t0, dt);
        self.mix_noise.fill(&mut s.mix_noise[..n], t0, dt);
        self.out_gain.fill(&mut s.out_gain[..n], t0, dt);
        if self.uses_own_lfo {
            self.own_lfo.render(&mut s.lfo[..n], sr);
        } else {
            s.lfo[..n].copy_from_slice(&shared_lfo[..n]);
        }

        let p = &self.params;
        let depth = p.lfo_depth;
        let (pitch_d, cutoff_d, amp_d, pw_d) = match p.lfo_destination {
            LfoDestination::Pitch => (depth * LFO_PITCH_CENTS, 0.0, 0.0, 0.0),
            LfoDestination::Cutoff => (0.0, depth * LFO_CUTOFF_CENTS, 0.0, 0.0),
            LfoDestination::Amp => (0.0, 0.0, depth * LFO_AMP_SCALE, 0.0),
            LfoDestination::PulseWidth => (0.0, 0.0, 0.0, depth * LFO_PW_SCALE),
        };

        // k-rate filter: one coefficient set per call.
        let cents = self.key_track.value_at(t0)
            + self.env_amount.value_at(t0) * self.filter_env.value_at(t0)
            + cutoff_d * f64::from(s.lfo[0]);
        let f = self.cutoff.value_at(t0) * (cents / 1200.0).exp2();
        self.filter.set(self.filter_type, f, self.q.value_at(t0), sr);
        self.cutoff.prune(t0);
        self.q.prune(t0);
        self.key_track.prune(t0);
        self.env_amount.prune(t0);

        let retire = self.retire_at.unwrap_or(f64::INFINITY);
        for (i, o) in out.iter_mut().enumerate().take(n) {
            let t = t0 + i as f64 * dt;
            if t >= retire {
                self.end();
                return;
            }
            let lfo = f64::from(s.lfo[i]);
            let base = f64::from(s.hz[i]) * (pitch_d * lfo / 1200.0).exp2();
            let ha = base * (f64::from(s.det_a[i]) / 1200.0).exp2();
            let hb = base * (f64::from(s.det_b[i]) / 1200.0).exp2();
            let hs = base * (f64::from(s.det_sub[i]) / 1200.0).exp2();
            let pwm = pw_d * lfo;
            let x = f64::from(s.mix_a[i]) * self.osc_a.next(ha, f64::from(s.pw_a[i]) + pwm, sr)
                + f64::from(s.mix_b[i]) * self.osc_b.next(hb, f64::from(s.pw_b[i]) + pwm, sr)
                + f64::from(s.mix_sub[i]) * self.sub.next(hs, 0.5, sr)
                + f64::from(s.mix_noise[i]) * self.noise.next();
            let y = self.filter.next(x);
            let tremolo = 1.0 + amp_d * (lfo - 1.0);
            *o += (y * self.amp_env.value_at(t) * tremolo * f64::from(s.out_gain[i])) as f32;
        }
        if t0 + n as f64 * dt >= retire {
            self.end();
        }
    }

    fn end(&mut self) {
        self.active = false;
        self.held = false;
    }

    fn key_track_cents(&self, pitch: u8) -> f64 {
        self.params.filter_key_tracking * (f64::from(pitch) - 60.0) * 100.0
    }

    fn apply_tuning(&mut self, t: f64, smooth: bool) {
        let p = &self.params;
        let a = p.osc_a_octave * 1200.0 + p.osc_a_semitone * 100.0 + p.osc_a_fine;
        let b = p.osc_b_octave * 1200.0 + p.osc_b_semitone * 100.0 + p.osc_b_fine;
        let sub = a + p.sub_octave * 1200.0; // the sub follows oscillator A
        for (param, v) in [(&mut self.det_a, a), (&mut self.det_b, b), (&mut self.det_sub, sub)] {
            if smooth {
                retarget(param, v, t, SMOOTH);
            } else {
                *param = SmoothedParam::new(v);
            }
        }
    }

    /// Fresh state for a new life, from the current patch copy.
    fn reset_from_params(&mut self) {
        let p = self.params;
        self.pitch = None;
        self.velocity = 0;
        self.held = false;
        self.triggered = false;
        self.retire_at = None;
        self.hz = SmoothedParam::new(0.0);
        self.pw_a = SmoothedParam::new(p.osc_a_pulse_width);
        self.pw_b = SmoothedParam::new(p.osc_b_pulse_width);
        self.mix_a = SmoothedParam::new(p.mix_osc_a);
        self.mix_b = SmoothedParam::new(p.mix_osc_b);
        self.mix_sub = SmoothedParam::new(p.mix_sub);
        self.mix_noise = SmoothedParam::new(p.mix_noise);
        self.cutoff = SmoothedParam::new(p.filter_cutoff);
        self.q = SmoothedParam::new(p.filter_resonance);
        self.key_track = SmoothedParam::new(0.0);
        self.env_amount = SmoothedParam::new(p.filter_env_amount * FILTER_ENV_CENTS);
        self.out_gain = SmoothedParam::new(1.0);
        self.apply_tuning(0.0, false);
        self.amp_env.reset();
        self.filter_env.reset();
        self.amp_env.set_shape(amp_shape(&p));
        self.filter_env.set_shape(filter_shape(&p));
        self.osc_a.reset();
        self.osc_a = Osc::new(kind_a(p.osc_a_waveform));
        self.osc_b = Osc::new(kind_b(p.osc_b_waveform));
        self.sub = Osc::new(kind_sub(p.sub_waveform));
        self.filter.reset();
        self.filter_type = filter_kind(p.filter_type);
        self.uses_own_lfo = p.lfo_retrigger;
    }
}

impl AllocVoice for Voice {
    fn is_ended(&self) -> bool {
        !self.active
    }

    fn silent_at(&self) -> Option<Seconds> {
        self.amp_env.end_time().map(Seconds)
    }

    fn start(&mut self, _time: Seconds) {
        self.reset_from_params();
        self.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.noise = Noise::new(self.id.wrapping_mul(0x9E37_79B9));
        self.active = true;
    }

    fn trigger(&mut self, pitch: u8, velocity: u8, time: Seconds, opts: TriggerOpts) {
        if !self.active {
            return;
        }
        let t = time.0;
        let p = self.params;
        let hz = mtof(f64::from(pitch), p.master_tune);
        let first = !self.triggered;
        let prev_hz = self.pitch.map_or(hz, |prev| mtof(f64::from(prev), p.master_tune));
        self.pitch = Some(pitch);
        self.velocity = velocity;
        self.held = true;

        if opts.glide > 0.0 && !first {
            self.hz.set_value(prev_hz);
            self.hz.set_target_at_time(hz, t, opts.glide / GLIDE_TAU_DIV);
        } else {
            self.hz.set_value(hz);
        }
        self.key_track.set_value(self.key_track_cents(pitch));

        if self.uses_own_lfo && (first || !opts.legato) {
            self.own_lfo.restart(); // retrigger: the LFO cycle begins with the note
        }
        self.triggered = true;
        if opts.legato && !first {
            return; // legato: pitch changes, envelopes keep running
        }
        self.amp_env.gate_on(t, amp_shape(&p), velocity_scale(velocity, p.amp_env_velocity));
        self.filter_env.gate_on(t, filter_shape(&p), velocity_scale(velocity, p.filter_env_velocity));
    }

    fn release(&mut self, time: Seconds) -> Seconds {
        self.held = false;
        self.amp_env.gate_off(time.0);
        self.filter_env.gate_off(time.0);
        self.amp_env.end_time().map_or(time, Seconds)
    }

    fn retire(&mut self, time: Seconds) {
        if !self.active || self.retire_at.is_some() {
            return;
        }
        self.retire_at = Some(time.0);
    }

    fn steal(&mut self, time: Seconds, fade: Seconds) {
        self.held = false;
        let t = time.0;
        self.out_gain.set_value(self.out_gain.value_at(t));
        self.out_gain.linear_ramp_to_value_at_time(0.0, t + fade.0);
        let end = t + fade.0 + STEAL_TAIL;
        self.retire_at = Some(self.retire_at.map_or(end, |r| r.min(end)));
    }
}
