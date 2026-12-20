//! `Analyser` (plan R2.6, JS T2.3): an `AnalyserNode` emulation for the visualisers, fed with
//! the scope sample blocks the audio thread sends to the UI.
//!
//! It follows the Web Audio spec's analyser algorithm: the latest `fft_size` samples, a Blackman
//! window (alpha 0.16), an FFT scaled by `1 / fft_size`, smoothing over time
//! (`X = tau * X_prev + (1 - tau) * |X|`), then dB. So a full-scale sine centred on a bin reads
//! `20 * log10(0.42 / 2) = -13.6 dB`, exactly as `getFloatFrequencyData` does, and the spectrum
//! plot's `min_decibels..max_decibels` (-100 to -30 by default) ports unchanged.
//!
//! Runs on the UI thread. It allocates only in its constructor. Reads take `&self` (the
//! [`AnalyserLike`] contract), so the FFT buffers and smoothing state live in a `RefCell`.

use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use synth_core::contracts::AnalyserLike;

pub const DEFAULT_FFT_SIZE: usize = 2048;
pub const DEFAULT_SMOOTHING: f64 = 0.8;
pub const DEFAULT_MIN_DECIBELS: f32 = -100.0;
pub const DEFAULT_MAX_DECIBELS: f32 = -30.0;

struct Fft {
    plan: Arc<dyn RealToComplex<f64>>,
    input: Vec<f64>,
    output: Vec<Complex<f64>>,
    scratch: Vec<Complex<f64>>,
    /// Smoothed linear magnitudes, `fft_size / 2` bins.
    smoothed: Vec<f64>,
}

pub struct Analyser {
    fft_size: usize,
    smoothing: f64,
    min_db: f32,
    max_db: f32,
    window: Box<[f64]>,
    /// The latest `fft_size` samples; `write` is the oldest.
    ring: Box<[f32]>,
    write: usize,
    fft: RefCell<Fft>,
}

impl fmt::Debug for Analyser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Analyser")
            .field("fft_size", &self.fft_size)
            .field("smoothing", &self.smoothing)
            .field("min_db", &self.min_db)
            .field("max_db", &self.max_db)
            .finish_non_exhaustive()
    }
}

impl Default for Analyser {
    fn default() -> Self {
        Self::new(DEFAULT_FFT_SIZE, DEFAULT_SMOOTHING)
    }
}

impl Analyser {
    /// `fft_size` must be a power of two from 32 to 32768 (as `AnalyserNode`); `smoothing` is
    /// `smoothingTimeConstant`, clamped to 0 to 1.
    pub fn new(fft_size: usize, smoothing: f64) -> Self {
        assert!(fft_size.is_power_of_two() && (32..=32768).contains(&fft_size), "fft_size {fft_size}");
        let plan = RealFftPlanner::<f64>::new().plan_fft_forward(fft_size);
        let n = fft_size as f64;
        let tau = 2.0 * std::f64::consts::PI;
        let window = (0..fft_size)
            .map(|i| {
                let x = i as f64 / n;
                0.42 - 0.5 * (tau * x).cos() + 0.08 * (2.0 * tau * x).cos()
            })
            .collect();
        let fft = Fft {
            input: plan.make_input_vec(),
            output: plan.make_output_vec(),
            scratch: plan.make_scratch_vec(),
            smoothed: vec![0.0; fft_size / 2],
            plan,
        };
        Self {
            fft_size,
            smoothing: smoothing.clamp(0.0, 1.0),
            min_db: DEFAULT_MIN_DECIBELS,
            max_db: DEFAULT_MAX_DECIBELS,
            window,
            ring: vec![0.0; fft_size].into_boxed_slice(),
            write: 0,
            fft: RefCell::new(fft),
        }
    }

    pub fn smoothing(&self) -> f64 {
        self.smoothing
    }

    pub fn set_smoothing(&mut self, smoothing: f64) {
        self.smoothing = smoothing.clamp(0.0, 1.0);
    }

    /// Sets the byte-data range; ignored unless `min < max` (as `AnalyserNode`, which throws).
    pub fn set_decibel_range(&mut self, min_db: f32, max_db: f32) {
        if min_db < max_db {
            self.min_db = min_db;
            self.max_db = max_db;
        }
    }

