//! The voice filter (plan R2.3, ports the `BiquadFilterNode` use in `src/audio/voice/voice.ts`).
//!
//! [`Biquad`] is an RBJ biquad whose coefficients ([`Coeffs`]) are exactly the ones the Web Audio
//! spec gives for `BiquadFilterNode` (including Chromium's edge cases at 0 Hz, Nyquist and Q = 0),
//! so the response plot and the help text stay true. It renders that transfer function through a
//! state-variable structure rather than a direct form, because direct forms grow without bound
//! when a resonant filter's coefficients jump every block (see `Svf`). As in the JS app the parameters are k-rate: the
//! coefficients are computed once per [`BLOCK`] (or per shorter call), from control values that are
//! smoothed with a one-pole so fast modulation neither clicks nor destabilises the filter.
//!
//! Parameters are in Web Audio units ([`BiquadParams`]): `frequency` in Hz, `detune` in cents,
//! `q` in the node's native units (dB for low- and high-pass, linear for band-pass and notch) and
//! `gain` in dB. [`filter_q`] converts the registry's linear resonance the way `voice.ts` does, and
//! [`CutoffModulation`] sums envelope, key tracking and LFO into cents of `detune`.

use std::f64::consts::PI;

use synth_core::params::{FilterType, LfoDestination, PatchParams};
use synth_core::viz::plots::{FILTER_ENV_CENTS, LFO_CUTOFF_CENTS};

use crate::process::BLOCK;

/// Default time constant (seconds) of the control-value smoothing: about one render quantum at
/// 48 kHz, so it removes zipper steps without audibly slowing envelopes.
pub const DEFAULT_SMOOTHING: f64 = 0.002;

/// Lowest frequency the smoother works with, so it can run in the log domain.
const MIN_SMOOTH_HZ: f64 = 1e-3;

/// `BiquadFilterNode` parameter values, in Web Audio units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadParams {
    /// Hz.
    pub frequency: f64,
    /// Native Q: dB for low- and high-pass, linear for band-pass and notch (see [`filter_q`]).
    pub q: f64,
    /// dB. None of the registry's filter types uses it (only the shelf and peaking types do);
    /// kept so the parameter set is the node's.
    pub gain: f64,
    /// Cents applied to `frequency`.
    pub detune: f64,
}

impl Default for BiquadParams {
    /// The node's defaults: 350 Hz, Q 1, 0 dB, no detune.
    fn default() -> Self {
        Self { frequency: 350.0, q: 1.0, gain: 0.0, detune: 0.0 }
    }
}

impl BiquadParams {
    /// `computedFrequency = frequency · 2^(detune / 1200)`, clamped to `[0, nyquist]`.
    pub fn computed_frequency(&self, sample_rate: f64) -> f64 {
        let f = self.frequency * (self.detune / 1200.0).exp2();
        if f.is_nan() { 0.0 } else { f.clamp(0.0, sample_rate / 2.0) }
    }
}

/// Registry resonance (linear Q, 0.1 to 20) to the node's native Q for `kind`: dB for low- and
/// high-pass, linear otherwise. Same as `filterQ` in `voice.ts`.
pub fn filter_q(resonance: f64, kind: FilterType) -> f64 {
    match kind {
        FilterType::Lowpass | FilterType::Highpass => 20.0 * resonance.max(0.01).log10(),
        FilterType::Bandpass | FilterType::Notch => resonance,
    }
}

/// Cents of key tracking for MIDI `pitch`: `amount · (pitch − 60) · 100`, so at 100% the cutoff
/// follows the keyboard and middle C leaves it unchanged.
pub fn key_track_cents(amount: f64, pitch: f64) -> f64 {
    amount * (pitch - 60.0) * 100.0
}

