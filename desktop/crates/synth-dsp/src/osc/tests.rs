//! Oscillator tests: ports of `pulse.audio.test.ts`, `voice-pulse.audio.test.ts` and the
//! oscillator parts of `voice.audio.test.ts`, plus the R2.2 acceptance criteria (pitch, aliasing,
//! level).

use synth_core::params::{SubWaveform, Waveform, WaveformOrOff};

use super::*;
use crate::measure::{
    amplitude_at, cents, dominant_frequency, find_clicks, max_step, peak, pitch_by_zero_crossings, rms,
    spectrum, to_db, tone_amplitude,
};
use crate::process::BLOCK;

const SR: f64 = 48000.0;
/// 480 Hz has an exact 100-sample period at 48 kHz, so whole-period DFTs have no leakage.
const F0: f64 = 480.0;
const SHAPES: [OscShape; 5] =
    [OscShape::Sine, OscShape::Triangle, OscShape::Sawtooth, OscShape::Square, OscShape::Pulse];

/// Render a bare oscillator with per-sample frequency and pulse width from closures of time.
fn osc_with(shape: OscShape, seconds: f64, hz: impl Fn(f64) -> f64, pw: impl Fn(f64) -> f64) -> Vec<f32> {
    let n = (seconds * SR) as usize;
    let freq: Vec<f32> = (0..n).map(|i| hz(i as f64 / SR) as f32).collect();
    let width: Vec<f32> = (0..n).map(|i| pw(i as f64 / SR) as f32).collect();
    let mut out = vec![0.0; n];
    let mut osc = Oscillator::new(shape, SR);
    for ((o, f), w) in out.chunks_mut(BLOCK).zip(freq.chunks(BLOCK)).zip(width.chunks(BLOCK)) {
        osc.process(f, Some(w), o);
    }
    out
}

fn osc(shape: OscShape, hz: f64, pw: f64, seconds: f64) -> Vec<f32> {
    osc_with(shape, seconds, |_| hz, |_| pw)
}

/// Harmonic `k` of 480 Hz over 9600 samples from `from` seconds.
fn h(x: &[f32], k: f64, from: f64) -> f64 {
    let s = (from * SR) as usize;
    tone_amplitude(&x[s..s + 9600], SR, k * F0)
}

fn db_ratio(a: f64, b: f64) -> f64 {
    to_db(a / b).abs()
}

// ── acceptance: pitch, level, aliasing ──────────────────────────────────────────────────────────

#[test]
fn every_shape_is_within_half_a_cent_of_the_requested_pitch() {
    for shape in SHAPES {
        for hz in [55.0, 261.625_565, 440.0, 1234.5, 3000.0] {
            let out = osc(shape, hz, 0.5, 1.0);
            let zc = pitch_by_zero_crossings(&out[480..], SR).expect("periodic");
            assert!(cents(zc, hz).abs() < 0.5, "{shape:?} {hz} Hz: zero crossings {zc}");
            if hz >= 200.0 {
                let fft = dominant_frequency(&out, SR, 32768, 4800, hz * 0.8, hz * 1.2);
                assert!(cents(fft, hz).abs() < 0.5, "{shape:?} {hz} Hz: FFT {fft}");
            }
        }
    }
}

/// RMS of the Web Audio periodic wave for `shape` at `hz`: its Fourier series truncated at Nyquist
/// (as Chromium's band-limited tables are), times Chromium's peak normalisation.
fn web_audio_rms(shape: OscShape, hz: f64) -> f64 {
    let pi = std::f64::consts::PI;
    let coeff = |n: f64| match shape {
        OscShape::Sine => f64::from(u8::from(n == 1.0)),
        OscShape::Sawtooth => 2.0 / (n * pi) * f64::from(SAW_LEVEL),
        OscShape::Square | OscShape::Pulse => {
            let level = if shape == OscShape::Square { f64::from(SQUARE_LEVEL) } else { 1.0 };
            if n % 2.0 == 1.0 { 4.0 / (n * pi) * level } else { 0.0 }
        }
        OscShape::Triangle => {
            if n % 2.0 == 1.0 {
                8.0 / (n * pi).powi(2)
            } else {
                0.0
            }
        }
    };
    let partials = (SR / 2.0 / hz).floor() as u32;
    ((1..=partials).map(|n| coeff(f64::from(n)).powi(2) / 2.0).sum::<f64>()).sqrt()
}

