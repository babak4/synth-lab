//! Ports `effects.audio.test.ts`, `reverb-hub.audio.test.ts` and `impulse.test.ts`, plus
//! convolver tests. Assertions are on rendered samples only.

#![allow(clippy::many_single_char_names, clippy::type_complexity)]

use synth_core::params::{Division, ParamId, ParamType, ParamValue, PatchParams, ReverbSize};

use super::*;
use crate::measure::{from_db, peak, rms, to_db, tone_amplitude};
use crate::process::{BLOCK, ProcessStereo};

const SR: f64 = 48000.0;
const SIZES: [ReverbSize; 3] = [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall];

fn s(t: f64) -> usize {
    (t * SR).round() as usize
}

fn fx(f: impl FnOnce(&mut PatchParams)) -> PatchParams {
    let mut p = PatchParams { dist_tone: 20000.0, ..PatchParams::default() };
    f(&mut p);
    p
}

fn sine(hz: f64, amp: f64, n: usize) -> Vec<f32> {
    (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32).collect()
}

fn impulse(n: usize) -> Vec<f32> {
    let mut v = vec![0.0; n];
    v[0] = 1.0;
    v
}

fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (0.5 * (f64::from(s) / 4_294_967_296.0 * 2.0 - 1.0)) as f32
        })
        .collect()
}

type Script<'a> = &'a mut dyn FnMut(usize, &mut ChainWithHub);

/// Render a mono `source` (zero-padded) through a chain with a private hub; `script(frame, chain)`
/// runs before each block.
fn run_with(
    seconds: f64,
    source: &[f32],
    params: &PatchParams,
    script: Script,
) -> (Vec<f32>, Vec<f32>, ChainWithHub) {
    let mut unit = ChainWithHub::new(SR, params);
    let n = s(seconds);
    let mut l: Vec<f32> = (0..n).map(|i| source.get(i).copied().unwrap_or(0.0)).collect();
    let mut r = l.clone();
    for (b, (lb, rb)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
        script(b * BLOCK, &mut unit);
        unit.process_stereo(lb, rb, synth_core::contracts::SampleTime((b * BLOCK) as u64));
    }
    (l, r, unit)
}

fn run(seconds: f64, source: &[f32], params: &PatchParams) -> (Vec<f32>, Vec<f32>) {
    let (l, r, _) = run_with(seconds, source, params, &mut |_, _| {});
    (l, r)
}

/// True in the block that contains frame `at`.
fn hits(frame: usize, at: usize) -> bool {
    (frame..frame + BLOCK).contains(&at)
}

fn set(c: &mut ChainWithHub, id: ParamId, v: impl ParamType) {
    assert!(c.set_param(id, v.to_value(), false));
}

// ---------------------------------------------------------------------------------------------
// impulse.test.ts

#[test]
fn impulse_rt60_within_15_percent() {
    for size in SIZES {
        let [l, r] = generate_impulse(size, SR);
        let target = spec(size).rt60;
        for ch in [&l, &r] {
            let rt = measure_rt60(ch, SR);
            assert!((rt - target).abs() / target < 0.15, "{size:?}: {rt}");
        }
    }
}

#[test]
fn impulse_sizes_are_ordered() {
    let rt: Vec<f64> = SIZES.iter().map(|&z| measure_rt60(&generate_impulse(z, SR)[0], SR)).collect();
    assert!(rt[0] < rt[1] && rt[1] < rt[2]);
    let len: Vec<usize> = SIZES.iter().map(|&z| generate_impulse(z, SR)[0].len()).collect();
    assert!(len[0] < len[1] && len[1] < len[2]);
}

