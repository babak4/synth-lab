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

use synth_core::contracts::{SampleTime, Seconds, VoiceState};
use synth_core::modulation::{FILTER_ENV_CENTS, velocity_scale};
use synth_core::params::{ParamId, PatchParams};
use synth_core::pitch::mtof;

use crate::allocator::{AllocVoice, TriggerOpts};
use crate::envelope::{Envelope, EnvelopeShape};
use crate::filter::{Biquad, BiquadParams, filter_q, key_track_cents};
use crate::lfo::{Lfo, LfoSettings, ModOutputs};
use crate::osc::tuning::{osc_cents, sub_cents};
use crate::osc::{Noise, OscSlot, SlotInputs, SlotKind};
use crate::param::SmoothedParam;
use crate::process::BLOCK;

/// Pitch glide reaches about 99% of the way in the glide time.
const GLIDE_TAU_DIV: f64 = 4.6;
/// Time constant for live parameter changes (`setTargetAtTime(v, t, 0.01 / 3)`).
const SMOOTH: f64 = 0.01 / 3.0;
/// After a steal fade, the voice ends this much later.
const STEAL_TAIL: f64 = 0.002;

/// `setTargetAtTime(target, t, tau)` for a change that happens now (`t` is the next frame to
/// render): pins the current value first, so the timeline holds one event however many changes
/// arrive, including on idle pool voices that do not render (and so never prune).
fn retarget(p: &mut SmoothedParam, target: f64, t: f64, tau: f64) {
    p.set_value(p.value_at(t));
    p.set_target_at_time(target, t, tau);
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

fn amp_shape(p: &PatchParams) -> EnvelopeShape {
    EnvelopeShape {
        attack: p.amp_env_attack,
        decay: p.amp_env_decay,
        sustain: p.amp_env_sustain,
        release: p.amp_env_release,
    }
}

fn filter_shape(p: &PatchParams) -> EnvelopeShape {
    EnvelopeShape {
        attack: p.filter_env_attack,
        decay: p.filter_env_decay,
        sustain: p.filter_env_sustain,
        release: p.filter_env_release,
    }
}

fn lfo_settings(p: &PatchParams, rate_hz: f64) -> LfoSettings {
    LfoSettings { shape: p.lfo_shape, rate_hz, depth: p.lfo_depth, destination: p.lfo_destination }
}

/// One block of LFO output and what it does to each destination (filled by [`Lfo::process_mod`]).
#[derive(Debug, Clone)]
pub struct ModBlock {
    pub raw: [f32; BLOCK],
    pub pitch_cents: [f32; BLOCK],
    pub cutoff_cents: [f32; BLOCK],
    pub amp_gain: [f32; BLOCK],
    pub pulse_width: [f32; BLOCK],
}

impl Default for ModBlock {
    fn default() -> Self {
        let z = [0.0; BLOCK];
        Self { raw: z, pitch_cents: z, cutoff_cents: z, amp_gain: [1.0; BLOCK], pulse_width: z }
    }
}

impl ModBlock {
    /// Renders `n` frames of `lfo` starting at `start` into this block.
    pub fn fill(&mut self, lfo: &mut Lfo, n: usize, start: SampleTime) {
        let mut out = ModOutputs {
            raw: &mut self.raw[..n],
            pitch_cents: &mut self.pitch_cents[..n],
            cutoff_cents: &mut self.cutoff_cents[..n],
            amp_gain: &mut self.amp_gain[..n],
            pulse_width: &mut self.pulse_width[..n],
        };
        lfo.process_mod(&mut out, start);
    }
}

/// Per-voice work buffers.
#[derive(Debug, Clone)]
struct Scratch {
    hz: [f32; BLOCK],
    mix_a: [f32; BLOCK],
    mix_b: [f32; BLOCK],
    mix_sub: [f32; BLOCK],
    mix_noise: [f32; BLOCK],
    out_gain: [f32; BLOCK],
    osc: [f32; BLOCK],
    sum: [f32; BLOCK],
    env: [f32; BLOCK],
    own: ModBlock,
}

impl Scratch {
    fn new() -> Self {
        let z = [0.0; BLOCK];
        Self {
            hz: z,
            mix_a: z,
            mix_b: z,
            mix_sub: z,
            mix_noise: z,
            out_gain: z,
            osc: z,
            sum: z,
            env: z,
            own: ModBlock::default(),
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
    mix_a: SmoothedParam,
    mix_b: SmoothedParam,
    mix_sub: SmoothedParam,
    mix_noise: SmoothedParam,
    cutoff: SmoothedParam,
    key_track: SmoothedParam,
    env_amount: SmoothedParam,
    out_gain: SmoothedParam,

    amp_env: Envelope,
    filter_env: Envelope,
    osc_a: OscSlot,
    osc_b: OscSlot,
    sub: OscSlot,
    noise: Noise,
    filter: Biquad,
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
            mix_a: SmoothedParam::new(p.mix_osc_a),
            mix_b: SmoothedParam::new(p.mix_osc_b),
            mix_sub: SmoothedParam::new(p.mix_sub),
            mix_noise: SmoothedParam::new(p.mix_noise),
            cutoff: SmoothedParam::new(p.filter_cutoff),
            key_track: SmoothedParam::new(0.0),
            env_amount: SmoothedParam::new(p.filter_env_amount * FILTER_ENV_CENTS),
            out_gain: SmoothedParam::new(1.0),
            amp_env: Envelope::new(sample_rate),
            filter_env: Envelope::new(sample_rate),
            osc_a: OscSlot::new(p.osc_a_waveform, sample_rate),
            osc_b: OscSlot::new(p.osc_b_waveform, sample_rate),
            sub: OscSlot::new(p.sub_waveform, sample_rate),
            noise: Noise::new(1),
            filter: Biquad::new(p.filter_type, BiquadParams::default(), sample_rate),
            own_lfo: Lfo::new(sample_rate, lfo_settings(&p, p.lfo_rate), 1),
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

    /// 0 to 1 position of the voice's own LFO at audio time `t`.
    pub fn own_lfo_phase(&self, t: f64) -> f64 {
        self.own_lfo.phase_at(t)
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
            lfo_phase: if self.uses_own_lfo { self.own_lfo.phase_at(t) } else { shared_lfo_phase },
        }
    }

    /// Updates the voice's own LFO (only audible when it uses one) at time `t`.
    pub fn set_lfo(&mut self, settings: LfoSettings, t: f64) {
        if !(self.active && self.uses_own_lfo) {
            // Not rendering, so its timelines would never prune: rebuild it settled instead.
            self.own_lfo = Lfo::new(self.sample_rate, settings, self.id | 1);
            return;
        }
        let l = &mut self.own_lfo;
        l.set_shape(settings.shape, t);
        l.set_rate(settings.rate_hz, t);
        l.set_depth(settings.depth, t);
        l.set_destination(settings.destination, t);
    }

    /// Applies patch parameter `id` from `params` (the engine's whole patch) at time `t`.
    /// Parameters a voice does not use (voicing, effects, LFO settings) only update the copy.
    pub fn set_param(&mut self, id: ParamId, params: &PatchParams, t: f64) {
        self.params = *params;
        let p = &self.params;
        match id {
            ParamId::OscAWaveform => self.osc_a.set_kind(p.osc_a_waveform, t),
            ParamId::OscBWaveform => self.osc_b.set_kind(p.osc_b_waveform, t),
            ParamId::SubWaveform => self.sub.set_kind(p.sub_waveform, t),
            ParamId::OscAOctave
            | ParamId::OscASemitone
            | ParamId::OscAFine
            | ParamId::OscBOctave
            | ParamId::OscBSemitone
            | ParamId::OscBFine
            | ParamId::SubOctave => self.apply_tuning(t, true),
            ParamId::OscAPulseWidth => self.osc_a.set_pulse_width(p.osc_a_pulse_width, t, SMOOTH * 3.0),
            ParamId::OscBPulseWidth => self.osc_b.set_pulse_width(p.osc_b_pulse_width, t, SMOOTH * 3.0),
            ParamId::MixOscA => retarget(&mut self.mix_a, p.mix_osc_a, t, SMOOTH),
            ParamId::MixOscB => retarget(&mut self.mix_b, p.mix_osc_b, t, SMOOTH),
            ParamId::MixSub => retarget(&mut self.mix_sub, p.mix_sub, t, SMOOTH),
            ParamId::MixNoise => retarget(&mut self.mix_noise, p.mix_noise, t, SMOOTH),
            ParamId::FilterType => {
                self.filter.set_type(p.filter_type);
                self.filter.set_resonance(p.filter_resonance);
            }
            ParamId::FilterCutoff => retarget(&mut self.cutoff, p.filter_cutoff, t, SMOOTH),
            ParamId::FilterResonance => self.filter.set_resonance(p.filter_resonance),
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

    /// Adds up to [`BLOCK`] frames starting at frame `start` into `out`. `shared` holds the
    /// engine LFO's output for the same frames (used unless the voice runs its own LFO).
    pub fn render(&mut self, out: &mut [f32], start: SampleTime, shared: &ModBlock) {
        if !self.active {
            return;
        }
        let n = out.len().min(BLOCK);
        let sr = self.sample_rate;
        let dt = 1.0 / sr;
        let t0 = start.0 as f64 * dt;
        let s = &mut *self.scratch;
        self.hz.fill(&mut s.hz[..n], t0, dt);
        self.mix_a.fill(&mut s.mix_a[..n], t0, dt);
        self.mix_b.fill(&mut s.mix_b[..n], t0, dt);
        self.mix_sub.fill(&mut s.mix_sub[..n], t0, dt);
        self.mix_noise.fill(&mut s.mix_noise[..n], t0, dt);
        self.out_gain.fill(&mut s.out_gain[..n], t0, dt);
        if self.uses_own_lfo {
            s.own.fill(&mut self.own_lfo, n, start);
        }
        let m = if self.uses_own_lfo { &s.own } else { shared };

        let inputs = SlotInputs {
            pitch_hz: &s.hz[..n],
            pitch_mod_cents: Some(&m.pitch_cents[..n]),
            pw_mod: Some(&m.pulse_width[..n]),
        };
        let sum = &mut s.sum[..n];
        sum.fill(0.0);
        let osc = &mut s.osc[..n];
        for (slot, mix) in
            [(&mut self.osc_a, &s.mix_a), (&mut self.osc_b, &s.mix_b), (&mut self.sub, &s.mix_sub)]
        {
            if slot.kind() == SlotKind::Off && !slot.is_active() {
                continue;
            }
            slot.process(inputs, osc, t0);
            for ((y, &x), &g) in sum.iter_mut().zip(osc.iter()).zip(&mix[..n]) {
                *y += x * g;
            }
        }
        if s.mix_noise[..n].iter().any(|&g| g != 0.0) {
            self.noise.process(osc);
            for ((y, &x), &g) in sum.iter_mut().zip(osc.iter()).zip(&s.mix_noise[..n]) {
                *y += x * g;
            }
        }

        // k-rate filter: cutoff modulation in cents on detune, once per call.
        let cents = self.key_track.value_at(t0)
            + self.env_amount.value_at(t0) * self.filter_env.value_at(t0)
            + f64::from(m.cutoff_cents[0]);
        self.filter.set_frequency(self.cutoff.value_at(t0));
        self.filter.set_detune(cents);
        self.filter.process(sum);
        let t_end = t0 + n as f64 * dt;
        for p in [&mut self.cutoff, &mut self.key_track, &mut self.env_amount] {
            p.prune(t_end);
        }
        self.filter_env.prune(t_end);

        let env = &mut s.env[..n];
        self.amp_env.fill(env, t0, dt);
        let retire = self.retire_at.unwrap_or(f64::INFINITY);
        // Frames at or after the retire time are silent.
        let live = if retire < t_end { (((retire - t0) * sr).ceil().max(0.0) as usize).min(n) } else { n };
        for i in 0..live {
            out[i] += sum[i] * env[i] * m.amp_gain[i] * s.out_gain[i];
        }
        if retire <= t_end {
            self.end();
        }
    }

    fn end(&mut self) {
        self.active = false;
        self.held = false;
    }

    fn key_track_cents(&self, pitch: u8) -> f64 {
        key_track_cents(self.params.filter_key_tracking, f64::from(pitch))
    }

    fn apply_tuning(&mut self, t: f64, smooth: bool) {
        let p = &self.params;
        let a = osc_cents(p.osc_a_octave, p.osc_a_semitone, p.osc_a_fine);
        let b = osc_cents(p.osc_b_octave, p.osc_b_semitone, p.osc_b_fine);
        let sub = sub_cents(a, p.sub_octave); // the sub follows oscillator A
        let smooth_s = if smooth { SMOOTH * 3.0 } else { 0.0 };
        self.osc_a.set_detune(a, t, smooth_s);
        self.osc_b.set_detune(b, t, smooth_s);
        self.sub.set_detune(sub, t, smooth_s);
    }

    /// Fresh state for a new life, from the current patch copy.
    fn reset_from_params(&mut self) {
        let p = self.params;
        let sr = self.sample_rate;
        self.pitch = None;
        self.velocity = 0;
        self.held = false;
        self.triggered = false;
        self.retire_at = None;
        self.hz = SmoothedParam::new(0.0);
        self.mix_a = SmoothedParam::new(p.mix_osc_a);
        self.mix_b = SmoothedParam::new(p.mix_osc_b);
        self.mix_sub = SmoothedParam::new(p.mix_sub);
        self.mix_noise = SmoothedParam::new(p.mix_noise);
        self.cutoff = SmoothedParam::new(p.filter_cutoff);
        self.key_track = SmoothedParam::new(0.0);
        self.env_amount = SmoothedParam::new(p.filter_env_amount * FILTER_ENV_CENTS);
        self.out_gain = SmoothedParam::new(1.0);
        self.osc_a.reset(p.osc_a_waveform.into());
        self.osc_b.reset(p.osc_b_waveform.into());
        self.sub.reset(p.sub_waveform.into());
        self.apply_tuning(0.0, false);
        self.osc_a.set_pulse_width(p.osc_a_pulse_width, 0.0, 0.0);
        self.osc_b.set_pulse_width(p.osc_b_pulse_width, 0.0, 0.0);
        self.amp_env = Envelope::new(sr);
        self.filter_env = Envelope::new(sr);
        self.amp_env.set_shape(amp_shape(&p));
        self.filter_env.set_shape(filter_shape(&p));
        self.filter = Biquad::new(
            p.filter_type,
            BiquadParams {
                frequency: p.filter_cutoff,
                q: filter_q(p.filter_resonance, p.filter_type),
                gain: 0.0,
                detune: 0.0,
            },
            sr,
        );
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
        self.noise.reseed(self.id.wrapping_mul(0x9E37_79B9));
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
        if first {
            for slot in [&mut self.osc_a, &mut self.osc_b, &mut self.sub] {
                slot.start(t);
            }
        }

        if self.uses_own_lfo && (first || !opts.legato) {
            self.own_lfo.restart(t); // retrigger: the LFO cycle begins with the note
        }
        self.triggered = true;
        if opts.legato && !first {
            return; // legato: pitch changes, envelopes keep running
        }
        self.amp_env.gate_on(t, amp_shape(&p), velocity_scale(f64::from(velocity), p.amp_env_velocity));
        self.filter_env.gate_on(
            t,
            filter_shape(&p),
            velocity_scale(f64::from(velocity), p.filter_env_velocity),
        );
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
