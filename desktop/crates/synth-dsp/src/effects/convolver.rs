//! Uniformly partitioned overlap-save FFT convolver (replaces `ConvolverNode`).
//!
//! The impulse is cut into partitions of [`PARTITION`] frames. Every `PARTITION` input frames the
//! convolver does exactly one step: one forward FFT per channel, a multiply-accumulate over all
//! partitions in the frequency domain, one inverse FFT per channel. The work per step is constant
//! (no bursty large-FFT blocks), and at the engine's 128-frame block it is one step per block.
//! Latency is `PARTITION` frames. Everything is allocated in [`Convolver::new`].
//!
//! Stereo input with a stereo impulse is processed per channel (L×irL, R×irR), as `ConvolverNode`
//! does, and the impulse is scaled by Web Audio's normalisation (`disableNormalization: false`).

use std::fmt;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use synth_core::params::ReverbSize;

use super::impulse::generate_impulse;

/// Partition length in frames (= the engine block, so one step per block).
pub const PARTITION: usize = 128;
const BINS: usize = PARTITION + 1;

/// Web Audio's `ConvolverNode` normalisation scale for an impulse.
pub fn normalization_scale(channels: &[&[f32]], sample_rate: f64) -> f64 {
    const GAIN_CALIBRATION: f64 = 0.001_25;
    const GAIN_CALIBRATION_SAMPLE_RATE: f64 = 44_100.0;
    const MIN_POWER: f64 = 0.000_125;
    let len = channels.first().map_or(0, |c| c.len());
    let sum: f64 = channels.iter().flat_map(|c| c.iter()).map(|&v| f64::from(v) * f64::from(v)).sum();
    let mut power = (sum / (channels.len() * len) as f64).sqrt();
    if !power.is_finite() || power < MIN_POWER {
        power = MIN_POWER;
    }
    let mut scale = GAIN_CALIBRATION / power * GAIN_CALIBRATION_SAMPLE_RATE / sample_rate;
    if channels.len() == 4 {
        scale *= 0.5;
    }
    scale
}

struct Channel {
    /// Impulse spectra, `parts × BINS`.
    ir: Vec<Complex<f32>>,
    /// Frequency-domain delay line of past input spectra, `parts × BINS`, ring indexed by partition.
    fdl: Vec<Complex<f32>>,
    /// Last two input partitions (time domain), oldest first.
    input: Vec<f32>,
    /// Output of the last step.
    output: Vec<f32>,
}

/// Stereo partitioned convolver; see the module docs.
pub struct Convolver {
    parts: usize,
    ch: [Channel; 2],
    /// Newest partition slot in the delay lines.
    pos: usize,
    /// Frames collected in the current partition.
    fill: usize,
    steps: u64,
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    time: Vec<f32>,
    spec: Vec<Complex<f32>>,
    acc: Vec<Complex<f32>>,
    scratch_fwd: Vec<Complex<f32>>,
    scratch_inv: Vec<Complex<f32>>,
}

impl fmt::Debug for Convolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Convolver")
            .field("parts", &self.parts)
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

impl Convolver {
    /// Builds the convolver for a procedural impulse of `size` (allocates; not for the audio thread).
    pub fn for_size(size: ReverbSize, sample_rate: f64) -> Self {
        let [l, r] = generate_impulse(size, sample_rate);
        Self::new([&l, &r], sample_rate, true)
    }

