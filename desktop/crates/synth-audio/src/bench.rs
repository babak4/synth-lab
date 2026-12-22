//! Capacity benchmark (plan R3.2; ports `bench.html` and `src/bench/main.ts`): 8 tracks × 8 held
//! voices of the JS bench patch with distortion, ping-pong delay and hall reverb, through the same
//! graph the app uses.
//!
//! - [`run_live`] plays it on the default output device and reports callback time per block
//!   against the deadline (p50, p99, max), callbacks over the deadline, device xruns and how far
//!   the audio clock drifted from wall-clock time.
//! - [`run_offline`] renders it as fast as possible without a device and reports the real-time
//!   factor (plan milestone M1 asks for at least 4×).

use std::sync::Arc;
use std::time::{Duration, Instant};

use synth_core::contracts::{AudioHost, HostError, Patch, SynthEngine};
use synth_core::params::{LfoDestination, ReverbSize, SubWaveform, Waveform, WaveformOrOff};

use crate::bridge::{Controller, RealEngine};
use crate::host::{Host, PREFERRED_BUFFER};
use crate::shared::CallbackStats;

pub const TRACKS: usize = 8;
pub const VOICES: usize = 8;

/// Master level of an unmuted live run, in dB.
const BENCH_MASTER_DB: f64 = -24.0;

/// How to run the live benchmark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveOptions {
    pub seconds: f64,
    /// Frames per callback to ask the device for.
    pub buffer: u32,
    /// Master gain 0: the same DSP work, and nothing is heard.
    pub mute: bool,
}

impl Default for LiveOptions {
    fn default() -> Self {
        LiveOptions { seconds: 20.0, buffer: PREFERRED_BUFFER, mute: false }
    }
}

/// The JS bench patch (`src/bench/main.ts`) with every effect on.
pub fn bench_patch() -> Patch {
    let mut patch = Patch { name: "bench".into(), ..Patch::default() };
    let p = &mut patch.params;
    p.osc_a_waveform = Waveform::Sawtooth;
    p.osc_b_waveform = WaveformOrOff::Pulse;
    p.mix_osc_b = 0.6;
    p.mix_sub = 0.4;
    p.sub_waveform = SubWaveform::Sine;
    p.mix_noise = 0.05;
    p.osc_b_fine = 12.0;
    p.filter_cutoff = 1800.0;
    p.filter_resonance = 6.0;
    p.filter_env_amount = 0.5;
    p.lfo_depth = 0.3;
    p.lfo_destination = LfoDestination::Cutoff;
    p.amp_env_sustain = 1.0;
    p.dist_on = true;
    p.delay_on = true;
    p.delay_pingpong = true;
    p.delay_feedback = 0.6;
    p.reverb_on = true;
    p.reverb_size = ReverbSize::Hall;
    patch
}

