//! Engine (ports `src/audio/engine.ts`, plan T1.7): one per track.
//!
//! ```text
//!   voices ─► bus (×VOICE_BUS_GAIN) ─► effects ─► track gain ─► stereo out
//!   shared LFO (free-running) ─► every voice without its own LFO
//!   per-voice LFO (retrigger) ─► that voice only
//! ```
//!
//! Commands ([`EngineCommand`]) are queued with [`Engine::schedule`] and applied at their exact
//! sample frame: [`Engine::process_stereo`] splits the block at each command's frame (and at the
//! 128-frame render-quantum grid, where k-rate values such as filter coefficients update). A
//! command whose frame has already passed applies at the start of the next block, as the JS
//! engine clamps times to `currentTime`.
//!
//! Every parameter is routed by [`Engine::route`], a `match` on [`ParamId`] with no `_` arm, so a
//! new registry parameter does not compile until it is routed (the JS `ROUTES` table).
//!
//! Real-time safety: the voice pool, command queue and scratch buffers are allocated in
//! [`Engine::new`]. Processing never allocates or frees. [`CommandKind::LoadPatch`]'s box is kept
//! and handed back through [`Engine::take_retired`], to be dropped off the audio thread.

use synth_core::contracts::{CommandKind, EngineCommand, SampleTime, Seconds, TrackSlot, VoiceState};
use synth_core::params::{ParamError, ParamId, ParamValue, PatchParams};

use crate::allocator::VoiceAllocator;
use crate::effects::{EffectsChain, ReverbHub};
use crate::lfo::{Lfo, LfoSettings};
use crate::process::{BLOCK, ProcessStereo};
use crate::rate::{RateSettings, effective_rate_hz};
use crate::voice::{ModBlock, Voice};

/// Pre-effects trim: eight full-level sawtooth voices stay below clipping at the default −12 dB
/// master volume.
pub const VOICE_BUS_GAIN: f64 = 0.6;
/// Pending commands the queue holds without reallocating.
pub const QUEUE_CAPACITY: usize = 1024;
/// Replaced patches kept for [`Engine::take_retired`].
pub const RETIRED_CAPACITY: usize = 16;

/// Where a parameter goes (the JS `Route`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Every voice (oscillators, mixer, filter, envelopes, tuning).
    Voice,
    /// The allocator (mode, voice count, glide).
    Voicing,
    /// The LFOs.
    Lfo,
    /// The effects chain.
    Fx,
    /// App-wide settings that never reach a track engine.
    Global,
}

/// The route of every parameter. Exhaustive: adding a `ParamId` fails to compile here.
pub const fn route_of(id: ParamId) -> Route {
    match id {
        ParamId::OscAWaveform
        | ParamId::OscAOctave
        | ParamId::OscASemitone
        | ParamId::OscAFine
        | ParamId::OscAPulseWidth
        | ParamId::OscBWaveform
        | ParamId::OscBOctave
        | ParamId::OscBSemitone
        | ParamId::OscBFine
        | ParamId::OscBPulseWidth
        | ParamId::SubWaveform
        | ParamId::SubOctave
        | ParamId::MixOscA
        | ParamId::MixOscB
        | ParamId::MixSub
        | ParamId::MixNoise
        | ParamId::FilterType
        | ParamId::FilterCutoff
        | ParamId::FilterResonance
        | ParamId::FilterEnvAmount
        | ParamId::FilterKeyTracking
        | ParamId::AmpEnvAttack
        | ParamId::AmpEnvDecay
        | ParamId::AmpEnvSustain
        | ParamId::AmpEnvRelease
        | ParamId::AmpEnvVelocity
        | ParamId::FilterEnvAttack
        | ParamId::FilterEnvDecay
        | ParamId::FilterEnvSustain
        | ParamId::FilterEnvRelease
        | ParamId::FilterEnvVelocity
        | ParamId::MasterTune => Route::Voice,
        ParamId::LfoShape
        | ParamId::LfoSync
        | ParamId::LfoRate
        | ParamId::LfoDivision
        | ParamId::LfoDepth
        | ParamId::LfoDestination
        | ParamId::LfoRetrigger => Route::Lfo,
        ParamId::VoiceMode | ParamId::VoiceCount | ParamId::VoiceGlide => Route::Voicing,
        ParamId::DistOn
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
        | ParamId::ReverbMix => Route::Fx,
        ParamId::MasterVolume | ParamId::KbdOctave | ParamId::KbdVelocity => Route::Global,
    }
}

