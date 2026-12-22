//! Synth Lab desktop app: the composition root (ports `src/app/runtime.ts`). The only crate that
//! depends on every other one. It opens the window and runs the app (`app.rs`, plan R5.7).
//!
//! `synth-lab song.synthlab.json` opens that project file; so does Finder on macOS.
//!
//! `--bench [seconds] [--buffer <frames>] [--mute]` runs the live capacity benchmark on the default
//! output device instead, and `--bench-offline [seconds]` renders it without a device (plan R3.2).
//! Use a release build: `cargo run -p synth-app --release -- --bench`.
//!
//! For measuring the app itself (plan R8.4), `--mute` holds its output at silence and `--audio-on`
//! opens the audio device at launch, as the top-bar button does.

mod app;
mod note_router;
mod settings;
mod track_engines;

use std::path::PathBuf;

use eframe::egui;
use synth_audio::bench::{self, LiveOptions};
use synth_ui::shell;

/// Length of a benchmark run when none is given, in seconds.
const BENCH_SECONDS: f64 = 20.0;

/// Holds the app's output at silence (plan R8.4).
const MUTE: &str = "--mute";
/// Opens the audio device at launch (plan R8.4).
const AUDIO_ON: &str = "--audio-on";
const APP_FLAGS: [&str; 2] = [MUTE, AUDIO_ON];

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Command {
    App { files: Vec<PathBuf>, muted: bool, audio_on: bool },
    LiveBench(LiveOptions),
    OfflineBench(f64),
}

/// Reads the command line. The benchmarks refuse anything they do not know; the app ignores it, as
/// macOS passes options of its own.
fn parse(args: &[String]) -> Result<Command, String> {
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("--bench") => Ok(Command::LiveBench(live_options(rest)?)),
        Some("--bench-offline") => match rest {
            [] => Ok(Command::OfflineBench(BENCH_SECONDS)),
            [length] => Ok(Command::OfflineBench(bench_seconds(length)?)),
            _ => Err("--bench-offline takes a number of seconds and nothing else".to_owned()),
        },
        _ => Ok(Command::App {
            files: file_arguments(args),
            muted: args.iter().any(|a| a == MUTE),
            audio_on: args.iter().any(|a| a == AUDIO_ON),
        }),
    }
}

