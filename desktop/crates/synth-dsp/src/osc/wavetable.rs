//! Band-limited wavetables for the saw, square and triangle, like Web Audio's built-in
//! `OscillatorNode` waves (`PeriodicWave` with one table per partial count).
//!
//! Each shape has tables holding its first `H` partials for a geometric set of `H` (1 to
//! [`MAX_PARTIALS`], about four per octave). A sample at frequency `f` reads the table with the
//! most partials that all stay below Nyquist (`H <= nyquist / f`), so nothing folds back; at most
//! the top quarter octave below Nyquist is left out. Tables are in cycles, so one set serves every
//! sample rate. They are built once, on first use, by [`tables`]; [`super::Oscillator::new`] calls
//! it, so the audio thread never builds them.

use std::f64::consts::PI;
use std::sync::OnceLock;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner};

use super::oscillator::{SAW_LEVEL, SQUARE_LEVEL};

/// Samples per table (one cycle). A power of two, so the phase index is a mask.
pub const TABLE_LEN: usize = 4096;
/// Partials in the richest table: below Nyquist for any fundamental above about 23 Hz at 48 kHz.
pub const MAX_PARTIALS: usize = 1024;

/// The shapes with tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableShape {
    Sawtooth,
    Square,
    Triangle,
}

/// Every table of every shape, and which table serves a given partial budget.
#[derive(Debug)]
pub struct Tables {
    /// `[shape][table]`, each `TABLE_LEN + 1` samples (the first repeated, for interpolation).
    waves: [Vec<Vec<f32>>; 3],
    /// Table index for a budget of `h` partials (`h` in `0..=MAX_PARTIALS`).
    by_partials: Vec<u8>,
}

/// Partial counts of the tables, about four per octave.
fn partial_counts() -> Vec<usize> {
    let mut counts = vec![1usize];
    let mut x = 1.0f64;
    while *counts.last().expect("non-empty") < MAX_PARTIALS {
        x *= 2f64.powf(0.25);
        let n = (x.floor() as usize).min(MAX_PARTIALS);
        if n > *counts.last().expect("non-empty") {
            counts.push(n);
        }
    }
    counts
}

/// Sine amplitude of partial `k` for `shape`, matching the polyBLEP shapes' phase and level:
/// saw `0` at phase 0 rising, square on its rising edge at phase 0, triangle rising to its peak.
fn partial(shape: TableShape, k: usize) -> f64 {
    let k_f = k as f64;
    match shape {
        TableShape::Sawtooth => {
            let sign = if k % 2 == 1 { 1.0 } else { -1.0 };
            sign * 2.0 / (PI * k_f) * f64::from(SAW_LEVEL)
        }
        TableShape::Square if k % 2 == 1 => 4.0 / (PI * k_f) * f64::from(SQUARE_LEVEL),
        TableShape::Triangle if k % 2 == 1 => {
            let sign = if (k / 2).is_multiple_of(2) { 1.0 } else { -1.0 };
            sign * 8.0 / (PI * PI * k_f * k_f)
        }
        TableShape::Square | TableShape::Triangle => 0.0,
    }
}

/// One cycle of `shape` with its first `partials` partials, by inverse FFT: a sine of amplitude
/// `a` at partial `k` is bin `k` = `-i a / 2` of the unnormalised real inverse transform.
fn build(shape: TableShape, partials: usize, ifft: &dyn ComplexToReal<f32>) -> Vec<f32> {
    let mut spectrum = ifft.make_input_vec();
    for (k, bin) in spectrum.iter_mut().enumerate().take(partials + 1).skip(1) {
        *bin = Complex::new(0.0, (-partial(shape, k) / 2.0) as f32);
    }
    let mut table = ifft.make_output_vec();
    ifft.process(&mut spectrum, &mut table).expect("buffers come from the plan");
    table.push(table[0]);
    table
}

