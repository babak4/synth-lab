//! Pure logic for Synth Lab (ports `src/core/`). No I/O, no audio, no GUI, so everything here
//! builds and tests with plain `cargo test` on any machine.
//!
//! `params` and `contracts` are LOCKED (plan R0.2, R0.3): change them only with the orchestrator.

pub mod contracts;
pub mod db;
pub mod history;
pub mod keyboard;
pub mod mixing;
pub mod mock;
pub mod modulation;
pub mod params;
pub mod piano_roll;
pub mod pitch;
pub mod project_file;
pub mod project_ops;
pub mod sequencer_plan;
pub mod tabs;
pub mod transport;
pub mod viz;