#[test]
fn impulse_is_deterministic_decorrelated_finite_unit_energy() {
    let a = generate_impulse(ReverbSize::Room, SR);
    let b = generate_impulse(ReverbSize::Room, SR);
    assert_eq!(a, b);
    assert_ne!(a[0], a[1]);
    let (mut dot, mut e0, mut e1) = (0.0, 0.0, 0.0);
    for (&x, &y) in a[0].iter().zip(&a[1]) {
        assert!(x.is_finite() && y.is_finite());
        dot += f64::from(x) * f64::from(y);
        e0 += f64::from(x).powi(2);
        e1 += f64::from(y).powi(2);
    }
    assert!((dot / (e0 * e1).sqrt()).abs() < 0.1);
    assert!((f64::midpoint(e0, e1) - 1.0).abs() < 5e-4);
}

#[test]
fn impulse_silent_pre_delay_and_tail_darkens() {
    let [l, _] = generate_impulse(ReverbSize::Hall, SR);
    let pre = s(spec(ReverbSize::Hall).pre_delay);
    assert!(l[..pre].iter().all(|&v| v == 0.0));
    let zc = |from: usize, to: usize| {
        (from + 1..to).filter(|&i| l[i - 1] * l[i] < 0.0).count() as f64 / ((to - from) as f64 / SR)
    };
    assert!(zc(s(0.4), s(0.6)) > zc(s(2.5), s(2.7)));
}

#[test]
fn impulse_matches_the_js_samples() {
    // Values printed by `generateImpulse` in `impulse.ts` (Node), stored as f32 there too.
    let [l, r] = generate_impulse(ReverbSize::Short, SR);
    assert_eq!(l.len(), 23856);
    for (got, js) in [
        (l[96], 0.021_206_794_306_635_857),
        (l[97], 0.033_227_670_937_776_566),
        (l[500], -0.007_970_957_085_490_227),
        (r[1000], 0.017_697_462_812_066_078),
        (l[20000], 0.000_001_327_591_689_914_697_8),
    ] {
        assert!((f64::from(got) - js).abs() <= 1e-7 * js.abs().max(1e-3), "{got} vs {js}");
    }
    let [h, _] = generate_impulse(ReverbSize::Hall, SR);
    assert_eq!(h.len(), 159_360);
    for (got, js) in [
        (h[960], -0.003_611_299_209_296_703_3),
        (h[5000], 0.003_944_503_609_091_043_5),
        (h[100_000], -0.000_045_637_789_298_780_26),
    ] {
        assert!((f64::from(got) - js).abs() <= 1e-7 * js.abs().max(1e-3), "{got} vs {js}");
    }
}

// ---------------------------------------------------------------------------------------------
// Convolver

#[test]
fn convolver_matches_direct_convolution_with_one_partition_of_latency() {
    let ir_l = noise(1000, 7);
    let ir_r = noise(700, 9);
    let mut ir_r_padded = ir_r.clone();
    ir_r_padded.resize(1000, 0.0);
    let mut conv = Convolver::new([&ir_l, &ir_r_padded], SR, false);
    let x = noise(3000, 3);
    let n = x.len() + PARTITION;
    let (mut yl, mut yr) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut input = x.clone();
    input.resize(n, 0.0);
    // Odd block sizes: the partitioning is independent of the caller's block.
    let mut i = 0;
    for (k, len) in [37usize, 100, 1, 128, 300].iter().cycle().enumerate() {
        if i >= n {
            break;
        }
        let len = (*len).min(n - i);
        let (a, b) = (&input[i..i + len], &input[i..i + len]);
        conv.process_add(a, b, &mut yl[i..i + len], &mut yr[i..i + len]);
        i += len;
        let _ = k;
    }
    for (ir, y) in [(&ir_l, &yl), (&ir_r, &yr)] {
        for t in (0..x.len()).step_by(7) {
            let direct: f64 = (0..ir.len().min(t + 1)).map(|j| f64::from(ir[j]) * f64::from(x[t - j])).sum();
            assert!(
                (direct - f64::from(y[t + PARTITION])).abs() < 1e-4,
                "t={t}: {direct} vs {}",
                y[t + PARTITION]
            );
        }
        assert!(y[..PARTITION].iter().all(|&v| v == 0.0));
    }
}