/// The patch values that move the cutoff, all summed in cents on the filter's `detune` as in
/// `voice.ts` (so modulation is exponential in frequency).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CutoffModulation {
    /// Filter envelope amount, −1 to 1 (×[`FILTER_ENV_CENTS`]).
    pub env_amount: f64,
    /// Key tracking, 0 to 1.
    pub key_tracking: f64,
    /// LFO depth on the cutoff, 0 to 1 (×[`LFO_CUTOFF_CENTS`]); 0 when the LFO targets elsewhere.
    pub lfo_depth: f64,
}

impl From<&PatchParams> for CutoffModulation {
    fn from(p: &PatchParams) -> Self {
        Self {
            env_amount: p.filter_env_amount,
            key_tracking: p.filter_key_tracking,
            lfo_depth: if p.lfo_destination == LfoDestination::Cutoff { p.lfo_depth } else { 0.0 },
        }
    }
}

impl CutoffModulation {
    /// Total detune in cents from the filter envelope's output `env_level` (velocity-scaled, as
    /// the envelope renders it), the voice's MIDI `pitch` and the LFO's output `lfo` (−1 to 1).
    pub fn cents(&self, env_level: f64, pitch: f64, lfo: f64) -> f64 {
        env_level * self.env_amount * FILTER_ENV_CENTS
            + key_track_cents(self.key_tracking, pitch)
            + lfo * self.lfo_depth * LFO_CUTOFF_CENTS
    }
}