/// The shared tables, built on the first call (allocates: call it off the audio thread first).
pub fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let counts = partial_counts();
        let ifft = RealFftPlanner::<f32>::new().plan_fft_inverse(TABLE_LEN);
        let shapes = [TableShape::Sawtooth, TableShape::Square, TableShape::Triangle];
        let waves = shapes.map(|s| counts.iter().map(|&n| build(s, n, ifft.as_ref())).collect());
        let mut by_partials = vec![0u8; MAX_PARTIALS + 1];
        for (h, slot) in by_partials.iter_mut().enumerate() {
            *slot = counts.iter().rposition(|&n| n <= h.max(1)).unwrap_or(0) as u8;
        }
        Tables { waves, by_partials }
    })
}

impl Tables {
    /// The table of `shape` for a fundamental of `dt` cycles per sample.
    #[inline]
    pub fn table(&self, shape: TableShape, dt: f64) -> &[f32] {
        // Partials below Nyquist: k * dt < 0.5.
        let h = if dt > 0.0 { ((0.5 / dt) as usize).min(MAX_PARTIALS) } else { MAX_PARTIALS };
        let i = usize::from(self.by_partials[h]);
        let s = match shape {
            TableShape::Sawtooth => 0,
            TableShape::Square => 1,
            TableShape::Triangle => 2,
        };
        &self.waves[s][i]
    }
}

/// Linear interpolation of `table` at `phase` cycles (`[0, 1)`).
#[inline]
pub fn read(table: &[f32], phase: f64) -> f64 {
    let x = phase * TABLE_LEN as f64;
    let i = (x as usize).min(TABLE_LEN - 1);
    let frac = x - i as f64;
    let (a, b) = (f64::from(table[i]), f64::from(table[i + 1]));
    a + (b - a) * frac
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_table_holds_a_partial_at_or_above_nyquist() {
        let t = tables();
        let counts = partial_counts();
        // Fundamentals below Nyquist at every rate (a fundamental above it cannot avoid folding).
        for hz in [20.0, 55.0, 440.0, 1000.0, 4999.0, 5000.0, 11_000.0, 21_000.0] {
            for sr in [44_100.0, 48_000.0, 96_000.0] {
                let dt = hz / sr;
                let table = t.table(TableShape::Sawtooth, dt);
                let i = t.waves[0].iter().position(|w| std::ptr::eq(w.as_slice(), table)).unwrap();
                assert!(counts[i] as f64 * dt < 0.5, "{hz} Hz at {sr}: {} partials", counts[i]);
                // ...and drops at most the top quarter octave below Nyquist (or the 1024 cap).
                let next = counts.get(i + 1).copied().unwrap_or(usize::MAX);
                assert!(next as f64 * dt >= 0.5 || next == usize::MAX, "{hz} Hz: a richer table fits");
            }
        }
    }

    #[test]
    fn tables_match_the_additive_series() {
        let t = tables();
        let counts = partial_counts();
        for (s, shape) in
            [TableShape::Sawtooth, TableShape::Square, TableShape::Triangle].into_iter().enumerate()
        {
            for i in [0, 5, counts.len() - 1] {
                let table = &t.waves[s][i];
                assert_eq!(table.len(), TABLE_LEN + 1);
                assert_eq!(table[0], table[TABLE_LEN]);
                for n in [0, 1, 517, 1024, 3000] {
                    let x = 2.0 * PI * n as f64 / TABLE_LEN as f64;
                    let want: f64 = (1..=counts[i]).map(|k| partial(shape, k) * (k as f64 * x).sin()).sum();
                    assert!((f64::from(table[n]) - want).abs() < 1e-4, "{shape:?} table {i} sample {n}");
                }
            }
        }
    }

    #[test]
    fn interpolation_reads_between_samples() {
        let table: Vec<f32> = (0..=TABLE_LEN).map(|i| i as f32).collect();
        assert!((read(&table, 0.5) - TABLE_LEN as f64 / 2.0).abs() < 1e-9);
        assert!((read(&table, 1.5 / TABLE_LEN as f64) - 1.5).abs() < 1e-9);
        assert!(read(&table, 0.999_999_9) <= TABLE_LEN as f64);
    }
}