#[test]
fn convolver_does_one_partition_step_per_block_whatever_the_impulse() {
    for size in SIZES {
        let mut conv = Convolver::for_size(size, SR);
        let x = noise(BLOCK, 1);
        let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        for b in 0..50u64 {
            conv.process_add(&x, &x, &mut l, &mut r);
            // Exactly one fixed-cost step (2 FFT + 2 IFFT + 2 × partitions MACs) per 128 frames.
            assert_eq!(conv.steps(), b + 1);
        }
        // Smaller host blocks never do more than one step per call.
        let mut half = Convolver::for_size(size, SR);
        let mut last = 0;
        for _ in 0..50 {
            half.process_add(&x[..64], &x[..64], &mut l[..64], &mut r[..64]);
            assert!(half.steps() - last <= 1);
            last = half.steps();
        }
        assert_eq!(last, 25);
    }
}

#[test]
fn convolver_normalisation_matches_web_audio() {
    // Unit-energy impulse of n frames: scale = 0.00125 × 44100/sr × sqrt(n).
    let [l, r] = generate_impulse(ReverbSize::Room, SR);
    let expected = 0.001_25 * 44_100.0 / SR * (l.len() as f64).sqrt();
    let got = convolver::normalization_scale(&[&l, &r], SR);
    assert!((got / expected - 1.0).abs() < 1e-3, "{got} vs {expected}");
}

// ---------------------------------------------------------------------------------------------
// Bypass

#[test]
fn every_effect_off_is_bit_transparent() {
    let x = noise(s(1.0), 1);
    let (l, r) = run(1.0, &x, &fx(|_| {}));
    assert_eq!(l, x);
    assert_eq!(r, x);
}

#[test]
fn configured_but_off_is_still_transparent() {
    let x = noise(s(0.5), 1);
    let loud = fx(|p| {
        p.dist_drive = 36.0;
        p.dist_mix = 1.0;
        p.delay_mix = 1.0;
        p.delay_feedback = 0.9;
        p.reverb_mix = 1.0;
    });
    let (l, _) = run(0.5, &x, &loud);
    assert_eq!(l, x);
}

// ---------------------------------------------------------------------------------------------
// Distortion

const F0: f64 = 480.0; // 100-sample period: exact DFT bins

fn harmonic(x: &[f32], k: f64) -> f64 {
    tone_amplitude(&x[s(0.5)..s(0.5) + 9600], SR, k * F0)
}

#[test]
fn distortion_adds_odd_harmonics_bounds_output_and_mix_zero_is_dry() {
    let src = sine(F0, 0.8, s(1.0));
    let (hot, _) = run(
        1.0,
        &src,
        &fx(|p| {
            p.dist_on = true;
            p.dist_drive = 24.0;
            p.dist_mix = 1.0;
        }),
    );
    assert!(to_db(harmonic(&hot, 3.0) / harmonic(&hot, 1.0)) > -20.0);
    assert!(harmonic(&hot, 2.0) / harmonic(&hot, 1.0) < 0.02);
    assert!(peak(&hot) <= 1.0);

    let (dry, _) = run(
        1.0,
        &src,
        &fx(|p| {
            p.dist_on = true;
            p.dist_drive = 24.0;
            p.dist_mix = 0.0;
        }),
    );
    let (off, _) = run(1.0, &src, &fx(|_| {}));
    assert!((rms(&dry[s(0.5)..]) - rms(&off[s(0.5)..])).abs() < 1e-4);
}

#[test]
fn distortion_is_nearly_linear_for_small_signals_at_low_drive() {
    let (l, _) = run(
        1.0,
        &sine(F0, 0.02, s(1.0)),
        &fx(|p| {
            p.dist_on = true;
            p.dist_drive = 0.0;
            p.dist_mix = 1.0;
        }),
    );
    assert!(to_db(harmonic(&l, 3.0) / harmonic(&l, 1.0)) < -40.0);
}