/// Normalised biquad coefficients (`a0` = 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    /// Passes the input unchanged.
    pub const IDENTITY: Self = Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };
    /// Outputs silence.
    pub const ZERO: Self = Self { b0: 0.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    /// Web Audio's coefficients for `kind` with the given parameters.
    pub fn new(kind: FilterType, params: &BiquadParams, sample_rate: f64) -> Self {
        Self::from_computed(kind, params.computed_frequency(sample_rate), params.q, sample_rate)
    }

    /// Coefficients from an already computed (detuned, clamped) frequency `f0` in Hz and native
    /// `q`. Follows the spec's formulas and Chromium's limits at 0 Hz, Nyquist and Q ≤ 0.
    pub fn from_computed(kind: FilterType, f0: f64, q: f64, sample_rate: f64) -> Self {
        let nyquist = sample_rate / 2.0;
        let inside = f0 > 0.0 && f0 < nyquist;
        let w0 = 2.0 * PI * f0 / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let normalise = |b0: f64, b1: f64, b2: f64, alpha: f64| {
            let a0 = 1.0 + alpha;
            Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha) / a0 }
        };
        match kind {
            FilterType::Lowpass if f0 >= nyquist => Self::IDENTITY,
            FilterType::Lowpass if f0 <= 0.0 => Self::ZERO,
            FilterType::Lowpass => {
                let alpha = sin / (2.0 * 10f64.powf(q / 20.0));
                normalise((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0, alpha)
            }
            FilterType::Highpass if f0 >= nyquist => Self::ZERO,
            FilterType::Highpass if f0 <= 0.0 => Self::IDENTITY,
            FilterType::Highpass => {
                let alpha = sin / (2.0 * 10f64.powf(q / 20.0));
                let b0 = f64::midpoint(1.0, cos);
                normalise(b0, -(1.0 + cos), b0, alpha)
            }
            FilterType::Bandpass if !inside => Self::ZERO,
            FilterType::Bandpass if q <= 0.0 => Self::IDENTITY,
            FilterType::Bandpass => {
                let alpha = sin / (2.0 * q);
                normalise(alpha, 0.0, -alpha, alpha)
            }
            FilterType::Notch if !inside => Self::IDENTITY,
            FilterType::Notch if q <= 0.0 => Self::ZERO,
            FilterType::Notch => {
                let alpha = sin / (2.0 * q);
                normalise(1.0, -2.0 * cos, 1.0, alpha)
            }
        }
    }

    /// Linear magnitude of the response at `hz` (what `getFrequencyResponse` reports).
    pub fn magnitude(&self, hz: f64, sample_rate: f64) -> f64 {
        let w = 2.0 * PI * hz / sample_rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

/// Magnitude in dB, floored at −120 dB.
pub fn magnitude_db(m: f64) -> f64 {
    20.0 * m.max(1e-6).log10()
}

/// A k-rate `BiquadFilterNode`: set parameters with the `set_*` methods (or [`Biquad::set_params`])
/// between blocks, then [`Biquad::process`] a block in place. Preallocated; never allocates.
#[derive(Debug, Clone)]
pub struct Biquad {
    kind: FilterType,
    sample_rate: f64,
    target: BiquadParams,
    /// Smoothed log2 of the computed frequency, native Q and gain.
    log_freq: f64,
    q: f64,
    gain: f64,
    /// Time constant of the control smoothing, seconds (0 = none).
    smoothing: f64,
    /// Set by a type change: the next block takes Q unsmoothed.
    snap_q: bool,
    coeffs: Coeffs,
    /// The same transfer function as `coeffs`, realised as a state-variable filter.
    svf: Svf,
    /// Integrator states, in f64 so very low cutoffs stay accurate.
    ic1: f64,
    ic2: f64,
}

impl Biquad {
    /// A filter already settled at `params` (no smoothing from elsewhere) with cleared history.
    pub fn new(kind: FilterType, params: BiquadParams, sample_rate: f64) -> Self {
        let mut f = Self {
            kind,
            sample_rate,
            target: params,
            log_freq: 0.0,
            q: 0.0,
            gain: 0.0,
            smoothing: DEFAULT_SMOOTHING,
            snap_q: false,
            coeffs: Coeffs::IDENTITY,
            svf: Svf::IDENTITY,
            ic1: 0.0,
            ic2: 0.0,
        };
        f.snap();
        f
    }

    pub fn kind(&self) -> FilterType {
        self.kind
    }

    /// Takes effect from the next block, like setting `BiquadFilterNode.type`. Q's units change
    /// with the type, so set Q too (see [`filter_q`]); the next block jumps to it unsmoothed.
    pub fn set_type(&mut self, kind: FilterType) {
        if kind != self.kind {
            self.kind = kind;
            self.snap_q = true;
        }
    }

    /// Registry resonance (linear Q), converted for the current type as `voice.ts` does.
    pub fn set_resonance(&mut self, resonance: f64) {
        self.target.q = filter_q(resonance, self.kind);
    }

    pub fn set_frequency(&mut self, hz: f64) {
        self.target.frequency = hz;
    }

    /// Native Q (see [`filter_q`]).
    pub fn set_q(&mut self, q: f64) {
        self.target.q = q;
    }

    pub fn set_gain(&mut self, db: f64) {
        self.target.gain = db;
    }

    pub fn set_detune(&mut self, cents: f64) {
        self.target.detune = cents;
    }

    pub fn set_params(&mut self, params: BiquadParams) {
        self.target = params;
    }

    pub fn params(&self) -> BiquadParams {
        self.target
    }

    /// Smoothing time constant in seconds; 0 makes each block use the set values exactly.
    pub fn set_smoothing(&mut self, seconds: f64) {
        self.smoothing = seconds.max(0.0);
    }

    /// Jump the smoothed values to the set ones and recompute the coefficients now (for a new
    /// note, so it does not glide in from the previous one's cutoff).
    pub fn snap(&mut self) {
        self.log_freq = self.target_log_freq();
        self.q = self.target.q;
        self.snap_q = false;
        self.gain = self.target.gain;
        self.update_coeffs();
    }

    /// Clear the filter's history (silence in, silence out).
    pub fn reset(&mut self) {
        (self.ic1, self.ic2) = (0.0, 0.0);
    }

    /// The coefficients the last block used (or [`Biquad::snap`] set).
    pub fn coeffs(&self) -> Coeffs {
        self.coeffs
    }

    /// The frequency the current coefficients were computed from, Hz.
    pub fn current_frequency(&self) -> f64 {
        if self.log_freq <= MIN_SMOOTH_HZ.log2() { 0.0 } else { self.log_freq.exp2() }
    }

    /// Linear magnitude of the current coefficients' response at `hz`.
    pub fn magnitude_response(&self, hz: f64) -> f64 {
        self.coeffs.magnitude(hz, self.sample_rate)
    }

    /// Filter `buf` in place. Coefficients are updated once per [`BLOCK`]-sized chunk, after
    /// advancing the smoothing by that chunk's duration.
    pub fn process(&mut self, buf: &mut [f32]) {
        for chunk in buf.chunks_mut(BLOCK) {
            self.advance(chunk.len());
            self.run(chunk);
        }
    }

    fn target_log_freq(&self) -> f64 {
        self.target.computed_frequency(self.sample_rate).max(MIN_SMOOTH_HZ).log2()
    }

    fn advance(&mut self, frames: usize) {
        let k = if self.smoothing > 0.0 {
            1.0 - (-(frames as f64) / (self.smoothing * self.sample_rate)).exp()
        } else {
            1.0
        };
        self.log_freq += k * (self.target_log_freq() - self.log_freq);
        self.q += if self.snap_q { self.target.q - self.q } else { k * (self.target.q - self.q) };
        self.snap_q = false;
        self.gain += k * (self.target.gain - self.gain);
        self.update_coeffs();
    }

    fn update_coeffs(&mut self) {
        let f0 = self.current_frequency();
        self.coeffs = Coeffs::from_computed(self.kind, f0, self.q, self.sample_rate);
        self.svf = Svf::new(self.kind, f0, self.q, self.sample_rate, self.coeffs);
    }

    fn run(&mut self, buf: &mut [f32]) {
        let Svf { a1, a2, a3, m0, m1, m2 } = self.svf;
        let (mut ic1, mut ic2) = (self.ic1, self.ic2);
        for s in buf.iter_mut() {
            let v0 = f64::from(*s);
            let v3 = v0 - ic2;
            let v1 = a1 * ic1 + a2 * v3;
            let v2 = ic2 + a2 * ic1 + a3 * v3;
            ic1 = 2.0 * v1 - ic1;
            ic2 = 2.0 * v2 - ic2;
            *s = (m0 * v0 + m1 * v1 + m2 * v2) as f32;
        }
        // Flush denormals so a decaying tail does not slow the audio thread.
        let flush = |v: f64| if v.abs() < 1e-30 { 0.0 } else { v };
        (self.ic1, self.ic2) = (flush(ic1), flush(ic2));
    }
}

/// A topology-preserving-transform state-variable filter (Simper) set up to have exactly the
/// transfer function of the Web Audio coefficients. Those are the bilinear transform, prewarped at
/// the cutoff, of `1 / (s² + s/Q + 1)` and its high-pass, band-pass (`(s/Q) / …`) and notch
/// (`(s² + 1) / …`) siblings, which is what the SVF's outputs mixed as `m0·in + m1·bp + m2·lp`
/// with `g = tan(w0 / 2)` and `k = 1/Q` compute. Unlike the direct forms, this structure stays
/// well behaved when the coefficients change every block, so the magnitude response is Web
/// Audio's while fast cutoff and resonance modulation cannot blow up.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Svf {
    a1: f64,
    a2: f64,
    a3: f64,
    m0: f64,
    m1: f64,
    m2: f64,
}

