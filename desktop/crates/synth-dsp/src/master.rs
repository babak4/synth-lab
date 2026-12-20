//! Master chain (ports `src/audio/master-chain.ts`, plan R2.6 / JS T1.1):
//!
//! ```text
//! input → master gain (dB, ramped) → limiter → meter tap → hard clipper → output
//! ```
//!
//! Safety (PRD 7.4): the limiter and clipper have no bypass and are not exposed through
//! [`MasterChain`]. The clipper guarantees `|output| <= 1` even where the limiter overshoots.
//! Master volume starts at -12 dB.
//!
//! Differences from the JS chain, all deliberate:
//! - The JS limiter is a `DynamicsCompressorNode` (threshold -1 dB, knee 0, ratio 20, attack 1 ms,
//!   release 100 ms). [`Limiter`] keeps those numbers but is a plain stereo-linked peak
//!   compressor with a 1 ms look-ahead instead of Chromium's 6 ms pre-delay, and it applies no
//!   automatic make-up gain (Chromium adds about +0.57 dB for these settings). So master gain in
//!   dB is exact below the threshold.
//! - The JS meter latches "clipped" only when a read finds a post-limiter sample >= 0.999 (it
//!   relies on the compressor's make-up and overshoot to get there). Here the latch is set on
//!   the audio thread whenever the signal after master gain (before the limiter) or after the
//!   limiter reaches 0.999, so a hot signal always lights it even though the limiter holds the
//!   output down.
//! - The meter reads the mono downmix, as `AnalyserNode` does. `peak` is the peak since the last
//!   [`MasterChain::read_meter`]; `rms` is over the latest [`METER_WINDOW`] samples (the JS
//!   analyser's `fftSize`).

use synth_core::contracts::{MeterReading, SampleTime};

use crate::process::ProcessStereo;

pub const DEFAULT_MASTER_DB: f64 = -12.0;
/// At or below this the master gain is exactly 0 (the fader's "minus infinity").
pub const MASTER_FLOOR_DB: f64 = -60.0;
/// Time for a volume change to (almost) settle; the ramp is `setTargetAtTime` with tau = 1/3 of it.
pub const VOLUME_RAMP_S: f64 = 0.015;
/// A sample at or above this level latches the clip flag.
pub const CLIP_LEVEL: f32 = 0.999;
/// Samples the meter's RMS covers (the JS analyser's `fftSize`).
pub const METER_WINDOW: usize = 2048;

/// Master fader dB to linear gain; [`MASTER_FLOOR_DB`] and below are silent.
pub fn db_to_gain(db: f64) -> f64 {
    if db <= MASTER_FLOOR_DB { 0.0 } else { synth_core::db::from_db(db) }
}

/// One-pole coefficient reaching 1 - 1/e of the way in `seconds`.
fn one_pole(seconds: f64, sample_rate: f64) -> f64 {
    1.0 - (-1.0 / (seconds * sample_rate)).exp()
}

/// Stereo-linked peak limiter with the JS chain's compressor settings.
#[derive(Debug, Clone)]
pub struct Limiter {
    attack: f64,
    release: f64,
    /// Smoothed gain reduction in dB (>= 0).
    reduction_db: f64,
    delay_l: Box<[f32]>,
    delay_r: Box<[f32]>,
    pos: usize,
}

impl Limiter {
    pub const THRESHOLD_DB: f64 = -1.0;
    pub const RATIO: f64 = 20.0;
    pub const ATTACK_S: f64 = 0.001;
    pub const RELEASE_S: f64 = 0.1;
    /// The detector sees the signal this far ahead of the gain stage.
    pub const LOOKAHEAD_S: f64 = 0.001;

    pub fn new(sample_rate: f64) -> Self {
        let n = ((Self::LOOKAHEAD_S * sample_rate).round() as usize).max(1);
        Self {
            attack: one_pole(Self::ATTACK_S, sample_rate),
            release: one_pole(Self::RELEASE_S, sample_rate),
            reduction_db: 0.0,
            delay_l: vec![0.0; n].into_boxed_slice(),
            delay_r: vec![0.0; n].into_boxed_slice(),
            pos: 0,
        }
    }

