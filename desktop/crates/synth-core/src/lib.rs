//! Pure logic for Synth Lab (ports `src/core/`). No I/O, no audio, no GUI, so everything here
//! builds and tests with plain `cargo test` on any machine.
//!
//! `params` and `contracts` are LOCKED (plan R0.2, R0.3): change them only with the orchestrator.

pub mod contracts;
pub mod mock;
pub mod params;
