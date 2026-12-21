//! egui widgets and panels for Synth Lab. This crate does not depend on `synth-dsp` or
//! `synth-audio`, so it cannot reach audio code; it talks to sound only through the traits in
//! `synth_core::contracts`.

pub mod kit;
pub mod theme;

/// The placeholder main panel until the app shell lands (R4.2).
pub fn hello(ui: &mut egui::Ui) {
    ui.heading("Synth Lab");
    ui.label("The desktop port is under construction.");
}