/// The LFO rate in Hz: free, or one cycle per division at `bpm`.
pub fn lfo_rate_hz(p: &PatchParams, bpm: f64) -> f64 {
    effective_rate_hz(RateSettings { sync: p.lfo_sync, rate_hz: p.lfo_rate, division: p.lfo_division, bpm })
}

fn lfo_settings(p: &PatchParams, bpm: f64) -> LfoSettings {
    LfoSettings {
        shape: p.lfo_shape,
        rate_hz: lfo_rate_hz(p, bpm),
        depth: p.lfo_depth,
        destination: p.lfo_destination,
    }
}

/// One track's synth. See the module docs.
pub struct Engine {
    sample_rate: f64,
    params: PatchParams,
    bpm: f64,
    /// The next frame to render.
    frame: u64,
    allocator: VoiceAllocator<Voice>,
    lfo: Lfo,
    /// Pending commands, latest first, so the next one is `last()`.
    queue: Vec<EngineCommand>,
    /// Kept boxed so taking one in and handing it back never frees on the audio thread.
    #[allow(clippy::vec_box)]
    retired: Vec<Box<PatchParams>>,
    effects: EffectsChain,
    /// The engine's private reverb hub (a standalone engine). `None` only while it is lent out.
    hub: Option<ReverbHub>,
    bus: [f32; BLOCK],
    modulation: Box<ModBlock>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("frame", &self.frame)
            .field("voices", &self.voice_count())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Builds the voice pool, queue and buffers. Starts at frame 0.
    pub fn new(params: &PatchParams, sample_rate: f64) -> Self {
        let p = *params;
        let mut allocator = VoiceAllocator::new(|| Voice::new(&p, sample_rate));
        allocator.set_mode(p.voice_mode, Seconds(0.0));
        allocator.set_max_voices(p.voice_count, Seconds(0.0));
        allocator.set_glide(p.voice_glide);
        let mut hub = ReverbHub::new(sample_rate);
        let effects = EffectsChain::new(sample_rate, &p, &mut hub);
        let mut engine = Self {
            sample_rate,
            params: p,
            bpm: 120.0,
            frame: 0,
            allocator,
            lfo: Lfo::new(sample_rate, lfo_settings(&p, 120.0), 0x5EED),
            queue: Vec::with_capacity(QUEUE_CAPACITY),
            retired: Vec::with_capacity(RETIRED_CAPACITY),
            effects,
            hub: Some(hub),
            bus: [0.0; BLOCK],
            modulation: Box::default(),
        };
        engine.apply_lfo(0.0);
        engine
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// The patch as applied so far (commands still queued are not included).
    pub fn params(&self) -> &PatchParams {
        &self.params
    }

    /// Audio time of the next frame to render.
    pub fn current_time(&self) -> Seconds {
        SampleTime(self.frame).to_seconds(self.sample_rate)
    }

    // ── scheduling ──────────────────────────────────────────────────────────────────────────

    /// Queues a command for its frame. Commands at the same frame apply in the order queued.
    /// Allocation-free while fewer than [`QUEUE_CAPACITY`] commands are pending.
    pub fn schedule(&mut self, cmd: EngineCommand) {
        let i = self.queue.partition_point(|c| c.at > cmd.at);
        self.queue.insert(i, cmd);
    }

    fn at(&self, time: Seconds) -> SampleTime {
        time.to_samples(self.sample_rate)
    }

    pub fn note_on(&mut self, pitch: u8, velocity: u8, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand {
            at,
            kind: CommandKind::NoteOn { track: TrackSlot(0), pitch, velocity },
        });
    }

