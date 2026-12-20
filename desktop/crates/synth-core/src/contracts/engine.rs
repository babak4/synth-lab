//! Engine contracts (plan R0.3, LOCKED; ports `src/core/contracts/engine.ts`).
//!
//! `SynthEngine` is the ONLY surface the UI and sequencer use to make sound. The real
//! implementation in `synth-app` turns each call into an [`EngineCommand`] on a lock-free queue to
//! the audio thread (plan 3.3); [`MockEngine`](crate::mock::MockEngine) records the calls for tests.
//! Every trait here is object-safe, so services hold them as `Box<dyn …>`.

use super::patch::Patch;
use super::time::{SampleTime, Seconds, Ticks};
use crate::params::{ParamError, ParamId, ParamValue, PatchParams};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvStage {
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvPosition {
    pub stage: EnvStage,
    /// Seconds since this stage began.
    pub elapsed: f64,
    /// Current envelope output, 0 to 1.
    pub level: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceState {
    /// Stable for the life of the voice.
    pub id: u32,
    pub pitch: u8,
    pub velocity: u8,
    /// False once the key is released (the voice may still be sounding in release).
    pub held: bool,
    pub amp: EnvPosition,
    pub filter: EnvPosition,
    /// 0 to 1 position in the LFO cycle (voice-local when LFO retrigger is on, else the shared LFO).
    pub lfo_phase: f64,
}

/// What the UI needs from an analyser, shaped like `AnalyserNode` so visualisers port unchanged.
pub trait AnalyserLike {
    fn fft_size(&self) -> usize;
    fn frequency_bin_count(&self) -> usize {
        self.fft_size() / 2
    }
    fn min_decibels(&self) -> f32;
    fn max_decibels(&self) -> f32;
    /// Fills `out` with the latest samples (up to `fft_size`).
    fn float_time_domain_data(&self, out: &mut [f32]);
    /// Fills `out` with dB magnitudes (up to `frequency_bin_count`).
    fn float_frequency_data(&self, out: &mut [f32]);
}

pub trait SynthEngine: Send {
    /// `at` is on the audio clock; `None` means "now".
    fn note_on(&mut self, pitch: u8, velocity: u8, at: Option<Seconds>);
    fn note_off(&mut self, pitch: u8, at: Option<Seconds>);
    /// Sustain pedal: while down, released notes keep sounding until it is lifted.
    fn set_sustain(&mut self, down: bool, at: Option<Seconds>);
    fn all_notes_off(&mut self);

    /// Sets one patch parameter. Global parameters and invalid values are refused.
    fn set_param(&mut self, id: ParamId, value: ParamValue, at: Option<Seconds>) -> Result<(), ParamError>;
    /// A copy of the current patch.
    fn patch(&self) -> Patch;
    /// Diffs against the current patch and applies only what changed. Never leaves stuck notes.
    fn load_patch(&mut self, patch: &Patch);
    /// Project tempo, for tempo-synced LFO and delay.
    fn set_tempo(&mut self, bpm: f64);

    fn analyser(&self) -> &dyn AnalyserLike;
    fn voice_states(&self) -> Vec<VoiceState>;
    /// 0 to 1 phase of the LFO for display.
    fn lfo_phase(&self) -> f64;
    /// Stops sound and releases resources; later calls are ignored.
    fn dispose(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioHostState {
    Uninitialised,
    Suspended,
    Running,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeterReading {
    /// Linear 0 to 1+ peak since the last read.
    pub peak: f32,
    /// Linear RMS of the latest block.
    pub rms: f32,
    /// True once any sample reached full scale; latches until `reset_clip()`.
    pub clipped: bool,
}

/// The audio device could not be opened, started or stopped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("audio host: {0}")]
pub struct HostError(pub String);

/// Identifies a listener registered with [`AudioHost::on_state_change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListenerId(pub u64);

pub type StateListener = Box<dyn FnMut(AudioHostState) + Send>;

/// Owns the audio device and the master chain (master gain, limiter, analyser, output).
pub trait AudioHost: Send {
    fn state(&self) -> AudioHostState;
    /// Audio clock (0 before start).
    fn current_time(&self) -> Seconds;
    /// Hz; needed to label spectrum axes. 48000 until started.
    fn sample_rate(&self) -> f64;
    /// Opens or resumes the device. Nothing is audible before this.
    fn start(&mut self) -> Result<(), HostError>;
    /// Suspends audio (the top-bar "audio off"). `start()` resumes.
    fn stop(&mut self) -> Result<(), HostError>;
    fn set_master_volume_db(&mut self, db: f64);
    fn meter(&self) -> MeterReading;
    fn reset_clip(&mut self);
    fn analyser(&self) -> &dyn AnalyserLike;
    fn on_state_change(&mut self, listener: StateListener) -> ListenerId;
    fn remove_listener(&mut self, id: ListenerId);
}

/// Index of a track's preallocated engine slot on the audio thread (0 to `MAX_TRACKS - 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackSlot(pub u8);

/// Channel strips for the project's tracks. `Source` is the per-track engine handle; the audio
/// layer chooses its type, as `AudioSynthEngine` is audio-layer only in the JS app.
pub trait TrackMixer {
    type Source;
    fn add_track(&mut self, track_id: &str, source: Self::Source);
    /// Removes a track and hands its engine back, so it is dropped off the audio thread.
    fn remove_track(&mut self, track_id: &str) -> Option<Self::Source>;
    fn set_volume_db(&mut self, track_id: &str, db: f64);
    fn set_mute(&mut self, track_id: &str, muted: bool);
    fn set_solo(&mut self, track_id: &str, solo: bool);
    fn dispose(&mut self);
}

/// One timestamped instruction for the audio thread. The callback splits each block at command
/// times, so events are sample-accurate. Boxed payloads are built on the UI thread and the replaced
/// value is sent back through a return queue to be dropped there (no freeing on the audio thread).
#[derive(Debug, Clone, PartialEq)]
pub struct EngineCommand {
    pub at: SampleTime,
    pub kind: CommandKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommandKind {
    NoteOn {
        track: TrackSlot,
        pitch: u8,
        velocity: u8,
    },
    NoteOff {
        track: TrackSlot,
        pitch: u8,
    },
    Sustain {
        track: TrackSlot,
        down: bool,
    },
    /// Silence one track, or every track (panic) when `None`.
    AllNotesOff {
        track: Option<TrackSlot>,
    },
    SetParam {
        track: TrackSlot,
        id: ParamId,
        value: ParamValue,
    },
    LoadPatch {
        track: TrackSlot,
        params: Box<PatchParams>,
    },
    SetTempo {
        bpm: f64,
    },
    /// Activates a preallocated engine slot with this patch.
    AddTrack {
        track: TrackSlot,
        params: Box<PatchParams>,
    },
    RemoveTrack {
        track: TrackSlot,
    },
    /// Channel-strip level (linear gain, ramped). Applied before the reverb send, so mute, solo and
    /// volume also control what a track feeds the shared reverb.
    SetTrackGain {
        track: TrackSlot,
        gain: f32,
    },
    SetMasterGain {
        gain: f32,
    },
    Transport(TransportCommand),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportCommand {
    Play { from: Ticks },
    Record { from: Ticks, count_in: bool },
    Stop,
    SetLoop { enabled: bool, start: Ticks, end: Ticks },
    SetMetronome { on: bool },
}

/// Fade and ramp constants shared across the audio layer.
pub mod smoothing {
    /// Mute, solo and bypass ramps (PRD 7.4 asks for 5 to 20 ms).
    pub const RAMP_MS: f64 = 15.0;
    /// Fade applied to a stolen voice (plan T1.4).
    pub const STEAL_FADE_MS: f64 = 5.0;
}
