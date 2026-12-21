//! egui widgets and panels for Synth Lab. This crate does not depend on `synth-dsp` or
//! `synth-audio`, so it cannot reach audio code; it talks to sound only through the traits in
//! `synth_core::contracts`.

pub mod kit;
pub mod shell;
pub mod theme;
