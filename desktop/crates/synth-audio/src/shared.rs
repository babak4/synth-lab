//! State the audio thread publishes with atomics: the audio clock, meter and callback statistics.
//! Only plain loads and stores; nothing here blocks.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use synth_core::contracts::MeterReading;

use crate::view::ViewCell;

/// Buckets of the callback-time histogram, each 2% of the block deadline wide; the last one holds
/// everything from 2× the deadline up.
pub const LOAD_BUCKETS: usize = 101;
const BUCKET_WIDTH: f64 = 0.02;

/// Shared between one audio graph and the UI side. A new graph (after a device change) starts a new
/// `Shared`, so the clock restarts at 0 with the stream.
#[derive(Debug)]
pub struct Shared {
    /// Frames rendered since the stream started: the audio clock.
    frames: AtomicU64,
    sample_rate: AtomicU64,
    /// `f32` bits. Peak is the maximum since the UI last read it.
    peak: AtomicU32,
    rms: AtomicU32,
    clipped: AtomicBool,
    reset_clip: AtomicBool,
    /// Commands refused because a queue was full.
    dropped: AtomicU64,
    callbacks: AtomicU64,
    /// Underruns the device reported.
    xruns: AtomicU64,
    /// Callbacks that took longer than the audio they rendered.
    overruns: AtomicU64,
    max_load: AtomicU32,
    /// Fewest and most frames one callback asked for: what the device granted.
    min_frames: AtomicU32,
    max_frames: AtomicU32,
    load_hist: [AtomicU64; LOAD_BUCKETS],
    /// Voice states and LFO phases as of the latest callback.
    pub view: ViewCell,
}

/// Callback timing as a fraction of the block deadline (1.0 means the whole block's duration).
#[derive(Debug, Clone, PartialEq)]
pub struct CallbackStats {
    pub callbacks: u64,
    pub overruns: u64,
    pub xruns: u64,
    pub dropped_commands: u64,
    /// Fewest and most frames one callback asked for (both 0 before the first).
    pub min_frames: u32,
    pub max_frames: u32,
    pub p50: f64,
    pub p99: f64,
    pub max: f64,
}

impl Shared {
    pub fn new(sample_rate: f64) -> Self {
        Shared {
            frames: AtomicU64::new(0),
            sample_rate: AtomicU64::new(sample_rate.to_bits()),
            peak: AtomicU32::new(0),
            rms: AtomicU32::new(0),
            clipped: AtomicBool::new(false),
            reset_clip: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            callbacks: AtomicU64::new(0),
            xruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            max_load: AtomicU32::new(0),
            min_frames: AtomicU32::new(u32::MAX),
            max_frames: AtomicU32::new(0),
            load_hist: std::array::from_fn(|_| AtomicU64::new(0)),
            view: ViewCell::default(),
        }
    }

    pub fn sample_rate(&self) -> f64 {
        f64::from_bits(self.sample_rate.load(Ordering::Relaxed))
    }