    pub fn note_off(&mut self, pitch: u8, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::NoteOff { track: TrackSlot(0), pitch } });
    }

    pub fn set_sustain(&mut self, down: bool, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::Sustain { track: TrackSlot(0), down } });
    }

    /// Panic: every voice fades out quickly from `at`.
    pub fn all_notes_off(&mut self, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::AllNotesOff { track: None } });
    }

    /// Validates and queues one parameter change. Global parameters and invalid values are refused.
    pub fn set_param(&mut self, id: ParamId, value: ParamValue, at: Seconds) -> Result<(), ParamError> {
        PatchParams::default().set(id, value)?;
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::SetParam { track: TrackSlot(0), id, value } });
        Ok(())
    }

    /// Queues a whole patch; only what differs is applied. Never leaves stuck notes.
    pub fn load_patch(&mut self, params: &PatchParams, at: Seconds) {
        let at = self.at(at);
        let params = Box::new(*params);
        self.schedule(EngineCommand { at, kind: CommandKind::LoadPatch { track: TrackSlot(0), params } });
    }

    pub fn set_tempo(&mut self, bpm: f64, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::SetTempo { bpm } });
    }

    /// Channel-strip level (linear, ramped).
    pub fn set_track_gain(&mut self, gain: f32, at: Seconds) {
        let at = self.at(at);
        self.schedule(EngineCommand { at, kind: CommandKind::SetTrackGain { track: TrackSlot(0), gain } });
    }

    /// Commands queued and not yet applied. [`Engine::schedule`] stays allocation-free below
    /// [`QUEUE_CAPACITY`].
    pub fn pending_commands(&self) -> usize {
        self.queue.len()
    }

    /// Patches replaced by `LoadPatch`, to be dropped off the audio thread.
    pub fn take_retired(&mut self) -> impl Iterator<Item = Box<PatchParams>> + '_ {
        self.retired.drain(..)
    }

    // ── state for the UI ────────────────────────────────────────────────────────────────────

    /// Voices holding a note or in their release tail (stolen voices still fading are not counted).
    pub fn voice_count(&self) -> usize {
        self.allocator.voices().count()
    }

    /// UI snapshot of every counted voice. Allocates; for the audio thread use
    /// [`Engine::write_voice_states`].
    pub fn voice_states(&self) -> Vec<VoiceState> {
        let t = self.current_time().0;
        let shared = self.lfo.phase_at(t);
        self.allocator.voices().map(|v| v.state(t, shared)).collect()
    }

    /// Writes voice states into `out` without allocating; returns how many were written.
    pub fn write_voice_states(&self, out: &mut [VoiceState]) -> usize {
        let t = self.current_time().0;
        let shared = self.lfo.phase_at(t);
        let mut n = 0;
        for (slot, v) in out.iter_mut().zip(self.allocator.voices()) {
            *slot = v.state(t, shared);
            n += 1;
        }
        n
    }

    /// 0 to 1 phase of the LFO for display: the newest voice's own LFO, else the shared one.
    pub fn lfo_phase(&self) -> f64 {
        match self.allocator.voices().last() {
            Some(v) if v.uses_own_lfo() => v.own_lfo_phase(self.current_time().0),
            _ => self.lfo.phase_at(self.current_time().0),
        }
    }

    // ── applying commands ───────────────────────────────────────────────────────────────────

    fn apply(&mut self, cmd: EngineCommand, t: f64, hub: &mut ReverbHub) {
        let time = Seconds(t);
        match cmd.kind {
            CommandKind::NoteOn { pitch, velocity, .. } => {
                self.allocator.note_on(pitch, velocity.clamp(1, 127), time);
            }
            CommandKind::NoteOff { pitch, .. } => self.allocator.note_off(pitch, time),
            CommandKind::Sustain { down, .. } => self.allocator.set_sustain(down, time),
            CommandKind::AllNotesOff { .. } => self.allocator.all_notes_off(time),
            CommandKind::SetParam { id, value, .. } => {
                if self.params.set(id, value).is_ok() {
                    self.route(id, t, hub);
                }
            }
            CommandKind::LoadPatch { params, .. } => {
                self.apply_patch(&params, t, hub);
                if self.retired.len() < self.retired.capacity() {
                    self.retired.push(params);
                } else {
                    // The host stopped collecting; keep the newest and free the oldest.
                    self.retired[0] = params;
                }
            }
            CommandKind::SetTempo { bpm } => {
                self.bpm = bpm;
                self.apply_lfo(t);
                self.effects.set_tempo(bpm);
            }
            CommandKind::SetTrackGain { gain, .. } => {
                self.effects.set_track_gain(f64::from(gain.max(0.0)), false);
            }
            CommandKind::AddTrack { .. }
            | CommandKind::RemoveTrack { .. }
            | CommandKind::SetMasterGain { .. }
            | CommandKind::Transport(_) => {}
        }
    }

    /// Applies only the parameters that differ. Voicing goes first: a mode change silences held
    /// notes, which must happen before the new values land.
    fn apply_patch(&mut self, next: &PatchParams, t: f64, hub: &mut ReverbHub) {
        for pass_voicing in [true, false] {
            for &id in ParamId::PATCH {
                if (route_of(id) == Route::Voicing) != pass_voicing {
                    continue;
                }
                let Some(value) = next.get(id) else { continue };
                if self.params.get(id) != Some(value) && self.params.set(id, value).is_ok() {
                    self.route(id, t, hub);
                }
            }
        }
    }

    /// Sends the (already stored) value of `id` where it belongs. No `_` arm: a new parameter
    /// does not compile until it is routed here and in [`route_of`].
    fn route(&mut self, id: ParamId, t: f64, hub: &mut ReverbHub) {
        let p = self.params;
        match id {
            ParamId::OscAWaveform
            | ParamId::OscAOctave
            | ParamId::OscASemitone
            | ParamId::OscAFine
            | ParamId::OscAPulseWidth
            | ParamId::OscBWaveform
            | ParamId::OscBOctave
            | ParamId::OscBSemitone
            | ParamId::OscBFine
            | ParamId::OscBPulseWidth
            | ParamId::SubWaveform
            | ParamId::SubOctave
            | ParamId::MixOscA
            | ParamId::MixOscB
            | ParamId::MixSub
            | ParamId::MixNoise
            | ParamId::FilterType
            | ParamId::FilterCutoff
            | ParamId::FilterResonance
            | ParamId::FilterEnvAmount
            | ParamId::FilterKeyTracking
            | ParamId::AmpEnvAttack
            | ParamId::AmpEnvDecay
            | ParamId::AmpEnvSustain
            | ParamId::AmpEnvRelease
            | ParamId::AmpEnvVelocity
            | ParamId::FilterEnvAttack
            | ParamId::FilterEnvDecay
            | ParamId::FilterEnvSustain
            | ParamId::FilterEnvRelease
            | ParamId::FilterEnvVelocity
            | ParamId::MasterTune => {
                for v in self.allocator.pool_mut() {
                    v.set_param(id, &p, t);
                }
            }
            ParamId::LfoShape
            | ParamId::LfoSync
            | ParamId::LfoRate
            | ParamId::LfoDivision
            | ParamId::LfoDepth
            | ParamId::LfoDestination
            | ParamId::LfoRetrigger => {
                // Depth, destination and retrigger are read by the voices from their patch copy;
                // retrigger takes effect for voices started from now on.
                for v in self.allocator.pool_mut() {
                    v.set_param(id, &p, t);
                }
                self.apply_lfo(t);
            }
            ParamId::VoiceMode => self.allocator.set_mode(p.voice_mode, Seconds(t)),
            ParamId::VoiceCount => self.allocator.set_max_voices(p.voice_count, Seconds(t)),
            ParamId::VoiceGlide => self.allocator.set_glide(p.voice_glide),
            ParamId::DistOn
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
            | ParamId::ReverbMix => {
                if let Some(value) = p.get(id) {
                    self.effects.set_param(id, value, hub, false);
                }
            }
            ParamId::MasterVolume | ParamId::KbdOctave | ParamId::KbdVelocity => {}
        }
    }

    fn apply_lfo(&mut self, t: f64) {
        let settings = lfo_settings(&self.params, self.bpm);
        let l = &mut self.lfo;
        l.set_shape(settings.shape, t);
        l.set_rate(settings.rate_hz, t);
        l.set_depth(settings.depth, t);
        l.set_destination(settings.destination, t);
        for v in self.allocator.pool_mut() {
            v.set_lfo(settings, t);
        }
    }

    // ── rendering ───────────────────────────────────────────────────────────────────────────

    /// Renders one segment (at most [`BLOCK`] frames, no command inside) at the current frame.
    /// The send goes to `hub`; the caller runs the hub.
    fn render_segment(&mut self, left: &mut [f32], right: &mut [f32], hub: &mut ReverbHub) {
        let n = left.len();
        let start = SampleTime(self.frame);
        let bus = &mut self.bus[..n];
        bus.fill(0.0);
        self.modulation.fill(&mut self.lfo, n, start);
        for v in self.allocator.pool_mut() {
            if v.is_active() {
                v.render(bus, start, &self.modulation);
            }
        }
        for i in 0..n {
            let s = (f64::from(bus[i]) * VOICE_BUS_GAIN) as f32;
            left[i] = s;
            right[i] = s;
        }
        self.effects.process(left, right, hub);
        self.frame += n as u64;
    }

    /// Renders a block whose reverb send goes to a shared `hub` (one per project). The caller
    /// runs `hub.process_stereo` once every track has rendered.
    pub fn process_with_hub(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        start: SampleTime,
        hub: &mut ReverbHub,
    ) {
        let n = left.len().min(right.len());
        self.frame = start.0;
        let mut pos = 0;
        while pos < n {
            // Apply everything due at or before this frame.
            while self.queue.last().is_some_and(|c| c.at.0 <= self.frame) {
                let cmd = self.queue.pop().expect("checked");
                let t = self.current_time().0;
                self.apply(cmd, t, hub);
            }
            let to_quantum = BLOCK - (self.frame % BLOCK as u64) as usize;
            let to_command = self.queue.last().map_or(usize::MAX, |c| (c.at.0 - self.frame) as usize);
            let len = to_quantum.min(to_command).min(n - pos);
            self.render_segment(&mut left[pos..pos + len], &mut right[pos..pos + len], hub);
            pos += len;
        }
        self.allocator.tick(self.current_time());
    }

    /// Stop the reverb send on `hub` (the engine's `dispose`).
    pub fn detach(&mut self, hub: &mut ReverbHub) {
        self.effects.detach(hub);
    }
}

