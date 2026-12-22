//! egui widgets and panels for Synth Lab. This crate does not depend on `synth-dsp` or
//! `synth-audio`, so it cannot reach audio code; it talks to sound only through the traits in
//! `synth_core::contracts`.

pub mod composer;
pub mod help;
pub mod keyboard;
pub mod kit;
pub mod panels;
pub mod presets;
pub mod project_menu;
pub mod shell;
pub mod synth;
pub mod theme;
pub mod visualisers;