    /// Appends samples (oldest first); only the latest `fft_size` are kept.
    pub fn push(&mut self, samples: &[f32]) {
        let n = self.fft_size;
        let samples = &samples[samples.len().saturating_sub(n)..];
        for &s in samples {
            self.ring[self.write] = s;
            self.write = (self.write + 1) % n;
        }
    }

    /// Forgets the samples and the smoothing history.
    pub fn clear(&mut self) {
        self.ring.fill(0.0);
        self.write = 0;
        self.fft.get_mut().smoothed.fill(0.0);
    }

    fn sample(&self, i: usize) -> f32 {
        self.ring[(self.write + i) % self.fft_size]
    }

    /// `getFloatTimeDomainData`: the latest samples, oldest first; extra output is left alone and
    /// a shorter `out` gets the first (oldest) `out.len()` of them.
    pub fn get_float_time_domain_data(&self, out: &mut [f32]) {
        for (i, o) in out.iter_mut().take(self.fft_size).enumerate() {
            *o = self.sample(i);
        }
    }

    /// `getByteTimeDomainData`: `128 * (1 + x)`, clamped to 0 to 255.
    pub fn get_byte_time_domain_data(&self, out: &mut [u8]) {
        for (i, o) in out.iter_mut().take(self.fft_size).enumerate() {
            *o = (128.0 * (1.0 + self.sample(i))).floor().clamp(0.0, 255.0) as u8;
        }
    }

    /// Runs the FFT and the smoothing step (each call is one smoothing step, as in browsers when
    /// called once per animation frame).
    fn analyse(&self) -> std::cell::RefMut<'_, Fft> {
        let mut fft = self.fft.borrow_mut();
        let f = &mut *fft;
        for (i, v) in f.input.iter_mut().enumerate() {
            *v = f64::from(self.sample(i)) * self.window[i];
        }
        f.plan
            .process_with_scratch(&mut f.input, &mut f.output, &mut f.scratch)
            .expect("buffers come from the plan");
        let scale = 1.0 / self.fft_size as f64;
        let tau = self.smoothing;
        for (s, c) in f.smoothed.iter_mut().zip(&f.output) {
            let m = c.norm() * scale;
            let v = tau * *s + (1.0 - tau) * m;
            *s = if v.is_finite() { v } else { 0.0 };
        }
        fft
    }

    /// `getFloatFrequencyData`: smoothed magnitudes in dB (silence is minus infinity), first
    /// `min(out.len(), fft_size / 2)` bins.
    pub fn get_float_frequency_data(&self, out: &mut [f32]) {
        let f = self.analyse();
        for (o, &m) in out.iter_mut().zip(&f.smoothed) {
            *o = if m > 0.0 { (20.0 * m.log10()) as f32 } else { f32::NEG_INFINITY };
        }
    }

    /// `getByteFrequencyData`: dB mapped from `min_decibels..max_decibels` to 0 to 255.
    pub fn get_byte_frequency_data(&self, out: &mut [u8]) {
        let f = self.analyse();
        let (lo, hi) = (f64::from(self.min_db), f64::from(self.max_db));
        for (o, &m) in out.iter_mut().zip(&f.smoothed) {
            let db = if m > 0.0 { 20.0 * m.log10() } else { f64::NEG_INFINITY };
            *o = (255.0 / (hi - lo) * (db - lo)).floor().clamp(0.0, 255.0) as u8;
        }
    }
}

