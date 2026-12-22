//! Synth Lab desktop app: the composition root (ports `src/app/runtime.ts`). The only crate that
//! depends on every other one. It opens the window and runs the app (`app.rs`, plan R5.7).
//!
//! `synth-lab song.synthlab.json` opens that project file; so does Finder on macOS.
//!
//! `--bench [seconds]` runs the live capacity benchmark on the default output device instead, and
//! `--bench-offline [seconds]` renders it without a device (plan R3.2). Use a release build:
//! `cargo run -p synth-app --release -- --bench`.

mod app;
mod note_router;
mod settings;
mod track_engines;

use std::path::PathBuf;

use eframe::egui;
use synth_audio::bench;
use synth_ui::shell;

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
    let files = file_arguments(&args);
    // Before the event loop: the file the app was launched with arrives while it starts.
    #[cfg(target_os = "macos")]
    let documents = synth_macos::OpenDocuments::listen(
        synth_macos::MainThreadMarker::new().expect("main runs on the main thread"),
    );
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
        Box::new(move |cc| {
            synth_ui::theme::apply(&cc.egui_ctx);
            #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
            let mut app = app::SynthLabApp::new();
            app.open_files(files);
            #[cfg(target_os = "macos")]
            {
                app.attach_window(cc);
                app.install_native_menu(&cc.egui_ctx);
                app.listen_for_documents(documents, &cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

/// The files named on the command line, made absolute. A command line that starts with an option
/// names none.
fn file_arguments(args: &[String]) -> Vec<PathBuf> {
    if args.first().is_none_or(|first| first.starts_with('-')) {
        return Vec::new();
    }
    args.iter()
        .filter(|a| !a.starts_with('-'))
        .map(|a| std::path::absolute(a).unwrap_or_else(|_| PathBuf::from(a)))
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn files(args: &[&str]) -> Vec<PathBuf> {
        file_arguments(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_path_on_the_command_line_is_a_file_to_open() {
        assert_eq!(files(&["/tmp/a b.synthlab.json"]), [PathBuf::from("/tmp/a b.synthlab.json")]);
        let here = std::env::current_dir().expect("a current directory");
        assert_eq!(files(&["song.synthlab.json"]), [here.join("song.synthlab.json")]);
        assert_eq!(files(&[]), Vec::<PathBuf>::new());
        assert_eq!(files(&["-psn_0_12345"]), Vec::<PathBuf>::new());
        assert_eq!(files(&["-AppleLanguages", "(en)"]), Vec::<PathBuf>::new());
    }
}
