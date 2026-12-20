//! Sample processing for Synth Lab (ports `src/audio/` minus the host): oscillators, filter,
//! envelopes, LFO, voices, effects, mixer and sequencer, plus an offline render API for tests.
//!
//! Nothing here allocates, locks, logs or does I/O while rendering.

pub mod allocator;
pub mod engine;
pub mod measure;
pub mod param;
pub mod process;
pub mod render;
mod stand_in; // TEMP until R2.x merged
pub mod voice;