    /// Builds a convolver for a stereo impulse (both channels the same length).
    pub fn new(impulse: [&[f32]; 2], sample_rate: f64, normalize: bool) -> Self {
        let len = impulse[0].len().max(impulse[1].len()).max(1);
        let parts = len.div_ceil(PARTITION);
        let scale = if normalize { normalization_scale(&impulse, sample_rate) } else { 1.0 };
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(2 * PARTITION);
        let ifft = planner.plan_fft_inverse(2 * PARTITION);
        let mut time = vec![0.0f32; 2 * PARTITION];
        let mut spec = vec![Complex::default(); BINS];
        let mut scratch_fwd = fft.make_scratch_vec();
        // The inverse FFT is unnormalised (×2P); fold 1/(2P) into the impulse.
        let gain = (scale / (2 * PARTITION) as f64) as f32;
        let ch = impulse.map(|ir| {
            let mut spectra = vec![Complex::default(); parts * BINS];
            for (p, dst) in spectra.chunks_mut(BINS).enumerate() {
                time.fill(0.0);
                let from = (p * PARTITION).min(ir.len());
                let to = ((p + 1) * PARTITION).min(ir.len());
                for (t, &v) in time.iter_mut().zip(&ir[from..to]) {
                    *t = v * gain;
                }
                fft.process_with_scratch(&mut time, &mut spec, &mut scratch_fwd).expect("fft sizes match");
                dst.copy_from_slice(&spec);
            }
            Channel {
                ir: spectra,
                fdl: vec![Complex::default(); parts * BINS],
                input: vec![0.0; 2 * PARTITION],
                output: vec![0.0; PARTITION],
            }
        });
        Self {
            parts,
            ch,
            pos: 0,
            fill: 0,
            steps: 0,
            scratch_inv: ifft.make_scratch_vec(),
            fft,
            ifft,
            time,
            spec,
            acc: vec![Complex::default(); BINS],
            scratch_fwd,
        }
    }

    /// Number of impulse partitions (the per-step multiply-accumulate count).
    pub fn partitions(&self) -> usize {
        self.parts
    }

    /// Partition steps done so far (each costs exactly 2 forward + 2 inverse FFTs and
    /// `2 × partitions` spectrum multiply-accumulates).
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Latency in frames.
    pub const fn latency() -> usize {
        PARTITION
    }

    /// Clears all state (no allocation).
    pub fn reset(&mut self) {
        for c in &mut self.ch {
            c.fdl.fill(Complex::default());
            c.input.fill(0.0);
            c.output.fill(0.0);
        }
        self.pos = 0;
        self.fill = 0;
    }

    /// Convolves `in_*` and ADDS the result into `out_*`.
    pub fn process_add(&mut self, in_l: &[f32], in_r: &[f32], out_l: &mut [f32], out_r: &mut [f32]) {
        let mut i = 0;
        let n = in_l.len();
        while i < n {
            let take = (PARTITION - self.fill).min(n - i);
            for (k, (input, out)) in [(in_l, &mut *out_l), (in_r, &mut *out_r)].into_iter().enumerate() {
                let c = &mut self.ch[k];
                c.input[PARTITION + self.fill..PARTITION + self.fill + take]
                    .copy_from_slice(&input[i..i + take]);
                for (o, y) in out[i..i + take].iter_mut().zip(&c.output[self.fill..self.fill + take]) {
                    *o += y;
                }
            }
            self.fill += take;
            i += take;
            if self.fill == PARTITION {
                self.step();
                self.fill = 0;
            }
        }
    }

    fn step(&mut self) {
        self.pos = (self.pos + 1) % self.parts;
        for c in &mut self.ch {
            self.time.copy_from_slice(&c.input);
            c.input.copy_within(PARTITION.., 0);
            let _ = self.fft.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch_fwd);
            c.fdl[self.pos * BINS..(self.pos + 1) * BINS].copy_from_slice(&self.spec);
            self.acc.fill(Complex::default());
            for p in 0..self.parts {
                let slot = (self.pos + self.parts - p) % self.parts;
                let x = &c.fdl[slot * BINS..(slot + 1) * BINS];
                let h = &c.ir[p * BINS..(p + 1) * BINS];
                for ((a, x), h) in self.acc.iter_mut().zip(x).zip(h) {
                    *a += x * h;
                }
            }
            self.acc[0].im = 0.0;
            self.acc[BINS - 1].im = 0.0;
            let _ = self.ifft.process_with_scratch(&mut self.acc, &mut self.time, &mut self.scratch_inv);
            c.output.copy_from_slice(&self.time[PARTITION..]);
        }
        self.steps += 1;
    }
}