    /// The audio clock in frames.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Acquire)
    }

    pub(crate) fn advance(&self, n: u64) {
        self.frames.fetch_add(n, Ordering::Release);
    }

    /// Peak since the last call, RMS of the latest block, latched clip.
    pub fn take_meter(&self) -> MeterReading {
        MeterReading {
            peak: f32::from_bits(self.peak.swap(0, Ordering::Relaxed)),
            rms: f32::from_bits(self.rms.load(Ordering::Relaxed)),
            clipped: self.clipped.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn publish_meter(&self, peak: f32, rms: f32, clipped: bool) {
        // Bit patterns of non-negative floats order like the floats.
        self.peak.fetch_max(peak.max(0.0).to_bits(), Ordering::Relaxed);
        self.rms.store(rms.to_bits(), Ordering::Relaxed);
        if clipped {
            self.clipped.store(true, Ordering::Relaxed);
        }
    }

    pub fn request_clip_reset(&self) {
        self.clipped.store(false, Ordering::Relaxed);
        self.reset_clip.store(true, Ordering::Relaxed);
    }

    pub(crate) fn take_clip_reset(&self) -> bool {
        self.reset_clip.swap(false, Ordering::Relaxed)
    }

    pub(crate) fn count_dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Records one callback of `frames` frames that used `load` of its deadline.
    pub(crate) fn record_load(&self, frames: usize, load: f64) {
        let frames = u32::try_from(frames).unwrap_or(u32::MAX);
        self.min_frames.fetch_min(frames, Ordering::Relaxed);
        self.max_frames.fetch_max(frames, Ordering::Relaxed);
        self.callbacks.fetch_add(1, Ordering::Relaxed);
        if load > 1.0 {
            self.overruns.fetch_add(1, Ordering::Relaxed);
        }
        self.max_load.fetch_max((load.max(0.0) as f32).to_bits(), Ordering::Relaxed);
        let bucket = ((load / BUCKET_WIDTH) as usize).min(LOAD_BUCKETS - 1);
        self.load_hist[bucket].fetch_add(1, Ordering::Relaxed);
    }

    /// Forgets the longest callback so far and returns it, to time a window of the run on its own.
    pub(crate) fn take_max_load(&self) -> f64 {
        f64::from(f32::from_bits(self.max_load.swap(0, Ordering::Relaxed)))
    }

    pub fn callback_stats(&self) -> CallbackStats {
        let hist: Vec<u64> = self.load_hist.iter().map(|b| b.load(Ordering::Relaxed)).collect();
        let total: u64 = hist.iter().sum();
        let quantile = |q: f64| {
            let target = (total as f64 * q).ceil().max(1.0) as u64;
            let mut seen = 0;
            for (i, &n) in hist.iter().enumerate() {
                seen += n;
                if seen >= target {
                    // The bucket's upper edge, so the figure never understates the load.
                    return (i + 1) as f64 * BUCKET_WIDTH;
                }
            }
            0.0
        };
        CallbackStats {
            callbacks: self.callbacks.load(Ordering::Relaxed),
            overruns: self.overruns.load(Ordering::Relaxed),
            xruns: self.xruns.load(Ordering::Relaxed),
            dropped_commands: self.dropped(),
            min_frames: match self.min_frames.load(Ordering::Relaxed) {
                u32::MAX => 0,
                n => n,
            },
            max_frames: self.max_frames.load(Ordering::Relaxed),
            p50: if total == 0 { 0.0 } else { quantile(0.5) },
            p99: if total == 0 { 0.0 } else { quantile(0.99) },
            max: f64::from(f32::from_bits(self.max_load.load(Ordering::Relaxed))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_peak_is_the_maximum_since_the_last_read() {
        let s = Shared::new(48_000.0);
        s.publish_meter(0.5, 0.1, false);
        s.publish_meter(0.25, 0.2, false);
        let m = s.take_meter();
        assert_eq!((m.peak, m.rms, m.clipped), (0.5, 0.2, false));
        assert_eq!(s.take_meter().peak, 0.0);
        s.publish_meter(1.0, 0.5, true);
        assert!(s.take_meter().clipped);
        s.request_clip_reset();
        assert!(!s.take_meter().clipped);
        assert!(s.take_clip_reset());
    }

    #[test]
    fn callback_stats_report_quantiles_and_overruns() {
        let s = Shared::new(48_000.0);
        assert_eq!((s.callback_stats().min_frames, s.callback_stats().max_frames), (0, 0));
        for _ in 0..98 {
            s.record_load(256, 0.1);
        }
        s.record_load(512, 0.5);
        s.record_load(128, 1.5);
        let st = s.callback_stats();
        assert_eq!((st.min_frames, st.max_frames), (128, 512));
        assert_eq!((st.callbacks, st.overruns), (100, 1));
        assert!((st.p50 - 0.12).abs() < 1e-9, "{st:?}");
        assert!((st.p99 - 0.52).abs() < 1e-9, "{st:?}");
        assert!((st.max - 1.5).abs() < 1e-6);
        assert!((s.take_max_load() - 1.5).abs() < 1e-6);
        s.record_load(256, 0.25);
        assert!((s.callback_stats().max - 0.25).abs() < 1e-6);
    }
}