#[test]
fn oversampling_suppresses_aliases_versus_a_plain_shaper() {
    // 9.6 kHz → 3rd harmonic 28.8 kHz folds to 19.2 kHz (period exactly 5 samples).
    let src = sine(9600.0, 0.8, s(1.0));
    let alias = |x: &[f32]| tone_amplitude(&x[s(0.5)..s(0.5) + 9600], SR, 19200.0);
    let (ours, _) = run(
        1.0,
        &src,
        &fx(|p| {
            p.dist_on = true;
            p.dist_drive = 18.0;
            p.dist_mix = 1.0;
        }),
    );
    let pre = 0.5 * from_db(18.0);
    let naive: Vec<f32> = src.iter().map(|&x| (distortion::shape(f64::from(x) * pre) * 0.7) as f32).collect();
    assert!(to_db(alias(&naive)) - to_db(alias(&ours)) > 10.0);
}

#[test]
fn distortion_tone_removes_highs() {
    let src = sine(4800.0, 0.8, s(1.0));
    let with_tone = |hz: f64| {
        run(
            1.0,
            &src,
            &fx(|p| {
                p.dist_on = true;
                p.dist_drive = 12.0;
                p.dist_mix = 1.0;
                p.dist_tone = hz;
            }),
        )
        .0
    };
    let bright = with_tone(20000.0);
    let dark = with_tone(1000.0);
    assert!(rms(&dark[s(0.5)..]) < rms(&bright[s(0.5)..]) * 0.3);
}

// ---------------------------------------------------------------------------------------------
// Delay

const T: f64 = 0.1;

fn at(x: &[f32], t: f64) -> f64 {
    let c = s(t);
    peak(&x[c.saturating_sub(3)..c + 4])
}

fn delay_base(p: &mut PatchParams) {
    p.delay_on = true;
    p.delay_time = T;
    p.delay_mix = 1.0;
    p.delay_feedback = 0.5;
}

#[test]
fn delay_repeats_at_the_delay_time_scaled_by_feedback() {
    let (l, r) = run(1.0, &impulse(10), &fx(delay_base));
    assert!((at(&l, 0.0) - 1.0).abs() < 1e-3);
    assert!((at(&l, T) - 1.0).abs() < 1e-2);
    assert!((at(&l, 2.0 * T) - 0.5).abs() < 1e-2);
    assert!((at(&l, 3.0 * T) - 0.25).abs() < 1e-2);
    assert!((at(&r, 2.0 * T) - 0.5).abs() < 1e-2);
    assert!(at(&l, 1.5 * T) < 1e-3);
}

#[test]
fn delay_ping_pong_alternates_sides() {
    let (l, r) = run(
        1.0,
        &impulse(10),
        &fx(|p| {
            delay_base(p);
            p.delay_pingpong = true;
        }),
    );
    // A mono impulse enters on the left as (l + r) / 2 = 1.
    assert!((at(&l, T) - 1.0).abs() < 1e-2);
    assert!(at(&r, T) < 1e-3);
    assert!((at(&r, 2.0 * T) - 0.5).abs() < 1e-2);
    assert!(at(&l, 2.0 * T) < 1e-3);
    assert!((at(&l, 3.0 * T) - 0.25).abs() < 1e-2);
}

#[test]
fn delay_feedback_is_capped_at_0_9() {
    let (l, _) = run(
        1.0,
        &impulse(10),
        &fx(|p| {
            delay_base(p);
            p.delay_feedback = 0.9;
        }),
    );
    assert!((at(&l, 2.0 * T) / at(&l, T) - 0.9).abs() < 1e-2);
    let (forced, _, _) = run_with(1.0, &impulse(10), &fx(delay_base), &mut |f, c| {
        if f == 0 {
            c.chain.delay_mut().set_feedback(5.0);
        }
    });
    assert!((at(&forced, 2.0 * T) / at(&forced, T) - 0.9).abs() < 1e-2);
}