impl AnalyserLike for Analyser {
    fn fft_size(&self) -> usize {
        self.fft_size
    }
    fn min_decibels(&self) -> f32 {
        self.min_db
    }
    fn max_decibels(&self) -> f32 {
        self.max_db
    }
    fn float_time_domain_data(&self, out: &mut [f32]) {
        self.get_float_time_domain_data(out);
    }
    fn float_frequency_data(&self, out: &mut [f32]) {
        self.get_float_frequency_data(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48000.0;

    fn sine(hz: f64, amp: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32).collect()
    }

    /// A frequency exactly on bin `k` of a 2048-point FFT.
    fn bin_hz(k: usize) -> f64 {
        k as f64 * SR / 2048.0
    }

    #[test]
    fn defaults_match_analyser_node() {
        let a = Analyser::default();
        assert_eq!(a.fft_size(), 2048);
        assert_eq!(a.frequency_bin_count(), 1024);
        assert_eq!((a.min_decibels(), a.max_decibels()), (-100.0, -30.0));
        assert_eq!(a.smoothing(), 0.8);
    }

    #[test]
    fn full_scale_sine_reads_like_analyser_node_with_blackman() {
        let mut a = Analyser::new(2048, 0.0);
        a.push(&sine(bin_hz(64), 1.0, 4096));
        let mut db = vec![0.0f32; 1024];
        a.get_float_frequency_data(&mut db);
        let (k, &top) = db.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1)).unwrap();
        assert_eq!(k, 64);
        // Blackman coherent gain 0.42, single-sided: 0.21 = -13.56 dB (0 dBFS minus the window loss).
        assert!((top - (20.0 * 0.21f32.log10())).abs() < 0.05, "{top}");
        // Blackman sidelobes: far bins are deep down.
        assert!(db[200] < top - 90.0, "{}", db[200]);
        // Half amplitude: 6 dB down.
        let mut a = Analyser::new(2048, 0.0);
        a.push(&sine(bin_hz(64), 0.5, 2048));
        a.get_float_frequency_data(&mut db);
        assert!((db[64] - (top - 6.02)).abs() < 0.05);
    }

    #[test]
    fn smoothing_averages_over_calls() {
        let mut a = Analyser::default();
        let tone = sine(bin_hz(100), 1.0, 2048);
        a.push(&tone);
        let mut db = vec![0.0f32; 1024];
        let linear = |d: f32| 10f64.powf(f64::from(d) / 20.0);
        a.get_float_frequency_data(&mut db);
        let first = linear(db[100]);
        // One step from silence: (1 - 0.8) of the steady value.
        a.get_float_frequency_data(&mut db);
        let second = linear(db[100]);
        assert!((second / first - 1.8).abs() < 1e-6, "{}", second / first);
        for _ in 0..100 {
            a.get_float_frequency_data(&mut db);
        }
        let steady = linear(db[100]);
        assert!((first / steady - 0.2).abs() < 1e-6);
        // Silence decays by 0.8 per call, not instantly.
        a.push(&[0.0; 2048]);
        a.get_float_frequency_data(&mut db);
        assert!((linear(db[100]) / steady - 0.8).abs() < 1e-6);
        // With no smoothing it follows immediately; true silence is minus infinity.
        a.set_smoothing(0.0);
        a.get_float_frequency_data(&mut db);
        assert!(db.iter().all(|&v| v == f32::NEG_INFINITY));
    }

    #[test]
    fn byte_frequency_data_maps_the_decibel_range() {
        let mut a = Analyser::new(2048, 0.0);
        a.push(&sine(bin_hz(64), 1.0, 2048));
        let mut bytes = vec![0u8; 1024];
        let mut db = vec![0.0f32; 1024];
        a.get_byte_frequency_data(&mut bytes);
        a.get_float_frequency_data(&mut db);
        assert_eq!(bytes[64], 255, "-13.6 dB is above max_decibels -30");
        assert_eq!(bytes[300], 0, "below min_decibels");
        a.set_decibel_range(-20.0, -10.0);
        a.get_byte_frequency_data(&mut bytes);
        let expected = (255.0 / 10.0 * (f64::from(db[64]) + 20.0)).floor() as u8;
        assert!(bytes[64].abs_diff(expected) <= 1, "{} vs {expected}", bytes[64]);
        a.set_decibel_range(0.0, -10.0); // refused
        assert_eq!((a.min_decibels(), a.max_decibels()), (-20.0, -10.0));
    }

    #[test]
    fn time_domain_data_is_the_latest_window_oldest_first() {
        let mut a = Analyser::new(32, 0.8);
        let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        for chunk in ramp.chunks(7) {
            a.push(chunk);
        }
        let mut out = [0.0f32; 32];
        a.get_float_time_domain_data(&mut out);
        assert_eq!(out.to_vec(), ramp[68..].to_vec());
        let mut short = [0.0f32; 4];
        a.float_time_domain_data(&mut short);
        assert_eq!(short.to_vec(), ramp[68..72].to_vec());
        let mut bytes = [0u8; 32];
        a.get_byte_time_domain_data(&mut bytes);
        assert_eq!(bytes[0], (128.0 * 1.68f32).floor() as u8);
        a.clear();
        a.get_float_time_domain_data(&mut out);
        assert!(out.iter().all(|&v| v == 0.0));
    }
}