    /// Static curve: output level (dB) for a steady input level (dB).
    pub fn static_output_db(input_db: f64) -> f64 {
        if input_db <= Self::THRESHOLD_DB {
            input_db
        } else {
            Self::THRESHOLD_DB + (input_db - Self::THRESHOLD_DB) / Self::RATIO
        }
    }

    /// Current gain reduction in dB (0 when idle).
    pub fn reduction_db(&self) -> f64 {
        self.reduction_db
    }

    /// Latency in samples (the look-ahead).
    pub fn latency(&self) -> usize {
        self.delay_l.len()
    }

    /// One stereo frame in, the frame from [`Self::latency`] samples ago out, gain-reduced.
    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let level = f64::from(l.abs().max(r.abs()));
        let target = if level > 0.0 {
            let over = 20.0 * level.log10() - Self::THRESHOLD_DB;
            if over > 0.0 { over * (1.0 - 1.0 / Self::RATIO) } else { 0.0 }
        } else {
            0.0
        };
        let coef = if target > self.reduction_db { self.attack } else { self.release };
        self.reduction_db += (target - self.reduction_db) * coef;
        let gain = if self.reduction_db > 1e-9 { 10f64.powf(-self.reduction_db / 20.0) as f32 } else { 1.0 };
        let (dl, dr) = (self.delay_l[self.pos], self.delay_r[self.pos]);
        self.delay_l[self.pos] = l;
        self.delay_r[self.pos] = r;
        self.pos = (self.pos + 1) % self.delay_l.len();
        (dl * gain, dr * gain)
    }
}

/// The master chain. Owned by the audio thread; `read_meter` results go to the UI via atomics.
#[derive(Debug, Clone)]
pub struct MasterChain {
    gain: f64,
    target_gain: f64,
    ramp: f64,
    limiter: Limiter,
    ring: Box<[f32]>,
    ring_pos: usize,
    peak: f32,
    clipped: bool,
}

impl MasterChain {
    pub fn new(sample_rate: f64, initial_db: f64) -> Self {
        let g = db_to_gain(initial_db);
        Self {
            gain: g,
            target_gain: g,
            ramp: one_pole(VOLUME_RAMP_S / 3.0, sample_rate),
            limiter: Limiter::new(sample_rate),
            ring: vec![0.0; METER_WINDOW].into_boxed_slice(),
            ring_pos: 0,
            peak: 0.0,
            clipped: false,
        }
    }

    /// Ramps to the new level from the next sample processed (like `setTargetAtTime` at
    /// `currentTime`, tau = 5 ms).
    pub fn set_volume_db(&mut self, db: f64) {
        self.target_gain = db_to_gain(db);
    }

    /// The master gain as it is right now (linear, mid-ramp if one is running).
    pub fn current_gain(&self) -> f64 {
        self.gain
    }

    /// Peak since the last read, RMS of the latest [`METER_WINDOW`] samples, and the clip latch.
    pub fn read_meter(&mut self) -> MeterReading {
        let sum: f64 = self.ring.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
        let reading = MeterReading {
            peak: self.peak,
            rms: (sum / METER_WINDOW as f64).sqrt() as f32,
            clipped: self.clipped,
        };
        self.peak = 0.0;
        reading
    }

    pub fn reset_clip(&mut self) {
        self.clipped = false;
    }
}

