//! Synth Lab desktop app: the composition root (ports `src/app/runtime.ts`). The only crate that
//! depends on every other one. For now it opens a window (plan R0.1).

use eframe::egui;

fn main() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Synth Lab").with_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native("Synth Lab", options, Box::new(|_cc| Ok(Box::new(SynthLabApp))))
        .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

#[derive(Debug)]
struct SynthLabApp;

impl eframe::App for SynthLabApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, synth_ui::hello);
    }
}
