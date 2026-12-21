//! Synth Lab desktop app: the composition root (ports `src/app/runtime.ts`). The only crate that
//! depends on every other one. It opens the window and runs the app shell (plan R4.2).
//!
//! `--bench [seconds]` runs the live capacity benchmark on the default output device instead, and
//! `--bench-offline [seconds]` renders it without a device (plan R3.2). Use a release build:
//! `cargo run -p synth-app --release -- --bench`.

use eframe::egui;
use synth_audio::bench;
use synth_ui::shell::{self, MenuCommand, Placeholders, ShellAction, ShellModel};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = |default: f64| args.get(1).and_then(|s| s.parse().ok()).unwrap_or(default);
    match args.first().map(String::as_str) {
        Some("--bench") => return live_bench(seconds(20.0)),
        Some("--bench-offline") => {
            offline_bench(seconds(20.0));
            return Ok(());
        }
        _ => {}
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Synth Lab")
            .with_inner_size(shell::DEFAULT_WINDOW_SIZE)
            .with_min_inner_size(shell::MIN_WINDOW_SIZE),
        ..Default::default()
    };
    eframe::run_native(
        "Synth Lab",
        options,
        Box::new(|cc| {
            synth_ui::theme::apply(&cc.egui_ctx);
            Ok(Box::<SynthLabApp>::default())
        }),
    )
    .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

#[derive(Debug, Default)]
struct SynthLabApp {
    model: ShellModel,
}

impl eframe::App for SynthLabApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        for action in shell::show(ui, &self.model, &mut Placeholders) {
            self.apply(ui.ctx(), action);
        }
    }
}

impl SynthLabApp {
    fn apply(&mut self, ctx: &egui::Context, action: ShellAction) {
        match action {
            ShellAction::SelectTab(tab) | ShellAction::Menu(MenuCommand::ShowTab(tab)) => {
                self.model.tab = tab;
            }
            ShellAction::Menu(MenuCommand::ToggleHelp | MenuCommand::HelpIndex) => {
                self.model.help_open ^= true;
            }
            ShellAction::Menu(MenuCommand::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            ShellAction::Menu(MenuCommand::ToggleFullScreen) => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            // Audio, projects, presets and undo are wired as their stores and features land (R4.3, R5, R7).
            ShellAction::ToggleAudio | ShellAction::Menu(_) => {}
        }
    }
}

fn live_bench(seconds: f64) -> anyhow::Result<()> {
    eprintln!(
        "live benchmark: {} tracks x {} voices, every effect on, {seconds} s",
        bench::TRACKS,
        bench::VOICES
    );
    let r = bench::run_live(bench::TRACKS, bench::VOICES, seconds)?;
    let s = &r.stats;
    let deadline_ms = r.frames_per_callback / r.sample_rate * 1000.0;
    println!(
        "sample rate        {} Hz, {:.0} frames per callback ({deadline_ms:.2} ms deadline)",
        r.sample_rate, r.frames_per_callback
    );
    println!(
        "callback time      p50 {:.0}%  p99 {:.0}%  max {:.0}% of the deadline",
        s.p50 * 100.0,
        s.p99 * 100.0,
        s.max * 100.0
    );
    println!("over the deadline  {} of {} callbacks", s.overruns, s.callbacks);
    println!("device xruns       {}", s.xruns);
    println!("dropped commands   {}", s.dropped_commands);
    println!("clock drift        {:.1} ms over {:.1} s", r.clock_drift_ms, r.seconds);
    Ok(())
}

fn offline_bench(seconds: f64) {
    eprintln!(
        "offline benchmark: {} tracks x {} voices, every effect on, {seconds} s at 48 kHz",
        bench::TRACKS,
        bench::VOICES
    );
    let r = bench::run_offline(bench::TRACKS, bench::VOICES, seconds, 48_000.0, 128);
    let s = &r.stats;
    println!("rendered           {:.1} s of audio in {:.2} s", r.audio_seconds, r.wall_seconds);
    println!("real-time factor   {:.1}x", r.realtime_factor);
    println!(
        "block time         p50 {:.0}%  p99 {:.0}%  max {:.0}% of a 128-frame deadline",
        s.p50 * 100.0,
        s.p99 * 100.0,
        s.max * 100.0
    );
}