#[test]
fn long_ping_pong_at_max_feedback_decays_monotonically() {
    let (l, r) = run(
        12.0,
        &impulse(100),
        &fx(|p| {
            delay_base(p);
            p.delay_feedback = 0.9;
            p.delay_pingpong = true;
            p.delay_time = 0.05;
        }),
    );
    let energy = |a: f64, b: f64| rms(&l[s(a)..s(b)]).powi(2) + rms(&r[s(a)..s(b)]).powi(2);
    let windows: Vec<f64> = [0.1, 2.0, 4.0, 6.0, 8.0, 10.0].iter().map(|&t| energy(t, t + 1.5)).collect();
    assert!(windows.windows(2).all(|w| w[1] < w[0]), "{windows:?}");
    assert!(peak(&l) <= 1.0001);
}

#[test]
fn tempo_synced_echoes_land_exactly_on_the_grid() {
    for (bpm, division) in
        [(120.0, Division::Quarter), (150.0, Division::Eighth), (90.0, Division::Sixteenth)]
    {
        let step = synced_seconds(bpm, division) * SR;
        assert_eq!(step.fract(), 0.0, "test grid must be whole frames");
        let step = step as usize;
        let (l, _, _) = run_with(
            2.0,
            &impulse(1),
            &fx(|p| {
                delay_base(p);
                p.delay_sync = true;
                p.delay_division = division;
            }),
            &mut |f, c| {
                if f == 0 {
                    c.chain.set_tempo(bpm);
                }
            },
        );
        let mut expected = 1.0f32;
        for k in 1..=(s(2.0) - 1) / step {
            let i = k * step;
            // Sample-exact: the echo is a single sample of exactly feedback^(k-1), nothing beside it.
            assert_eq!(l[i], expected, "{bpm} bpm echo {k}");
            assert_eq!(l[i - 1], 0.0);
            assert_eq!(l[i + 1], 0.0);
            expected *= 0.5;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Reverb

fn wet_only(size: ReverbSize, seconds: f64) -> Vec<f32> {
    let (on, _) = run(
        seconds,
        &impulse(1),
        &fx(|p| {
            p.reverb_on = true;
            p.reverb_size = size;
            p.reverb_mix = 1.0;
        }),
    );
    let (off, _) = run(seconds, &impulse(1), &fx(|_| {}));
    on.iter().zip(&off).map(|(a, b)| a - b).collect()
}

#[test]
fn reverb_sizes_decay_at_their_rt60_in_order() {
    let mut measured = Vec::new();
    for size in SIZES {
        let rt = measure_rt60(&wet_only(size, spec(size).rt60 * 1.1 + 0.3), SR);
        let target = spec(size).rt60;
        assert!((rt - target).abs() / target < 0.25, "{size:?}: {rt}");
        measured.push(rt);
    }
    assert!(measured[0] < measured[1] && measured[1] < measured[2]);
}

#[test]
fn reverb_is_stereo_from_a_mono_source() {
    let (l, r) = run(
        2.0,
        &impulse(1),
        &fx(|p| {
            p.reverb_on = true;
            p.reverb_mix = 1.0;
        }),
    );
    let (mut dot, mut l2, mut r2) = (0.0, 0.0, 0.0);
    for i in s(0.05)..l.len() {
        dot += f64::from(l[i]) * f64::from(r[i]);
        l2 += f64::from(l[i]).powi(2);
        r2 += f64::from(r[i]).powi(2);
    }
    assert!((dot / (l2 * r2).sqrt()).abs() < 0.2);
}

#[test]
fn reverb_size_switch_neither_drops_out_nor_spikes() {
    let (l, _, _) = run_with(
        3.0,
        &noise(s(3.0), 1),
        &fx(|p| {
            p.reverb_on = true;
            p.reverb_size = ReverbSize::Short;
            p.reverb_mix = 1.0;
        }),
        &mut |f, c| {
            if hits(f, s(1.5)) {
                set(c, ParamId::ReverbSize, ReverbSize::Hall);
            }
        },
    );
    let win = |t: f64| rms(&l[s(t)..s(t + 0.02)]);
    let around: Vec<f64> = [1.4, 1.46, 1.5, 1.52, 1.54, 1.6, 1.7].iter().map(|&t| win(t)).collect();
    let (lo, hi) = around.iter().fold((f64::MAX, 0.0f64), |(a, b), &v| (a.min(v), b.max(v)));
    assert!(lo > 0.4 * hi, "{around:?}");
    assert!(peak(&l[s(1.48)..s(1.62)]) < 2.2 * peak(&l[s(1.2)..s(1.4)]));
}

// ---------------------------------------------------------------------------------------------
// Reverb CPU lifecycle

fn render_silence(c: &mut ChainWithHub, seconds: f64) {
    let mut l = vec![0.0; BLOCK];
    let mut r = vec![0.0; BLOCK];
    for _ in 0..s(seconds).div_ceil(BLOCK) {
        c.process_stereo(&mut l, &mut r, synth_core::contracts::SampleTime(0));
    }
}

#[test]
fn reverb_allocates_no_convolver_while_off_and_drops_it_after_disable() {
    let mut c = ChainWithHub::new(SR, &fx(|_| {}));
    assert!(!c.chain.reverb_active());
    assert_eq!(c.hub.active_convolvers(), 0);
    set(&mut c, ParamId::ReverbOn, true);
    assert!(c.chain.reverb_active());
    set(&mut c, ParamId::ReverbOn, false);
    assert!(c.chain.reverb_active()); // still there while the wet signal fades out…
    render_silence(&mut c, 0.3);
    assert!(!c.chain.reverb_active()); // …then released
    set(&mut c, ParamId::ReverbOn, true);
    assert!(c.chain.reverb_active());
}

#[test]
fn quick_reverb_toggle_keeps_the_convolver() {
    let mut c = ChainWithHub::new(SR, &fx(|p| p.reverb_on = true));
    set(&mut c, ParamId::ReverbOn, false);
    set(&mut c, ParamId::ReverbOn, true);
    render_silence(&mut c, 0.5);
    assert!(c.chain.reverb_active());
}

#[test]
fn reverb_size_change_while_off_is_remembered() {
    let mut c = ChainWithHub::new(SR, &fx(|p| p.reverb_size = ReverbSize::Short));
    set(&mut c, ParamId::ReverbSize, ReverbSize::Hall);
    assert!(!c.chain.reverb_active());
    set(&mut c, ParamId::ReverbOn, true);
    assert!(c.chain.reverb_active());
    assert!(c.hub.convolver(ReverbSize::Hall).is_some());
    assert!(c.hub.convolver(ReverbSize::Short).is_none());
}

// ---------------------------------------------------------------------------------------------
// Click-free switching

fn steps(x: &[f32], from: f64, to: f64) -> f64 {
    (s(from) + 1..s(to)).map(|i| f64::from((x[i] - x[i - 1]).abs())).fold(0.0, f64::max)
}

#[test]
fn effects_toggled_on_and_off_add_no_step() {
    let src = sine(440.0, 0.5, s(1.5));
    let cases: [(ParamId, fn(&mut PatchParams)); 3] = [
        (ParamId::DistOn, |p| {
            p.dist_drive = 18.0;
            p.dist_mix = 1.0;
        }),
        (ParamId::DelayOn, |p| {
            p.delay_mix = 1.0;
            p.delay_time = 0.07;
        }),
        (ParamId::ReverbOn, |p| p.reverb_mix = 1.0),
    ];
    for (id, extra) in cases {
        let (toggled, _, _) = run_with(1.5, &src, &fx(extra), &mut |f, c| {
            if hits(f, s(0.4)) {
                set(c, id, true);
            }
            if hits(f, s(0.9)) {
                set(c, id, false);
            }
        });
        let mut on = fx(extra);
        on.set(id, ParamValue::Bool(true)).unwrap();
        let (always, _) = run(1.5, &src, &on);
        let natural = steps(&always, 0.1, 1.4).max(2.0 * std::f64::consts::PI * 440.0 / SR * 0.5);
        assert!(steps(&toggled, 0.35, 0.6) < natural * 1.3, "{id:?} on");
        assert!(steps(&toggled, 0.85, 1.1) < natural * 1.3, "{id:?} off");
    }
}

#[test]
fn ping_pong_toggle_while_echoes_ring_is_click_free() {
    let (l, _, _) = run_with(
        2.0,
        &sine(440.0, 0.4, s(2.0)),
        &fx(|p| {
            p.delay_on = true;
            p.delay_mix = 0.8;
            p.delay_time = 0.12;
            p.delay_feedback = 0.6;
        }),
        &mut |f, c| {
            if hits(f, s(0.7)) {
                set(c, ParamId::DelayPingpong, true);
            }
            if hits(f, s(1.2)) {
                set(c, ParamId::DelayPingpong, false);
            }
        },
    );
    assert!(steps(&l, 0.65, 1.4) < 2.0 * std::f64::consts::PI * 440.0 / SR * 1.2 * 1.5);
}

// ---------------------------------------------------------------------------------------------
// Shared reverb hub (reverb-hub.audio.test.ts)

/// A decaying sawtooth burst per track (stands in for a synth note: 0.4 s, then release).
fn note(hz: f64, n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f64 / SR;
            let env = if t < 0.4 { 1.0 } else { (-(t - 0.4) / 0.02).exp() };
            (0.3 * env * (2.0 * (t * hz).fract() - 1.0)) as f32
        })
        .collect()
}

fn wet_track(i: usize) -> PatchParams {
    fx(|p| {
        p.reverb_on = true;
        p.reverb_size = ReverbSize::Room;
        p.reverb_mix = 0.8;
        p.dist_on = i == 1;
    })
}

/// Render `sources` as tracks into one stereo sum, with one shared hub (or a hub per track).
fn render_tracks(shared: bool, sources: &[Vec<f32>], gains: &[f64]) -> (Vec<f32>, ReverbHub) {
    let n = sources[0].len();
    let mut hub = ReverbHub::new(SR);
    let mut tracks: Vec<(EffectsChain, ReverbHub)> = sources
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let mut own = ReverbHub::new(SR);
            let chain = EffectsChain::new(SR, &wet_track(i), if shared { &mut hub } else { &mut own });
            (chain, own)
        })
        .collect();
    for (t, g) in tracks.iter_mut().zip(gains) {
        t.0.set_track_gain(*g, true);
    }
    let (mut sum_l, mut sum_r) = (vec![0.0f32; n], vec![0.0f32; n]);
    let (mut l, mut r) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    for start in (0..n).step_by(BLOCK) {
        let len = BLOCK.min(n - start);
        let (sl, sr) = (&mut sum_l[start..start + len], &mut sum_r[start..start + len]);
        for ((chain, own), src) in tracks.iter_mut().zip(sources) {
            l[..len].copy_from_slice(&src[start..start + len]);
            r[..len].copy_from_slice(&src[start..start + len]);
            if shared {
                chain.process(&mut l[..len], &mut r[..len], &mut hub);
            } else {
                chain.process(&mut l[..len], &mut r[..len], own);
                own.process_stereo(&mut l[..len], &mut r[..len]);
            }
            for i in 0..len {
                sl[i] += l[i];
                sr[i] += r[i];
            }
        }
        if shared {
            hub.process_stereo(sl, sr);
        }
    }
    (sum_l, hub)
}