impl ProcessStereo for MasterChain {
    /// Processes `left`/`right` in place.
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], _start: SampleTime) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.gain != self.target_gain {
                self.gain += (self.target_gain - self.gain) * self.ramp;
                if (self.gain - self.target_gain).abs() < 1e-7 {
                    self.gain = self.target_gain;
                }
            }
            let g = self.gain as f32;
            let (il, ir) = (*l * g, *r * g);
            if il.abs().max(ir.abs()) >= CLIP_LEVEL {
                self.clipped = true;
            }
            let (ol, or) = self.limiter.process_frame(il, ir);
            let m = ol.midpoint(or);
            self.ring[self.ring_pos] = m;
            self.ring_pos = (self.ring_pos + 1) % METER_WINDOW;
            self.peak = self.peak.max(m.abs());
            if m.abs() >= CLIP_LEVEL {
                self.clipped = true;
            }
            *l = ol.clamp(-1.0, 1.0);
            *r = or.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{max_step, peak, rms, to_db};
    use crate::process::BLOCK;

    const SR: f64 = 48000.0;

    fn sine(hz: f64, amp: f64, i: usize) -> f32 {
        (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32
    }

    /// Renders `n` samples of a sine (both channels) through `chain`, calling `at(block_start,
    /// chain)` before each block; returns the left channel.
    fn run(
        chain: &mut MasterChain,
        hz: f64,
        amp: impl Fn(usize) -> f64,
        n: usize,
        mut at: impl FnMut(usize, &mut MasterChain),
    ) -> Vec<f32> {
        let mut out = vec![0.0; n];
        let mut right = [0.0f32; BLOCK];
        for (b, block) in out.chunks_mut(BLOCK).enumerate() {
            let s0 = b * BLOCK;
            at(s0, chain);
            for (j, v) in block.iter_mut().enumerate() {
                *v = sine(hz, amp(s0 + j), s0 + j);
                right[j] = *v;
            }
            let len = block.len();
            chain.process_stereo(block, &mut right[..len], SampleTime(s0 as u64));
        }
        out
    }

    fn render(amp: f64, db: f64, seconds: f64) -> Vec<f32> {
        let mut chain = MasterChain::new(SR, db);
        run(&mut chain, 1000.0, |_| amp, (SR * seconds) as usize, |_, _| {})
    }

    #[test]
    fn starts_at_minus_12_db_and_gain_is_exact() {
        let out = render(0.5, DEFAULT_MASTER_DB, 0.5);
        let tail = &out[(SR * 0.2) as usize..];
        let expected = to_db(0.5 / 2f64.sqrt()) - 12.0;
        assert!((to_db(rms(tail)) - expected).abs() < 0.01, "{} vs {expected}", to_db(rms(tail)));
        assert_eq!(db_to_gain(-60.0), 0.0);
        assert!((db_to_gain(-6.0) - 0.501_187).abs() < 1e-6);
    }

    #[test]
    fn volume_follows_db_and_minus_60_is_silent() {
        let quiet = render(0.5, -12.0, 0.5);
        let loud = render(0.5, -6.0, 0.5);
        let from = (SR * 0.2) as usize;
        let diff = to_db(rms(&loud[from..])) - to_db(rms(&quiet[from..]));
        assert!((diff - 6.0).abs() < 0.01, "{diff}");
        assert_eq!(peak(&render(0.5, -60.0, 0.5)), 0.0);
    }

    #[test]
    fn volume_changes_ramp_without_clicks() {
        let mut chain = MasterChain::new(SR, -30.0);
        let change = (SR * 0.3) as usize;
        let out = run(
            &mut chain,
            200.0,
            |_| 0.8,
            SR as usize,
            |s, c| {
                if s == change / BLOCK * BLOCK {
                    c.set_volume_db(0.0);
                }
            },
        );
        assert!(max_step(&out) < 0.04, "{}", max_step(&out));
        // Settled at 0 dB: 0.8 sits below the -1 dB threshold, so no limiting.
        assert!((peak(&out[(SR * 0.6) as usize..]) - 0.8).abs() < 0.005);
        // Ramp to -60 lands on exact silence.
        let mut chain = MasterChain::new(SR, 0.0);
        let out = run(
            &mut chain,
            200.0,
            |_| 0.8,
            SR as usize / 2,
            |s, c| {
                if s == 0 {
                    c.set_volume_db(-60.0);
                }
            },
        );
        assert_eq!(chain.current_gain(), 0.0);
        assert_eq!(peak(&out[(SR * 0.3) as usize..]), 0.0);
    }

    #[test]
    fn never_exceeds_full_scale_even_overdriven_by_18_db() {
        let out = render(8.0, 0.0, 0.3);
        assert!(peak(&out) <= 1.0);
        // The limiter does real work: near its static curve, not a hard-clipped square.
        let tail = &out[(SR * 0.1) as usize..];
        assert!(to_db(peak(tail)) > -3.0);
        let square_rms = 1.0;
        assert!(rms(tail) < 0.8 * square_rms, "rms {}", rms(tail));
    }

    #[test]
    fn limiter_holds_peaks_near_its_static_curve() {
        for (hz, amp_db) in [(1000.0, 6.0), (100.0, 12.0), (5000.0, 18.0)] {
            let mut lim = Limiter::new(SR);
            let amp = synth_core::db::from_db(amp_db);
            let out: Vec<f32> = (0..(SR * 0.5) as usize)
                .map(|i| lim.process_frame(sine(hz, amp, i), sine(hz, amp, i)).0)
                .collect();
            let settled = to_db(peak(&out[(SR * 0.3) as usize..]));
            let ceiling = Limiter::static_output_db(amp_db);
            assert!(
                settled <= ceiling + 1.0 && settled > ceiling - 1.5,
                "{hz} Hz +{amp_db} dB: {settled} vs {ceiling}"
            );
        }
        // Below threshold the limiter is transparent (apart from its look-ahead delay).
        let mut lim = Limiter::new(SR);
        let lat = lim.latency();
        let out: Vec<f32> = (0..4800).map(|i| lim.process_frame(sine(440.0, 0.5, i), 0.0).0).collect();
        for (i, v) in out.iter().enumerate().skip(lat) {
            assert!((v - sine(440.0, 0.5, i - lat)).abs() < 1e-6);
        }
        assert_eq!(lim.reduction_db(), 0.0);
    }

    #[test]
    fn meter_reports_peak_rms_and_latches_clip_until_reset() {
        let mut chain = MasterChain::new(SR, 0.0);
        let hot_from = (SR * 0.5) as usize;
        let (quiet_at, hot_at) = ((SR * 0.4) as usize / BLOCK * BLOCK, (SR * 0.9) as usize / BLOCK * BLOCK);
        let mut readings = Vec::new();
        run(
            &mut chain,
            1000.0,
            |i| if i < hot_from { 0.25 } else { 2.0 },
            SR as usize,
            |s, c| {
                if s == quiet_at {
                    readings.push(c.read_meter());
                } else if s == hot_at {
                    readings.push(c.read_meter());
                    c.reset_clip();
                    readings.push(c.read_meter());
                }
            },
        );
        let (quiet, hot, after) = (readings[0], readings[1], readings[2]);
        assert!(quiet.peak > 0.24 && quiet.peak < 0.26, "{quiet:?}");
        assert!((quiet.rms - 0.25 / 2f32.sqrt()).abs() < 0.005, "{quiet:?}");
        assert!(!quiet.clipped);
        assert!(hot.clipped);
        assert!(hot.peak > 0.85, "{hot:?}");
        assert!(!after.clipped);
        assert_eq!(after.peak, 0.0, "peak resets on read");
        // …and latches again as soon as hot audio flows.
        let mut l = [1.5f32; BLOCK];
        let mut r = [1.5f32; BLOCK];
        chain.process_stereo(&mut l, &mut r, SampleTime(0));
        assert!(chain.read_meter().clipped);
    }

    #[test]
    fn known_sine_meters_as_expected() {
        let mut chain = MasterChain::new(SR, 0.0);
        // 750 Hz has exactly 32 periods in the 2048-sample window.
        run(&mut chain, 750.0, |_| 0.5, 9600, |_, _| {});
        let m = chain.read_meter();
        assert!((m.peak - 0.5).abs() < 1e-3, "{m:?}");
        assert!((m.rms - 0.5 / 2f32.sqrt()).abs() < 1e-4, "{m:?}");
        assert!(!m.clipped);
    }
}