/// Adds the tracks and holds the notes, as the JS bench does.
fn load(c: &Arc<Controller>, tracks: usize, voices: usize) -> Vec<RealEngine> {
    let patch = bench_patch();
    (0..tracks)
        .map(|t| {
            let mut e = RealEngine::new(c, patch.clone()).expect("at most eight tracks");
            for v in 0..voices {
                e.note_on((36 + t * 3 + v * 2) as u8, 100, None);
            }
            e
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveReport {
    pub tracks: usize,
    pub voices_per_track: usize,
    pub seconds: f64,
    pub sample_rate: f64,
    /// What was asked of the device; `stats` has what it gave.
    pub requested_buffer: u32,
    /// Average frames per callback.
    pub frames_per_callback: f64,
    /// Load is callback time divided by the duration of the audio it rendered. The counts and the
    /// maximum are of the measured window; the quantiles include the loading, too short to move them.
    pub stats: CallbackStats,
    /// The same, up to the start of the window: the stream opening and the tracks loading.
    pub loading: CallbackStats,
    /// Wall-clock time minus audio-clock time over the run, in ms. Large and growing means the
    /// audio thread fell behind.
    pub clock_drift_ms: f64,
}

/// The host of a live run, not yet started. The level is set first, so that the graph a start
/// builds has it from its first callback.
fn live_host(options: LiveOptions) -> (Arc<Controller>, Host) {
    let c = Controller::new();
    let mut host = Host::with_buffer(Arc::clone(&c), options.buffer);
    host.set_master_volume_db(if options.mute { f64::NEG_INFINITY } else { BENCH_MASTER_DB });
    (c, host)
}

/// Plays the benchmark on the default output.
pub fn run_live(tracks: usize, voices: usize, options: LiveOptions) -> Result<LiveReport, HostError> {
    let (c, mut host) = live_host(options);
    host.start()?;
    let engines = load(&c, tracks, voices);
    // Let the tracks load and the convolvers settle before measuring.
    std::thread::sleep(Duration::from_millis(500));
    let shared = c.shared().ok_or_else(|| HostError("the device closed".into()))?;
    let (audio0, wall0, loading) = (host.current_time().0, Instant::now(), shared.callback_stats());
    shared.take_max_load();
    std::thread::sleep(Duration::from_secs_f64(options.seconds));
    let (audio, wall) = (host.current_time().0 - audio0, wall0.elapsed().as_secs_f64());
    let stats = window(&shared.callback_stats(), &loading);
    let callbacks = stats.callbacks;
    let report = LiveReport {
        tracks,
        voices_per_track: voices,
        seconds: wall,
        sample_rate: host.sample_rate(),
        requested_buffer: options.buffer,
        frames_per_callback: if callbacks == 0 { 0.0 } else { audio * host.sample_rate() / callbacks as f64 },
        stats,
        loading,
        clock_drift_ms: (wall - audio) * 1000.0,
    };
    drop(engines);
    host.stop()?;
    Ok(report)
}

/// The counts of `end` since `start`; the rest as `end` has it.
fn window(end: &CallbackStats, start: &CallbackStats) -> CallbackStats {
    CallbackStats {
        callbacks: end.callbacks - start.callbacks,
        overruns: end.overruns - start.overruns,
        xruns: end.xruns - start.xruns,
        dropped_commands: end.dropped_commands - start.dropped_commands,
        ..end.clone()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OfflineReport {
    pub tracks: usize,
    pub voices_per_track: usize,
    pub audio_seconds: f64,
    pub wall_seconds: f64,
    /// Audio seconds rendered per wall-clock second.
    pub realtime_factor: f64,
    pub stats: CallbackStats,
}

/// Renders `seconds` of the benchmark at `sample_rate` in `callback`-frame blocks, without a device.
pub fn run_offline(
    tracks: usize,
    voices: usize,
    seconds: f64,
    sample_rate: f64,
    callback: usize,
) -> OfflineReport {
    let c = Controller::new();
    let mut graph = c.connect(sample_rate);
    let engines = load(&c, tracks, voices);
    let mut buf = vec![0.0f32; callback * 2];
    // Apply the commands and warm up before timing.
    for _ in 0..(sample_rate * 0.5) as usize / callback {
        graph.render(&mut buf, 2);
    }
    let shared = c.shared().expect("connected");
    let blocks = (seconds * sample_rate / callback as f64).ceil() as usize;
    let started = Instant::now();
    for _ in 0..blocks {
        graph.render(&mut buf, 2);
    }
    let wall = started.elapsed().as_secs_f64();
    let audio = (blocks * callback) as f64 / sample_rate;
    drop(engines);
    OfflineReport {
        tracks,
        voices_per_track: voices,
        audio_seconds: audio,
        wall_seconds: wall,
        realtime_factor: audio / wall,
        stats: shared.callback_stats(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_bench_renders_every_track_and_reports_load() {
        let r = run_offline(2, 2, 0.2, 48_000.0, 256);
        assert!(r.realtime_factor > 0.0 && r.realtime_factor.is_finite());
        assert!(r.stats.callbacks > 0);
        assert!((r.audio_seconds - 0.2).abs() < 0.01);
        assert_eq!((r.stats.min_frames, r.stats.max_frames), (256, 256));
    }

    /// Loads the whole bench into the graph a start would build, and returns what its first
    /// callbacks write, at 96 kHz and a 256-frame buffer. No device is opened.
    fn first_callbacks(mute: bool) -> Vec<Vec<f32>> {
        let (c, _host) = live_host(LiveOptions { mute, ..LiveOptions::default() });
        let mut graph = c.connect(96_000.0);
        let engines = load(&c, TRACKS, VOICES);
        let callbacks = (0..100)
            .map(|_| {
                // Not zeros, so a callback that wrote nothing is noticed.
                let mut buf = vec![1.0f32; 256 * 2];
                graph.render(&mut buf, 2);
                buf
            })
            .collect();
        drop(engines);
        callbacks
    }

    #[test]
    fn the_measured_window_leaves_out_the_counts_from_loading() {
        let shared = crate::shared::Shared::new(48_000.0);
        shared.record_load(256, 2.0);
        shared.count_xrun();
        let loading = shared.callback_stats();
        shared.take_max_load();
        shared.record_load(256, 0.5);
        shared.record_load(256, 0.5);
        let w = window(&shared.callback_stats(), &loading);
        assert_eq!((w.callbacks, w.overruns, w.xruns), (2, 0, 0));
        assert!((w.max - 0.5).abs() < 1e-6);
        assert_eq!((loading.overruns, loading.xruns), (1, 1));
    }

    #[test]
    fn a_muted_live_run_is_silent_from_the_first_callback() {
        for (n, callback) in first_callbacks(true).iter().enumerate() {
            let loudest = callback.iter().fold(0.0f32, |a, s| a.max(s.abs()));
            assert_eq!(loudest, 0.0, "callback {n}");
        }
    }

    /// The measure of the test above: the same callbacks are loud without the mute.
    #[test]
    fn an_unmuted_live_run_is_heard() {
        assert!(first_callbacks(false).iter().flatten().any(|s| s.abs() > 0.001));
    }
}