#[test]
fn shared_hub_sounds_identical_to_a_convolver_per_track() {
    let n = s(2.5);
    let sources: Vec<Vec<f32>> = [130.8, 196.0, 329.6].iter().map(|&hz| note(hz, n)).collect();
    let (shared, hub) = render_tracks(true, &sources, &[1.0; 3]);
    assert_eq!(hub.active_convolvers(), 1);
    let (separate, _) = render_tracks(false, &sources, &[1.0; 3]);
    let err: f64 =
        shared.iter().zip(&separate).map(|(a, b)| f64::from(a - b).powi(2)).sum::<f64>() / n as f64;
    assert!(to_db(err.sqrt() / rms(&separate)) < -60.0);
    assert!(rms(&separate[s(1.5)..]) > 1e-5); // and it does contain a reverb tail
}

#[test]
fn one_convolver_for_any_number_of_tracks_sharing_a_size() {
    let mut hub = ReverbHub::new(SR);
    let _chains: Vec<EffectsChain> = (0..8).map(|i| EffectsChain::new(SR, &wet_track(i), &mut hub)).collect();
    assert_eq!(hub.active_convolvers(), 1);
}

#[test]
fn a_convolver_per_size_in_use() {
    let mut hub = ReverbHub::new(SR);
    let _chains: Vec<EffectsChain> =
        [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall, ReverbSize::Hall]
            .iter()
            .map(|&z| {
                EffectsChain::new(
                    SR,
                    &fx(|p| {
                        p.reverb_on = true;
                        p.reverb_size = z;
                    }),
                    &mut hub,
                )
            })
            .collect();
    assert_eq!(hub.active_convolvers(), 3);
    hub.clear();
    assert_eq!(hub.active_convolvers(), 0);
}