#[test]
fn levels_match_web_audio_within_half_a_db() {
    // Ideal RMS: sine 1/√2, triangle 1/√3, saw 1/√3 and square 1, the last two scaled by
    // Chromium's peak normalisation; the pulse worklet is flat-topped at ±1. Compared with the
    // series truncated at Nyquist, which is what Web Audio plays. Up to 2 kHz; polyBLEP's gentle
    // roll-off of the top harmonics makes a 5 kHz saw about 0.7 dB quieter than Web Audio's.
    assert!((web_audio_rms(OscShape::Sine, F0) - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
    assert!(db_ratio(web_audio_rms(OscShape::Sawtooth, 50.0), f64::from(SAW_LEVEL) / 3f64.sqrt()) < 0.01);
    for shape in SHAPES {
        for hz in [110.0, F0, 2000.0] {
            let out = osc(shape, hz, 0.5, 0.5);
            let (got, want) = (rms(&out[4800..]), web_audio_rms(shape, hz));
            assert!(db_ratio(got, want) < 0.5, "{shape:?} at {hz} Hz: RMS {got}, want {want}");
        }
    }
    // Peaks: sine and triangle reach ±1. The band-limited saw and square overshoot their level by
    // the Gibbs ripple of their partials and peak near 1, as Chromium's peak-normalised waves do.
    assert!((peak(&osc(OscShape::Sine, F0, 0.5, 0.2)) - 1.0).abs() < 1e-3);
    assert!((peak(&osc(OscShape::Triangle, F0, 0.5, 0.2)) - 1.0).abs() < 0.02);
    assert!((peak(&osc(OscShape::Sawtooth, F0, 0.5, 0.2)) - 1.0).abs() < 0.03);
    assert!((peak(&osc(OscShape::Square, F0, 0.5, 0.2)) - 1.0).abs() < 0.03);
}

/// Strongest spectral component more than 40 bins (58 Hz) from any harmonic of `hz`, in dB
/// relative to the fundamental.
fn worst_alias_db(shape: OscShape, hz: f64, pw: f64, below_hz: f64) -> f64 {
    let out = osc(shape, hz, pw, 1.0);
    let size = 32768;
    let mag = spectrum(&out, size, 4800);
    let fundamental = amplitude_at(&mag, SR, size, hz);
    let bin_hz = SR / size as f64;
    let mut worst = 0.0f64;
    for (k, &m) in mag.iter().enumerate().skip(1) {
        let f = k as f64 * bin_hz;
        let nearest = (f / hz).round() * hz;
        if f < below_hz && (f - nearest).abs() > 40.0 * bin_hz {
            worst = worst.max(m);
        }
    }
    to_db(worst / fundamental)
}

#[test]
fn aliasing_at_a_5_khz_fundamental_is_bounded() {
    // Stated level, measured at 48 kHz (strongest non-harmonic component relative to the
    // fundamental). Saw, square and triangle read band-limited wavetables, so nothing folds back:
    // they sit at the measurement floor (about −107 dB). The pulse is the JS app's polyBLEP worklet,
    // whose two-sample correction cannot stop the first fold-back (25 kHz returns at 23 kHz).
    //              full band   below 16 kHz   below 12 kHz
    // saw          −106.9      −106.9         −106.9
    // square       −106.9      −106.9         −106.9
    // triangle     −106.9      −106.9         −106.9
    // pulse (37%)  −28.4       −35.6          −56.0
    let bounds = [
        (OscShape::Sawtooth, -90.0, -90.0, -90.0),
        (OscShape::Square, -90.0, -90.0, -90.0),
        (OscShape::Triangle, -90.0, -90.0, -90.0),
        (OscShape::Pulse, -25.0, -33.0, -45.0),
        (OscShape::Sine, -90.0, -90.0, -90.0),
    ];
    for (shape, full, b16, b12) in bounds {
        let at = |below| worst_alias_db(shape, 5000.0, 0.37, below);
        let (a, b, c) = (at(24000.0), at(16000.0), at(12000.0));
        assert!(a < full && b < b16 && c < b12, "{shape:?}: {a:.1} / {b:.1} / {c:.1} dB");
    }
    // The pulse worklet's own test: 4 kHz, width 0.37, below −40 dB (harmonics fold onto
    // harmonics at 4 kHz, so this measures the noise between them).
    assert!(worst_alias_db(OscShape::Pulse, 4000.0, 0.37, 24000.0) < -40.0);
}

// ── Web Audio phase and harmonic conventions ───────────────────────────────────────────────────

#[test]
fn phase_zero_is_zero_and_rising_like_oscillator_node() {
    // 480 Hz: a quarter period is 25 samples.
    let quarter = |shape| f64::from(osc(shape, F0, 0.5, 0.01)[25]);
    for shape in [OscShape::Sine, OscShape::Triangle, OscShape::Sawtooth] {
        let out = osc(shape, F0, 0.5, 0.01);
        assert!(out[0].abs() < 1e-6, "{shape:?} starts at {}", out[0]);
        assert!(out[1] > 0.0 && out[2] > out[1], "{shape:?} rises");
    }
    assert!((quarter(OscShape::Sine) - 1.0).abs() < 1e-6);
    assert!((quarter(OscShape::Triangle) - 1.0).abs() < 0.02);
    assert!((quarter(OscShape::Sawtooth) - 0.5 * f64::from(SAW_LEVEL)).abs() < 0.01);
    // Mid-plateau the band-limited square ripples about its level.
    assert!((quarter(OscShape::Square) - f64::from(SQUARE_LEVEL)).abs() < 0.02);
    // Square and pulse start mid rising edge, high for the first half.
    let sq = osc(OscShape::Square, F0, 0.5, 0.01);
    assert!(sq[0].abs() < 1e-6 && sq[10] > 0.8 && sq[60] < -0.8);
}

#[test]
fn harmonic_series_match_the_web_audio_periodic_waves() {
    // Saw: b_n = 2/(nπ) with alternating sign; square: 4/(nπ), odd only; triangle: 8/(nπ)², odd.
    let saw = osc(OscShape::Sawtooth, F0, 0.5, 0.5);
    let sq = osc(OscShape::Square, F0, 0.5, 0.5);
    let tri = osc(OscShape::Triangle, F0, 0.5, 0.5);
    let pi = std::f64::consts::PI;
    assert!(db_ratio(h(&saw, 1.0, 0.1), 2.0 / pi * f64::from(SAW_LEVEL)) < 0.1);
    assert!(db_ratio(h(&sq, 1.0, 0.1), 4.0 / pi * f64::from(SQUARE_LEVEL)) < 0.1);
    assert!(db_ratio(h(&tri, 1.0, 0.1), 8.0 / (pi * pi)) < 0.1);
    for k in [2.0, 3.0, 5.0] {
        assert!(db_ratio(h(&saw, k, 0.1) / h(&saw, 1.0, 0.1), 1.0 / k) < 0.5, "saw {k}");
    }
    for k in [3.0, 5.0] {
        assert!(db_ratio(h(&sq, k, 0.1) / h(&sq, 1.0, 0.1), 1.0 / k) < 0.5, "square {k}");
        assert!(db_ratio(h(&tri, k, 0.1) / h(&tri, 1.0, 0.1), 1.0 / (k * k)) < 0.5, "triangle {k}");
    }
    assert!(h(&sq, 2.0, 0.1) / h(&sq, 1.0, 0.1) < 0.01);
    assert!(h(&tri, 2.0, 0.1) / h(&tri, 1.0, 0.1) < 0.01);
}

// ── pulse worklet (port of pulse.audio.test.ts) ────────────────────────────────────────────────

#[test]
fn pulse_has_the_requested_pitch_and_small_blep_overshoot() {
    let out = osc(OscShape::Pulse, 440.0, 0.5, 1.0);
    assert!(peak(&out) > 0.95 && peak(&out) < 1.15);
    assert!((dominant_frequency(&out, SR, 32768, 4800, 20.0, 20000.0) - 440.0).abs() < 2.0);
}

#[test]
fn pulse_at_50_percent_is_dc_balanced_with_the_square_series() {
    let out = osc(OscShape::Pulse, F0, 0.5, 1.0);
    let mean = out[4800..].iter().map(|&v| f64::from(v)).sum::<f64>() / (out.len() - 4800) as f64;
    assert!(mean.abs() < 0.01);
    let [h1, h2, h3, h5] = [1.0, 2.0, 3.0, 5.0].map(|k| h(&out, k, 0.1));
    let four_pi = 4.0 / std::f64::consts::PI;
    assert!(h1 > four_pi * 0.97 && h1 < four_pi * 1.03);
    assert!(h2 / h1 < 0.01);
    assert!((h3 / h1 - 1.0 / 3.0).abs() < 0.05);
    assert!((h5 / h1 - 1.0 / 5.0).abs() < 0.05);
    // Same timbre as the square shape (the native square in JS), louder by the normalisation.
    let sq = osc(OscShape::Square, F0, 0.5, 1.0);
    for k in [3.0, 5.0, 7.0] {
        assert!((to_db(h(&out, k, 0.1) / h1) - to_db(h(&sq, k, 0.1) / h(&sq, 1.0, 0.1))).abs() < 0.5);
    }
    assert!(db_ratio(h1, h(&sq, 1.0, 0.1)) < 1.6);
}

#[test]
fn narrow_pulses_carry_even_harmonics() {
    let out = osc(OscShape::Pulse, 220.0, 0.25, 1.0);
    let size = 32768;
    let mag = spectrum(&out, size, 4800);
    // Harmonic n ∝ |sin(nπd)|/n: at d = 0.25 the 4th vanishes, the 2nd does not.
    assert!(amplitude_at(&mag, SR, size, 440.0) > 0.2);
    assert!(amplitude_at(&mag, SR, size, 880.0) < 0.03);
}

#[test]
fn sweeping_the_pulse_width_has_no_extra_edges() {
    let out = osc_with(OscShape::Pulse, 1.0, |_| 110.0, |t| 0.1 + 0.8 * t);
    // About two full-scale edges per period (220 a second) and no stray steps.
    let edges = find_clicks(&out, 1.0).len();
    assert!((200..240).contains(&edges), "{edges} edges");
}

#[test]
fn audio_rate_pwm_is_smooth() {
    let out =
        osc_with(OscShape::Pulse, 1.0, |_| 110.0, |t| 0.5 + 0.3 * (std::f64::consts::TAU * 3.0 * t).sin());
    assert!(peak(&out) < 1.2);
    assert!(rms(&out[4800..]) > 0.8);
}

#[test]
fn pulse_widths_out_of_range_are_clamped_to_keep_both_edges() {
    for w in [-0.5, 0.0, 1.0, 1.5] {
        let out = osc(OscShape::Pulse, 1000.0, w, 0.1);
        assert!(out.iter().all(|v| v.is_finite()) && peak(&out) < 1.2);
        assert!(rms(&out) > 0.5, "width {w} still sounds");
    }
}

// ── noise ──────────────────────────────────────────────────────────────────────────────────────

#[test]
fn mulberry32_matches_the_js_prng() {
    // prng(1100) in effects/impulse.ts.
    let mut r = Mulberry32::new(1100);
    for want in [0.745_771_989_226_341_2, 0.809_548_009_885_475, 0.732_965_268_427_506_1] {
        assert_eq!(r.next_f64(), want);
    }
}

#[test]
fn noise_is_uniform_deterministic_and_broadband() {
    let render = |seed| {
        let mut n = Noise::new(seed);
        let mut out = vec![0.0f32; 48000];
        for b in out.chunks_mut(BLOCK) {
            n.process(b);
        }
        out
    };
    let a = render(7);
    assert_eq!(a, render(7));
    assert_ne!(a, render(8));
    assert!((rms(&a) - 1.0 / 3f64.sqrt()).abs() < 0.01);
    assert!(peak(&a) <= 1.0);
    let mean = a.iter().map(|&v| f64::from(v)).sum::<f64>() / a.len() as f64;
    assert!(mean.abs() < 0.01);
    // Flat spectrum: low and high bands carry similar energy.
    let mag = spectrum(&a, 16384, 0);
    let band = |lo: usize, hi: usize| mag[lo..hi].iter().map(|m| m * m).sum::<f64>() / (hi - lo) as f64;
    assert!(db_ratio(band(10, 1000), band(6000, 8000)) < 1.0);
}

// ── slot: start, detune, swaps (ports of osc-slot behaviour in voice tests) ────────────────────

/// Render a slot at a constant pitch for `seconds`, calling `script` first.
fn slot_render(
    kind: impl Into<SlotKind>,
    hz: f64,
    seconds: f64,
    script: impl FnOnce(&mut OscSlot),
) -> Vec<f32> {
    slot_render_with(kind, seconds, |_| hz, |_| 0.0, script)
}

fn slot_render_with(
    kind: impl Into<SlotKind>,
    seconds: f64,
    hz: impl Fn(f64) -> f64,
    pw_mod: impl Fn(f64) -> f64,
    script: impl FnOnce(&mut OscSlot),
) -> Vec<f32> {
    let n = (seconds * SR) as usize;
    let pitch: Vec<f32> = (0..n).map(|i| hz(i as f64 / SR) as f32).collect();
    let pwm: Vec<f32> = (0..n).map(|i| pw_mod(i as f64 / SR) as f32).collect();
    let mut slot = OscSlot::new(kind, SR);
    script(&mut slot);
    let mut out = vec![0.0; n];
    for (k, ((o, p), m)) in out.chunks_mut(BLOCK).zip(pitch.chunks(BLOCK)).zip(pwm.chunks(BLOCK)).enumerate()
    {
        let inputs = SlotInputs { pitch_hz: p, pitch_mod_cents: None, pw_mod: Some(m) };
        slot.process(inputs, o, (k * BLOCK) as f64 / SR);
    }
    out
}

#[test]
fn slot_is_silent_until_start_then_begins_at_phase_zero_on_the_sample() {
    let start = 1000.0 / SR;
    let out = slot_render(OscShape::Sine, 440.0, 0.1, |s| s.start(start));
    assert_eq!(peak(&out[..1000]), 0.0);
    assert!(out[1000].abs() < 1e-6 && out[1001] > 0.0);
    let expected = (std::f64::consts::TAU * 440.0 / SR).sin();
    assert!((f64::from(out[1001]) - expected).abs() < 1e-5);
}

#[test]
fn slot_stops_at_the_stop_time() {
    let out = slot_render(OscShape::Sawtooth, 440.0, 0.5, |s| {
        s.start(0.0);
        s.stop(0.25);
    });
    assert!(peak(&out[..12000]) > 0.5);
    assert_eq!(peak(&out[12000..]), 0.0);
}

#[test]
fn off_slot_is_silent() {
    let out = slot_render(WaveformOrOff::Off, 440.0, 0.1, |s| s.start(0.0));
    assert_eq!(peak(&out), 0.0);
}

#[test]
fn detune_set_before_start_jumps_and_live_detune_glides() {
    let out = slot_render(OscShape::Sine, 440.0, 1.0, |s| {
        s.set_detune(1200.0, 0.0, 0.01);
        s.start(0.0);
    });
    let zc = pitch_by_zero_crossings(&out[..4800], SR).unwrap();
    assert!(cents(zc, 880.0).abs() < 0.5, "no chirp at note start: {zc}");

    let out = slot_render(OscShape::Sine, 440.0, 1.0, |s| {
        s.start(0.0);
        s.set_detune(-1200.0, 0.5, 0.01);
    });
    let before = pitch_by_zero_crossings(&out[4800..23000], SR).unwrap();
    let after = pitch_by_zero_crossings(&out[26400..], SR).unwrap();
    assert!(cents(before, 440.0).abs() < 0.5 && cents(after, 220.0).abs() < 0.5);
    assert!(max_step(&out) < 0.06, "glide is smooth");
}

#[test]
fn pitch_mod_cents_add_to_the_detune() {
    let mut slot = OscSlot::new(OscShape::Square, SR);
    slot.set_detune(700.0, 0.0, 0.01);
    slot.start(0.0);
    let n = 48000;
    let pitch = vec![200.0f32; n];
    let modc = vec![500.0f32; n];
    let mut out = vec![0.0; n];
    for (k, o) in out.chunks_mut(BLOCK).enumerate() {
        let r = k * BLOCK..k * BLOCK + o.len();
        let inputs =
            SlotInputs { pitch_hz: &pitch[r.clone()], pitch_mod_cents: Some(&modc[r]), pw_mod: None };
        slot.process(inputs, o, (k * BLOCK) as f64 / SR);
    }
    let zc = pitch_by_zero_crossings(&out, SR).unwrap();
    assert!(cents(zc, 400.0).abs() < 0.5, "{zc}");
}

#[test]
fn sub_oscillator_follows_osc_a_an_octave_or_two_down() {
    let a = tuning::osc_cents(0.0, 7.0, 0.0);
    for (octave, ratio) in [(-1.0, 0.5), (-2.0, 0.25)] {
        let out = slot_render(SubWaveform::Square, 440.0, 1.0, |s| {
            s.set_detune(tuning::sub_cents(a, octave), 0.0, 0.01);
            s.start(0.0);
        });
        let want = 440.0 * tuning::cents_to_ratio(700.0) * ratio;
        let zc = pitch_by_zero_crossings(&out, SR).unwrap();
        assert!(cents(zc, want).abs() < 0.5, "{octave}: {zc} vs {want}");
    }
    assert_eq!(SlotKind::from(SubWaveform::Off), SlotKind::Off);
}

#[test]
fn switching_sine_to_pulse_mid_note_crossfades_without_overload_or_dropout() {
    let out = slot_render(Waveform::Sine, F0, 1.0, |s| {
        s.start(0.0);
        s.set_kind(Waveform::Pulse, 0.4);
    });
    assert!((h(&out, 3.0, 0.7) / h(&out, 1.0, 0.7) - 1.0 / 3.0).abs() < 0.05);
    let window = &out[(0.38 * SR) as usize..(0.46 * SR) as usize];
    assert!(peak(window) < 1.15 && peak(window) > 0.75);
    // Before the swap: pure sine.
    assert!(h(&out, 3.0, 0.2) / h(&out, 1.0, 0.2) < 1e-3);
}

#[test]
fn changing_waveform_while_held_does_not_click() {
    // voice.audio.test.ts allows 0.07 at mixer level 0.8.
    let out = slot_render(Waveform::Sine, 440.0, 1.0, |s| {
        s.start(0.0);
        s.set_kind(Waveform::Triangle, 0.5);
    });
    assert!(max_step(&out[(0.4 * SR) as usize..(0.7 * SR) as usize]) < 0.07 / 0.8);
    let f = dominant_frequency(&out, SR, 16384, (0.7 * SR) as usize, 20.0, 20000.0);
    assert!(f > 430.0);
}

#[test]
fn switching_a_slot_on_and_off_while_held_does_not_click() {
    // The sub oscillator test from voice.audio.test.ts (0.12 at mixer 0.8).
    let out = slot_render(SubWaveform::Off, 220.0, 1.0, |s| {
        s.start(0.0);
        s.set_kind(SubWaveform::Sine, 0.3);
        s.set_kind(SubWaveform::Off, 0.6);
    });
    assert!(max_step(&out) < 0.12 / 0.8);
    assert!(peak(&out[(0.35 * SR) as usize..(0.55 * SR) as usize]) > 0.95);
    assert_eq!(peak(&out[(0.62 * SR) as usize..]), 0.0);
}

#[test]
fn rapid_swaps_never_overload_and_settle_on_the_last_kind() {
    let out = slot_render(Waveform::Sawtooth, F0, 0.6, |s| {
        s.start(0.0);
        for (i, w) in [
            Waveform::Square,
            Waveform::Sine,
            Waveform::Pulse,
            Waveform::Triangle,
            Waveform::Sine,
            Waveform::Square,
        ]
        .into_iter()
        .enumerate()
        {
            s.set_kind(w, 0.2 + i as f64 * 0.002);
        }
    });
    assert!(peak(&out) < 1.2);
    // Settled on a square: odd harmonics only, at the square's level.
    assert!(h(&out, 2.0, 0.4) / h(&out, 1.0, 0.4) < 0.01);
    assert!(db_ratio(rms(&out[(0.4 * SR) as usize..]), f64::from(SQUARE_LEVEL)) < 0.5);
}

#[test]
fn live_pulse_width_changes_are_smooth() {
    // Port of voice-pulse.audio.test.ts: no steps beyond the pulse edges (2 × 1.35 at level 1).
    let out = slot_render(Waveform::Pulse, F0, 1.2, |s| {
        s.set_pulse_width(0.5, 0.0, 0.01);
        s.start(0.0);
        s.set_pulse_width(0.15, 0.5, 0.01);
    });
    assert!(h(&out, 2.0, 0.2) / h(&out, 1.0, 0.2) < 0.02);
    assert!(h(&out, 2.0, 0.8) / h(&out, 1.0, 0.8) > 0.4);
    assert_eq!(find_clicks(&out, 2.0 * 1.35), Vec::<usize>::new());
}

#[test]
fn pulse_width_mod_input_moves_the_width() {
    let out = slot_render_with(Waveform::Pulse, 1.0, |_| F0, |_| -0.25, |s| s.start(0.0));
    // 0.5 − 0.25 = 25%: the 2nd harmonic is strong.
    assert!(h(&out, 2.0, 0.5) / h(&out, 1.0, 0.5) > 0.6);
}

#[test]
fn reset_reuses_the_slot_for_a_new_note() {
    let mut slot = OscSlot::new(Waveform::Sawtooth, SR);
    slot.start(0.0);
    slot.stop(0.001);
    let pitch = [440.0f32; BLOCK];
    let mut out = [0.0f32; BLOCK];
    slot.process(SlotInputs { pitch_hz: &pitch, pitch_mod_cents: None, pw_mod: None }, &mut out, 0.0);
    assert!(!slot.is_active());
    slot.reset(Waveform::Sine.into());
    assert!(!slot.is_started() && slot.kind() == SlotKind::Osc(OscShape::Sine));
    slot.start(BLOCK as f64 / SR);
    slot.process(
        SlotInputs { pitch_hz: &pitch, pitch_mod_cents: None, pw_mod: None },
        &mut out,
        BLOCK as f64 / SR,
    );
    assert!(out[0].abs() < 1e-6 && out[1] > 0.0 && slot.is_active());
}

#[test]
fn output_does_not_depend_on_block_size() {
    let render = |block: usize| {
        let n = 20000;
        let pitch = vec![300.0f32; n];
        let mut slot = OscSlot::new(Waveform::Sawtooth, SR);
        slot.start(0.01);
        slot.set_kind(Waveform::Pulse, 0.2);
        slot.stop(0.4);
        let mut out = vec![0.0; n];
        for (k, o) in out.chunks_mut(block).enumerate() {
            let r = k * block..k * block + o.len();
            slot.process(
                SlotInputs { pitch_hz: &pitch[r], pitch_mod_cents: None, pw_mod: None },
                o,
                (k * block) as f64 / SR,
            );
        }
        out
    };
    let a = render(BLOCK);
    let b = render(37);
    assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5));
}

#[test]
fn many_live_detune_and_width_changes_do_not_pile_up_events() {
    // A knob dragged for a second sends a change every block; each must settle, not queue.
    let mut slot = OscSlot::new(Waveform::Pulse, SR);
    slot.start(0.0);
    let pitch = [440.0f32; BLOCK];
    let mut out = [0.0f32; BLOCK];
    for i in 0..400u32 {
        let t = f64::from(i) * BLOCK as f64 / SR;
        slot.set_detune(f64::from(i % 100), t, 0.01);
        slot.set_pulse_width(0.2 + f64::from(i % 50) * 0.01, t, 0.01);
        slot.process(SlotInputs { pitch_hz: &pitch, pitch_mod_cents: None, pw_mod: None }, &mut out, t);
    }
    assert!(peak(&out) > 0.5);
}