impl Svf {
    const IDENTITY: Self = Self { a1: 1.0, a2: 0.0, a3: 0.0, m0: 1.0, m1: 0.0, m2: 0.0 };

    fn new(kind: FilterType, f0: f64, q: f64, sample_rate: f64, coeffs: Coeffs) -> Self {
        // Keep the integrators running on a sane `g` even where the output is the edge case's.
        let nyquist = sample_rate / 2.0;
        let g = (PI * f0.clamp(MIN_SMOOTH_HZ, nyquist * 0.9999) / sample_rate).tan();
        let k = match kind {
            FilterType::Lowpass | FilterType::Highpass => 1.0 / 10f64.powf(q / 20.0),
            FilterType::Bandpass | FilterType::Notch => 1.0 / q.max(1e-6),
        };
        let a1 = 1.0 / (1.0 + g * (g + k));
        let (a2, a3) = (g * a1, g * g * a1);
        let (m0, m1, m2) = if coeffs == Coeffs::IDENTITY {
            (1.0, 0.0, 0.0)
        } else if coeffs == Coeffs::ZERO {
            (0.0, 0.0, 0.0)
        } else {
            match kind {
                FilterType::Lowpass => (0.0, 0.0, 1.0),
                FilterType::Highpass => (1.0, -k, -1.0),
                FilterType::Bandpass => (0.0, k, 0.0),
                FilterType::Notch => (1.0, -k, 0.0),
            }
        };
        Self { a1, a2, a3, m0, m1, m2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{find_clicks, peak, tone_amplitude};
    use std::f64::consts::SQRT_2;
    use synth_core::contracts::engine::{EnvPosition, EnvStage, VoiceState};
    use synth_core::params::LfoShape;
    use synth_core::viz::plots::{FilterParams, effective_cutoff_hz, lfo_value};

    const SR: f64 = 48000.0;
    const TYPES: [FilterType; 4] =
        [FilterType::Lowpass, FilterType::Highpass, FilterType::Bandpass, FilterType::Notch];

    /// Independent port of `src/core/dsp/biquad.ts` (the plot's formula, linear Q for every type).
    fn plot_magnitude(kind: FilterType, cutoff: f64, q: f64, hz: f64) -> f64 {
        let f0 = cutoff.clamp(1.0, SR / 2.0 - 1.0);
        let w0 = 2.0 * PI * f0 / SR;
        let cos = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(1e-3));
        let (b0, b1, b2) = match kind {
            FilterType::Lowpass => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            FilterType::Highpass => (f64::midpoint(1.0, cos), -(1.0 + cos), f64::midpoint(1.0, cos)),
            FilterType::Bandpass => (alpha, 0.0, -alpha),
            FilterType::Notch => (1.0, -2.0 * cos, 1.0),
        };
        let (a0, a1, a2) = (1.0 + alpha, -2.0 * cos, 1.0 - alpha);
        let w = 2.0 * PI * hz / SR;
        let nr = b0 + b1 * w.cos() + b2 * (2.0 * w).cos();
        let ni = -(b1 * w.sin() + b2 * (2.0 * w).sin());
        let dr = a0 + a1 * w.cos() + a2 * (2.0 * w).cos();
        let di = -(a1 * w.sin() + a2 * (2.0 * w).sin());
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }

    fn filter(kind: FilterType, cutoff: f64, resonance: f64, detune: f64) -> Biquad {
        let params = BiquadParams { frequency: cutoff, q: filter_q(resonance, kind), gain: 0.0, detune };
        Biquad::new(kind, params, SR)
    }

    fn sine(hz: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * PI * hz * i as f64 / SR).sin() as f32).collect()
    }

    /// Steady-state gain of the rendered filter at integer `hz`: 0.25 s to settle, then a 1 s
    /// window (whole periods, so `tone_amplitude` is exact).
    fn measured(f: &mut Biquad, hz: f64) -> f64 {
        let settle = (SR * 0.25) as usize;
        let mut x = sine(hz, settle + SR as usize);
        f.reset();
        f.process(&mut x);
        tone_amplitude(&x[settle..], SR, hz)
    }

    #[test]
    fn computed_frequency_applies_detune_and_clamps_to_nyquist() {
        let p = |frequency, detune| BiquadParams { frequency, detune, ..BiquadParams::default() };
        assert!((p(1000.0, 1200.0).computed_frequency(SR) - 2000.0).abs() < 1e-9);
        assert!((p(1000.0, -2400.0).computed_frequency(SR) - 250.0).abs() < 1e-9);
        assert_eq!(p(10000.0, 7200.0).computed_frequency(SR), SR / 2.0);
        assert_eq!(p(-5.0, 0.0).computed_frequency(SR), 0.0);
    }

    #[test]
    fn resonance_to_q_as_voice_ts() {
        assert!((filter_q(1.0, FilterType::Lowpass)).abs() < 1e-12);
        assert!((filter_q(10.0, FilterType::Highpass) - 20.0).abs() < 1e-12);
        assert!((filter_q(SQRT_2 / 2.0, FilterType::Lowpass) + 3.0103).abs() < 1e-4);
        assert_eq!(filter_q(4.0, FilterType::Bandpass), 4.0);
        assert_eq!(filter_q(4.0, FilterType::Notch), 4.0);
    }

    #[test]
    fn formula_matches_the_plot_formula() {
        for kind in TYPES {
            for (cutoff, res) in [(1000.0, SQRT_2 / 2.0), (200.0, 10.0), (5000.0, 0.1), (12000.0, 20.0)] {
                let c = Coeffs::new(kind, &filter(kind, cutoff, res, 0.0).params(), SR);
                for hz in [30.0, 100.0, 440.0, 1000.0, 3000.0, 8000.0, 19000.0] {
                    let (a, b) = (
                        magnitude_db(c.magnitude(hz, SR)),
                        magnitude_db(plot_magnitude(kind, cutoff, res, hz)),
                    );
                    assert!((a - b).abs() < 1e-6, "{kind:?} fc {cutoff} res {res} at {hz}: {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn biquad_test_ts_cases() {
        let db = |kind, fc, q, hz| magnitude_db(filter(kind, fc, q, 0.0).magnitude_response(hz));
        let q = SQRT_2 / 2.0;
        assert!(db(FilterType::Lowpass, 1000.0, q, 50.0).abs() < 0.05);
        assert!((db(FilterType::Lowpass, 1000.0, q, 1000.0) + 3.01).abs() < 0.05);
        assert!((-26.0..-22.0).contains(&db(FilterType::Lowpass, 1000.0, q, 4000.0)));
        assert!(db(FilterType::Highpass, 1000.0, q, 15000.0).abs() < 0.05);
        assert!((db(FilterType::Highpass, 1000.0, q, 1000.0) + 3.01).abs() < 0.05);
        assert!(db(FilterType::Highpass, 1000.0, q, 250.0) < -22.0);
        assert!(db(FilterType::Bandpass, 2000.0, 4.0, 2000.0).abs() < 0.05);
        assert!(db(FilterType::Bandpass, 2000.0, 4.0, 200.0) < -20.0);
        assert!(db(FilterType::Notch, 2000.0, 4.0, 2000.0) < -60.0);
        assert!(db(FilterType::Notch, 2000.0, 4.0, 200.0).abs() < 0.05);
        assert!((19.0..21.0).contains(&db(FilterType::Lowpass, 1000.0, 10.0, 1000.0)));
    }

    #[test]
    fn edge_cases_follow_chromium() {
        let at = |kind, f0, q| Coeffs::from_computed(kind, f0, q, SR);
        assert_eq!(at(FilterType::Lowpass, SR / 2.0, 0.0), Coeffs::IDENTITY);
        assert_eq!(at(FilterType::Lowpass, 0.0, 0.0), Coeffs::ZERO);
        assert_eq!(at(FilterType::Highpass, SR / 2.0, 0.0), Coeffs::ZERO);
        assert_eq!(at(FilterType::Highpass, 0.0, 0.0), Coeffs::IDENTITY);
        assert_eq!(at(FilterType::Bandpass, 0.0, 1.0), Coeffs::ZERO);
        assert_eq!(at(FilterType::Bandpass, 1000.0, 0.0), Coeffs::IDENTITY);
        assert_eq!(at(FilterType::Notch, SR / 2.0, 1.0), Coeffs::IDENTITY);
        assert_eq!(at(FilterType::Notch, 1000.0, 0.0), Coeffs::ZERO);
    }

    #[test]
    fn rendered_response_matches_formula_and_plot_within_0_1_db() {
        for kind in TYPES {
            for (cutoff, res, detune) in
                [(1000.0, SQRT_2 / 2.0, 0.0), (500.0, 8.0, 1200.0), (4000.0, 0.5, -700.0)]
            {
                let mut f = filter(kind, cutoff, res, detune);
                let fc = cutoff * (detune / 1200.0_f64).exp2();
                for hz in [60.0, 250.0, 700.0, 1000.0, 1500.0, 3000.0, 9000.0] {
                    let expected = magnitude_db(f.magnitude_response(hz));
                    let plot = magnitude_db(plot_magnitude(kind, fc, res, hz));
                    assert!((expected - plot).abs() < 1e-6);
                    let got = magnitude_db(measured(&mut f, hz));
                    if expected > -60.0 {
                        assert!(
                            (got - expected).abs() < 0.1,
                            "{kind:?} fc {fc} at {hz}: {got} vs {expected}"
                        );
                    } else {
                        assert!(got < -55.0, "{kind:?} fc {fc} at {hz}: {got} dB, expected {expected}");
                    }
                }
            }
        }
    }

    #[test]
    fn cutoff_modulation_matches_the_plot() {
        let mut p = PatchParams {
            filter_cutoff: 800.0,
            lfo_destination: LfoDestination::Cutoff,
            lfo_shape: LfoShape::Triangle,
            ..PatchParams::default()
        };
        let env = |level| EnvPosition { stage: EnvStage::Decay, elapsed: 0.0, level };
        for (amount, kt, depth, level, pitch, phase) in [
            (0.5, 1.0, 0.3, 0.7, 72u8, 0.1),
            (-1.0, 0.5, 1.0, 1.0, 30, 0.6),
            (0.0, 0.0, 0.0, 0.0, 60, 0.0),
            (1.0, 1.0, 1.0, 1.0, 108, 0.25),
        ] {
            (p.filter_env_amount, p.filter_key_tracking, p.lfo_depth) = (amount, kt, depth);
            let voice = VoiceState {
                id: 1,
                pitch,
                velocity: 100,
                held: true,
                amp: env(1.0),
                filter: env(level),
                lfo_phase: phase,
            };
            let cents =
                CutoffModulation::from(&p).cents(level, f64::from(pitch), lfo_value(p.lfo_shape, phase));
            let mut f = filter(FilterType::Lowpass, p.filter_cutoff, 1.0, cents);
            f.process(&mut [0.0; BLOCK]);
            let plot = effective_cutoff_hz(&FilterParams::from(&p), Some(&voice), phase, SR / 2.0);
            assert!(
                (f.current_frequency().max(20.0) - plot).abs() < 1e-6 * plot,
                "{} vs {plot}",
                f.current_frequency()
            );
        }
        p.lfo_destination = LfoDestination::Pitch;
        assert_eq!(CutoffModulation::from(&p).lfo_depth, 0.0);
    }

    #[test]
    fn key_tracking_opens_the_filter_for_higher_notes() {
        // voice.audio.test.ts: at 100% the 2nd harmonic of C6 through a 1 kHz low-pass is > 6 dB louder.
        let harm2 = |kt| {
            let mut f = filter(FilterType::Lowpass, 1000.0, 1.0, key_track_cents(kt, 84.0));
            magnitude_db(measured(&mut f, 2093.0))
        };
        assert!(harm2(1.0) - harm2(0.0) > 6.0);
    }

    fn noise(n: usize) -> Vec<f32> {
        let mut s = 0x1234_5678_u32;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (f64::from(s) / f64::from(u32::MAX) * 2.0 - 1.0) as f32
            })
            .collect()
    }

    #[test]
    fn stable_when_cutoff_jumps_every_block_at_max_resonance() {
        for kind in TYPES {
            for smoothing in [DEFAULT_SMOOTHING, 0.0] {
                let mut f = filter(kind, 20.0, 20.0, 0.0);
                f.set_smoothing(smoothing);
                let mut x = noise((SR * 2.0) as usize);
                for (i, block) in x.chunks_mut(BLOCK).enumerate() {
                    f.set_frequency(if i % 2 == 0 { 20000.0 } else { 20.0 });
                    f.set_resonance(if i % 3 == 0 { 0.1 } else { 20.0 });
                    f.set_detune(if i % 5 == 0 { 2400.0 } else { -2400.0 });
                    f.process(block);
                }
                assert!(x.iter().all(|v| v.is_finite()), "{kind:?} smoothing {smoothing}");
                let p = peak(&x);
                // Max resonance is Q 20 (+26 dB); smoothing keeps transients within that, and even
                // unsmoothed jumps only ever ring, never grow.
                assert!(
                    p < if smoothing > 0.0 { 20.0 } else { 100.0 },
                    "{kind:?} smoothing {smoothing}: peak {p}"
                );
            }
        }
    }

    #[test]
    fn audio_rate_ish_lfo_on_cutoff_stays_bounded() {
        let mut f = filter(FilterType::Lowpass, 1000.0, 20.0, 0.0);
        let mut x = noise((SR * 2.0) as usize);
        let m = CutoffModulation { lfo_depth: 1.0, ..CutoffModulation::default() };
        for (i, block) in x.chunks_mut(BLOCK).enumerate() {
            let phase = i as f64 * BLOCK as f64 * 40.0 / SR; // 40 Hz LFO, ±4 octaves
            f.set_detune(m.cents(0.0, 60.0, lfo_value(LfoShape::Square, phase)));
            f.process(block);
        }
        assert!(x.iter().all(|v| v.is_finite()));
        assert!(peak(&x) < 20.0, "peak {}", peak(&x));
    }

    #[test]
    fn cutoff_steps_are_smoothed_no_zipper() {
        // A 440 Hz sine through a low-pass whose cutoff drops 8 kHz -> 600 Hz in one block.
        let mut f = filter(FilterType::Lowpass, 8000.0, 1.0, 0.0);
        let mut x: Vec<f32> = sine(440.0, SR as usize).iter().map(|v| v * 0.8).collect();
        for (i, block) in x.chunks_mut(BLOCK).enumerate() {
            if i == 100 {
                f.set_frequency(600.0);
            }
            f.process(block);
        }
        let limit = 2.0 * PI * 440.0 / SR * 0.8 * 1.5;
        assert_eq!(find_clicks(&x[BLOCK..], limit), Vec::<usize>::new());
    }

    #[test]
    fn coefficients_are_k_rate_and_converge_to_the_target() {
        let mut f = filter(FilterType::Bandpass, 1000.0, 2.0, 0.0);
        f.set_frequency(4000.0);
        f.process(&mut [0.0; 37]);
        let mid = f.current_frequency();
        assert!(mid > 1000.0 && mid < 4000.0);
        for _ in 0..100 {
            f.process(&mut [0.0; BLOCK]);
        }
        assert!((f.current_frequency() - 4000.0).abs() < 1e-6);
        assert_eq!(f.coeffs(), Coeffs::new(FilterType::Bandpass, &f.params(), SR));
        f.set_smoothing(0.0);
        f.set_frequency(300.0);
        f.process(&mut [0.0; 1]);
        assert!((f.current_frequency() - 300.0).abs() < 1e-9);
    }

    #[test]
    fn type_change_takes_q_unsmoothed() {
        let mut f = filter(FilterType::Lowpass, 1000.0, 10.0, 0.0);
        f.set_type(FilterType::Bandpass);
        f.set_resonance(10.0);
        f.process(&mut [0.0; BLOCK]);
        assert_eq!(f.coeffs(), Coeffs::new(FilterType::Bandpass, &f.params(), SR));
    }
}