#[test]
fn track_gain_is_applied_before_the_send() {
    let src = vec![note(196.0, s(2.5))];
    let (muted, _) = render_tracks(true, &src, &[0.0]);
    assert!(peak(&muted) < 1e-4);
    let (open, _) = render_tracks(true, &src, &[1.0]);
    assert!(peak(&open) > 0.01);
    // Half gain = half the dry AND half the wet (post-fader send), so the whole mix halves.
    let (half, _) = render_tracks(true, &src, &[0.5]);
    assert!((to_db(rms(&half) / rms(&open)) + 6.02).abs() < 0.05);
}

#[test]
fn hub_releases_a_convolver_after_the_last_send_and_its_tail() {
    let mut hub = ReverbHub::new(SR);
    let (mut l, mut r) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let mut advance = |hub: &mut ReverbHub, seconds: f64| {
        for _ in 0..s(seconds).div_ceil(BLOCK) {
            hub.process_stereo(&mut l, &mut r);
        }
    };
    let a = hub.attach(ReverbSize::Short);
    let b = hub.attach(ReverbSize::Short);
    assert_eq!(hub.active_convolvers(), 1);
    hub.detach(a);
    advance(&mut hub, 10.0);
    assert_eq!(hub.active_convolvers(), 1); // b still attached
    hub.detach(b);
    advance(&mut hub, 0.3);
    assert_eq!(hub.active_convolvers(), 1); // tail still ringing out
    let c = hub.attach(ReverbSize::Short); // re-attached before release: kept
    advance(&mut hub, 10.0);
    assert_eq!(hub.active_convolvers(), 1);
    hub.detach(c);
    advance(&mut hub, 10.0);
    assert_eq!(hub.active_convolvers(), 0);
    assert!(hub.take_released().is_some());
    assert!(hub.take_released().is_none());
}