impl ProcessStereo for Engine {
    /// Standalone rendering: the private hub's wet signal returns into this engine's output.
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], start: SampleTime) {
        let mut hub = self.hub.take().expect("private hub is present between calls");
        let n = left.len().min(right.len());
        let mut pos = 0;
        while pos < n {
            let len = BLOCK.min(n - pos);
            let (l, r) = (&mut left[pos..pos + len], &mut right[pos..pos + len]);
            self.process_with_hub(l, r, SampleTime(start.0 + pos as u64), &mut hub);
            hub.process_stereo(l, r);
            pos += len;
        }
        self.hub = Some(hub);
    }
}

// ─── offline rendering ───────────────────────────────────────────────────────────────────────

/// A note for [`render_patch`] (the JS `NoteEvent`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteEvent {
    pub pitch: u8,
    /// Seconds.
    pub start: f64,
    /// Seconds the key is held.
    pub duration: f64,
    pub velocity: u8,
}

impl NoteEvent {
    pub fn new(pitch: u8, start: f64, duration: f64) -> Self {
        Self { pitch, start, duration, velocity: 100 }
    }
}

/// Renders a patch playing `notes` for `seconds` (ports `testing/render.ts`, engine output only);
/// returns `(left, right)`. `tempo` is in BPM (default 120).
pub fn render_patch(
    patch: &PatchParams,
    notes: &[NoteEvent],
    seconds: f64,
    sample_rate: f64,
    tempo: Option<f64>,
) -> (Vec<f32>, Vec<f32>) {
    let mut engine = Engine::new(patch, sample_rate);
    if let Some(bpm) = tempo {
        engine.set_tempo(bpm, Seconds(0.0));
    }
    for n in notes {
        engine.note_on(n.pitch, n.velocity, Seconds(n.start));
        engine.note_off(n.pitch, Seconds(n.start + n.duration));
    }
    crate::render::render_stereo(seconds, sample_rate, &mut engine)
}

#[cfg(test)]
mod tests;
