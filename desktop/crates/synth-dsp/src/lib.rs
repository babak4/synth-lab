//! Sample processing for Synth Lab (ports `src/audio/` minus the host): oscillators, filter,
//! envelopes, LFO, voices, effects, mixer and sequencer, plus an offline render API for tests.
//!
//! Nothing here allocates, locks, logs or does I/O while rendering.

pub mod allocator;
pub mod analysis;
pub mod effects;
pub mod engine;
pub mod envelope;
pub mod filter;
pub mod fingerprint;
pub mod lfo;
pub mod master;
pub mod measure;
pub mod metronome;
pub mod mixer;
pub mod osc;
pub mod param;
pub mod process;
pub mod rate;
pub mod render;
pub mod sequencer;
mod stand_in; // TEMP until R2.x merged
pub mod voice;