fn live_options(args: &[String]) -> Result<LiveOptions, String> {
    let mut options = LiveOptions { seconds: BENCH_SECONDS, ..LiveOptions::default() };
    let mut length_given = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mute" => options.mute = true,
            "--buffer" => {
                options.buffer = args
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("--buffer needs a number of frames")?;
            }
            length if !length_given && !length.starts_with('-') => {
                options.seconds = bench_seconds(length)?;
                length_given = true;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}`; --bench takes seconds, --buffer <frames> and --mute"
                ));
            }
        }
    }
    Ok(options)
}

fn bench_seconds(arg: &str) -> Result<f64, String> {
    arg.parse()
        .ok()
        .filter(|s: &f64| s.is_finite() && *s > 0.0)
        .ok_or_else(|| format!("`{arg}` is not a number of seconds"))
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (files, muted, audio_on) = match parse(&args).map_err(anyhow::Error::msg)? {
        Command::App { files, muted, audio_on } => (files, muted, audio_on),
        Command::LiveBench(options) => return live_bench(options),
        Command::OfflineBench(seconds) => {
            offline_bench(seconds);
            return Ok(());
        }
    };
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
            // Muted first: the device must open silent.
            if muted {
                app.keep_muted();
            }
            if audio_on {
                app.start_audio();
            }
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

/// The files named on the command line, made absolute. The app's own flags are passed over; a
/// command line that otherwise starts with an option is the system's, and names none.
fn file_arguments(args: &[String]) -> Vec<PathBuf> {
    let mut args = args.iter().filter(|a| !APP_FLAGS.contains(&a.as_str())).peekable();
    if args.peek().is_none_or(|first| first.starts_with('-')) {
        return Vec::new();
    }
    args.filter(|a| !a.starts_with('-'))
        .map(|a| std::path::absolute(a).unwrap_or_else(|_| PathBuf::from(a)))
        .collect()
}

fn live_bench(options: LiveOptions) -> anyhow::Result<()> {
    eprintln!(
        "live benchmark: {} tracks x {} voices, every effect on, {} s{}",
        bench::TRACKS,
        bench::VOICES,
        options.seconds,
        if options.mute { ", muted" } else { "" }
    );
    let r = bench::run_live(bench::TRACKS, bench::VOICES, options)?;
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
    println!(
        "buffer             {} frames asked, {} to {} granted per callback",
        r.requested_buffer, s.min_frames, s.max_frames
    );
    println!("over the deadline  {} of {} callbacks", s.overruns, s.callbacks);
    println!("device xruns       {}", s.xruns);
    println!(
        "while loading      {} over the deadline, {} xruns, max {:.0}% (not in the counts above)",
        r.loading.overruns,
        r.loading.xruns,
        r.loading.max * 100.0
    );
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
    use synth_audio::host;

    use super::*;

    fn parsed(args: &[&str]) -> Result<Command, String> {
        parse(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    }

    fn live(seconds: f64, buffer: u32, mute: bool) -> Command {
        Command::LiveBench(LiveOptions { seconds, buffer, mute })
    }

    #[test]
    fn the_live_bench_takes_a_length_a_buffer_size_and_mute() {
        assert_eq!(parsed(&["--bench"]), Ok(live(20.0, host::PREFERRED_BUFFER, false)));
        assert_eq!(parsed(&["--bench", "--mute"]), Ok(live(20.0, host::PREFERRED_BUFFER, true)));
        assert_eq!(parsed(&["--bench", "1800", "--buffer", "256", "--mute"]), Ok(live(1800.0, 256, true)));
        assert_eq!(parsed(&["--bench", "--mute", "--buffer", "256", "5"]), Ok(live(5.0, 256, true)));
    }

    /// A misspelt `--mute` must not leave the run audible.
    #[test]
    fn the_benches_refuse_what_they_do_not_understand() {
        for args in [
            &["--bench", "--muted"][..],
            &["--bench", "-mute"],
            &["--bench", "ten"],
            &["--bench", "-1"],
            &["--bench", "inf"],
            &["--bench", "--buffer"],
            &["--bench", "--buffer", "--mute"],
            &["--bench", "--buffer", "0"],
            &["--bench", "5", "10"],
            &["--bench-offline", "--mute"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
        assert_eq!(parsed(&["--bench-offline"]), Ok(Command::OfflineBench(20.0)));
        assert_eq!(parsed(&["--bench-offline", "5"]), Ok(Command::OfflineBench(5.0)));
    }

    #[test]
    fn the_app_can_start_muted_and_with_audio_on() {
        let app = |files: &[&str], muted, audio_on| {
            Ok(Command::App { files: files.iter().map(PathBuf::from).collect(), muted, audio_on })
        };
        assert_eq!(parsed(&[]), app(&[], false, false));
        assert_eq!(parsed(&["--mute"]), app(&[], true, false));
        assert_eq!(parsed(&["--mute", "--audio-on"]), app(&[], true, true));
        assert_eq!(parsed(&["/tmp/a.synthlab.json"]), app(&["/tmp/a.synthlab.json"], false, false));
        assert_eq!(parsed(&["-psn_0_12345"]), app(&[], false, false));
    }

    /// The app's own flags do not stop a file named after them from opening.
    #[test]
    fn a_file_named_with_the_apps_flags_is_opened() {
        let app = |muted, audio_on| {
            Ok(Command::App { files: vec![PathBuf::from("/tmp/a.synthlab.json")], muted, audio_on })
        };
        assert_eq!(parsed(&["--mute", "/tmp/a.synthlab.json"]), app(true, false));
        assert_eq!(parsed(&["--mute", "--audio-on", "/tmp/a.synthlab.json"]), app(true, true));
        assert_eq!(parsed(&["--audio-on", "/tmp/a.synthlab.json", "--mute"]), app(true, true));
    }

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
