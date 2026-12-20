//! Sample processing for Synth Lab (ports `src/audio/` minus the host): oscillators, filter,
//! envelopes, LFO, voices, effects, mixer and sequencer, plus an offline render API for tests.
//!
//! Nothing here allocates, locks, logs or does I/O while rendering. Empty until phase R2.

pub mod allocator;