#[test]
fn installed_convolver_waits_stopped_and_is_reused_by_attach() {
    let mut hub = ReverbHub::new(SR);
    let built = Box::new(Convolver::for_size(ReverbSize::Room, SR));
    let addr = std::ptr::from_ref::<Convolver>(&built);
    assert!(hub.install(ReverbSize::Room, built).is_none());
    assert_eq!(hub.active_convolvers(), 0, "an installed convolver costs nothing until attached");
    let spare = Box::new(Convolver::for_size(ReverbSize::Room, SR));
    assert!(hub.install(ReverbSize::Room, spare).is_some(), "the slot is taken: handed back");

    let port = hub.attach(ReverbSize::Room);
    assert_eq!(hub.active_convolvers(), 1);
    assert!(std::ptr::eq(hub.convolver(ReverbSize::Room).unwrap(), addr), "attach reused it");
    let x = impulse(BLOCK);
    let (mut l, mut r) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
    let mut wet = 0.0;
    for _ in 0..(SR as usize / BLOCK) {
        hub.accumulate(&port, &x, &x, &[1.0; BLOCK]);
        l.fill(0.0);
        r.fill(0.0);
        hub.process_stereo(&mut l, &mut r);
        wet += rms(&l);
    }
    assert!(wet > 0.0, "the installed convolver runs once attached");
    hub.detach(port);
}
