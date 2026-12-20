//! Contracts between the layers (plan R0.2 and R0.3, LOCKED; ports `src/core/contracts/`).
//! `synth-ui` and `synth-dsp` never depend on each other; these types and traits are the bridge.

pub mod engine;
pub mod events;
pub mod patch;
pub mod project;
pub mod time;

pub use engine::{
    AnalyserLike, AudioHost, AudioHostState, CommandKind, EngineCommand, EnvPosition, EnvStage, HostError,
    ListenerId, MeterReading, StateListener, SynthEngine, TrackMixer, TrackSlot, TransportCommand,
    VoiceState, smoothing,
};
pub use events::{AppEvent, EventBus, EventKind, NoteSource, Subscription, TransportState};
pub use patch::{ContractError, PATCH_SCHEMA_VERSION, Patch, Preset};
pub use project::{
    LoopRegion, MAX_TRACKS, Note, PPQ, PROJECT_SCHEMA_VERSION, Project, TRACK_COLOURS, TimeSignature, Track,
    new_id,
};
pub use time::{SampleTime, Seconds, Ticks};
