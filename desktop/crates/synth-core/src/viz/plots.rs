//! Geometry for the per-section plots (ports `src/core/viz/plots.ts`): filter cutoff with live
//! modulation, ADSR shapes with a dot per active voice, and the LFO cycle with a phase marker.
//! Pure, in 0 to 1 plot coordinates (x right, y up).
//!
//! The modulation constants and LFO shapes mirror `src/core/dsp/modulation.ts`, which the engine
//! also uses, so what the plots draw is what the engine does.

use std::f64::consts::PI;

use crate::contracts::engine::{EnvPosition, EnvStage, VoiceState};
use crate::params::{LfoDestination, LfoShape, PatchParams};

/// Filter envelope at +100% sweeps this many cents (6 octaves).
pub const FILTER_ENV_CENTS: f64 = 6.0 * 1200.0;
/// Full LFO depth on the cutoff sweeps ±4 octaves.
pub const LFO_CUTOFF_CENTS: f64 = 4800.0;
/// Decay and release cover 60 dB of their distance in the stated time (the engine's RT60).
pub const LN_1000: f64 = 6.907_755_278_982_137;

/// Fixed staircase drawn for sample-and-hold, which is random in the engine.
pub const SH_STAIRCASE: [f64; 8] = [0.6, -0.3, 0.9, -0.8, 0.2, -0.5, 0.7, -0.1];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// LFO value (-1 to 1) at cycle position `phase`, matching the engine's waveforms: all start at
/// 0 except the square (+1), and the first half-cycle is positive.
pub fn lfo_value(shape: LfoShape, phase: f64) -> f64 {
    let p = phase - phase.floor();
    match shape {
        LfoShape::Sine => (2.0 * PI * p).sin(),
        LfoShape::Triangle if p < 0.25 => 4.0 * p,
        LfoShape::Triangle if p < 0.75 => 2.0 - 4.0 * p,
        LfoShape::Triangle => 4.0 * p - 4.0,
        LfoShape::Sawtooth if p < 0.5 => 2.0 * p,
        LfoShape::Sawtooth => 2.0 * p - 2.0,
        LfoShape::Square if p < 0.5 => 1.0,
        LfoShape::Square => -1.0,
        LfoShape::SampleHold => {
            let n = SH_STAIRCASE.len();
            SH_STAIRCASE[((p * n as f64).floor() as usize).min(n - 1)]
        }
    }
}

// Filter

/// The patch values the filter plot depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterParams {
    pub cutoff: f64,
    pub env_amount: f64,
    pub key_tracking: f64,
    pub lfo_destination: LfoDestination,
    pub lfo_depth: f64,
    pub lfo_shape: LfoShape,
}

impl From<&PatchParams> for FilterParams {
    fn from(p: &PatchParams) -> Self {
        Self {
            cutoff: p.filter_cutoff,
            env_amount: p.filter_env_amount,
            key_tracking: p.filter_key_tracking,
            lfo_destination: p.lfo_destination,
            lfo_depth: p.lfo_depth,
            lfo_shape: p.lfo_shape,
        }
    }
}

/// Where one voice's cutoff actually is: the set cutoff moved by the filter envelope, key tracking
/// and (if it targets the cutoff) the LFO, all in cents as in the engine. With no voice, the set
/// cutoff. Clamped to 20 Hz to `nyquist`.
pub fn effective_cutoff_hz(
    p: &FilterParams,
    voice: Option<&VoiceState>,
    lfo_phase: f64,
    nyquist: f64,
) -> f64 {
    let Some(voice) = voice else { return p.cutoff };
    let mut cents = voice.filter.level * p.env_amount * FILTER_ENV_CENTS;
    cents += p.key_tracking * (f64::from(voice.pitch) - 60.0) * 100.0;
    if p.lfo_destination == LfoDestination::Cutoff {
        cents += p.lfo_depth * LFO_CUTOFF_CENTS * lfo_value(p.lfo_shape, lfo_phase);
    }
    (p.cutoff * 2f64.powf(cents / 1200.0)).max(20.0).min(nyquist)
}

// Envelopes

/// Attack, decay and release times in seconds, sustain as a 0 to 1 level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvShape {
    pub attack: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

impl EnvShape {
    pub fn amp(p: &PatchParams) -> Self {
        Self {
            attack: p.amp_env_attack,
            decay: p.amp_env_decay,
            sustain: p.amp_env_sustain,
            release: p.amp_env_release,
        }
    }

    pub fn filter(p: &PatchParams) -> Self {
        Self {
            attack: p.filter_env_attack,
            decay: p.filter_env_decay,
            sustain: p.filter_env_sustain,
            release: p.filter_env_release,
        }
    }
}

/// Fractions of the plot width for attack, decay, hold and release; they sum to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvLayout {
    pub attack: f64,
    pub decay: f64,
    pub hold: f64,
    pub release: f64,
}

/// Plot widths for the four stages. Times span 1 ms to 10 s, so widths follow log(1 + 1000·t) and
/// both short and long stages stay visible. The hold (sustain) segment has a fixed share.
pub fn envelope_layout(s: &EnvShape) -> EnvLayout {
    let width = |t: f64| 0.4 + (1.0 + 1000.0 * t).log10();
    let (attack, decay, release, hold) = (width(s.attack), width(s.decay), width(s.release), 1.2);
    let total = attack + decay + hold + release;
    EnvLayout { attack: attack / total, decay: decay / total, hold: hold / total, release: release / total }
}

/// Polyline of the whole ADSR, `n` points per stage.
pub fn envelope_points(s: &EnvShape, n: usize) -> Vec<Point> {
    let l = envelope_layout(s);
    let nf = n as f64;
    let mut pts = Vec::with_capacity(3 * n + 2);
    pts.extend((0..=n).map(|i| Point { x: (i as f64 / nf) * l.attack, y: i as f64 / nf }));
    pts.extend((1..=n).map(|i| {
        let u = i as f64 / nf;
        Point { x: l.attack + u * l.decay, y: s.sustain + (1.0 - s.sustain) * (-u * LN_1000).exp() }
    }));
    let hold_end = l.attack + l.decay + l.hold;
    pts.push(Point { x: hold_end, y: s.sustain });
    pts.extend((1..=n).map(|i| {
        let u = i as f64 / nf;
        Point { x: hold_end + u * l.release, y: s.sustain * (-u * LN_1000).exp() }
    }));
    pts
}

/// Where a voice's dot sits on the envelope plot. `peak` is the velocity-scaled peak the level is
/// measured against, so a quiet note rides the same curve instead of a smaller one.
pub fn envelope_dot(s: &EnvShape, pos: &EnvPosition, peak: f64) -> Point {
    let l = envelope_layout(s);
    let y = (pos.level / peak.max(1e-6)).clamp(0.0, 1.0);
    let frac = |stage_time: f64| (pos.elapsed / stage_time).clamp(0.0, 1.0);
    match pos.stage {
        EnvStage::Attack => Point { x: frac(s.attack) * l.attack, y },
        EnvStage::Decay => Point { x: l.attack + frac(s.decay) * l.decay, y },
        // Drifts across the hold segment so a held note visibly stays without running off the end.
        EnvStage::Sustain => {
            Point { x: l.attack + l.decay + l.hold * (1.0 - (-pos.elapsed / 2.0).exp()) * 0.9, y: s.sustain }
        }
        EnvStage::Release => Point { x: l.attack + l.decay + l.hold + frac(s.release) * l.release, y },
    }
}

// LFO

/// One LFO cycle as a polyline of `n + 1` points, y in 0 to 1 (0.5 = zero).
pub fn lfo_points(shape: LfoShape, n: usize) -> Vec<Point> {
    (0..=n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let phase = if i == n { 1.0 - 1e-9 } else { x };
            Point { x, y: 0.5 + 0.5 * lfo_value(shape, phase) }
        })
        .collect()
}

/// The phase marker on the LFO plot; `phase` may run past 1 and wraps.
pub fn lfo_marker(shape: LfoShape, phase: f64) -> Point {
    Point { x: phase - phase.floor(), y: 0.5 + 0.5 * lfo_value(shape, phase) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::SQRT_2;

    fn close(a: f64, b: f64, digits: i32) -> bool {
        (a - b).abs() < 10f64.powi(-digits) / 2.0
    }

    fn env(stage: EnvStage, elapsed: f64, level: f64) -> EnvPosition {
        EnvPosition { stage, elapsed, level }
    }

    fn voice(pitch: u8, filter: EnvPosition) -> VoiceState {
        VoiceState {
            id: 1,
            pitch,
            velocity: 100,
            held: true,
            lfo_phase: 0.0,
            amp: env(EnvStage::Sustain, 1.0, 0.8),
            filter,
        }
    }

    fn v60() -> VoiceState {
        voice(60, env(EnvStage::Sustain, 1.0, 0.0))
    }

    fn full_env() -> VoiceState {
        voice(60, env(EnvStage::Attack, 0.0, 1.0))
    }

    fn fp() -> FilterParams {
        FilterParams {
            cutoff: 1000.0,
            env_amount: 0.0,
            key_tracking: 0.0,
            lfo_destination: LfoDestination::Cutoff,
            lfo_depth: 0.0,
            lfo_shape: LfoShape::Sine,
        }
    }

    const NY: f64 = 24000.0;

    #[test]
    fn cutoff_is_the_set_value_without_voice_or_modulation() {
        assert_eq!(effective_cutoff_hz(&fp(), None, 0.3, NY), 1000.0);
        assert!(close(effective_cutoff_hz(&fp(), Some(&v60()), 0.3, NY), 1000.0, 6));
    }

    #[test]
    fn envelope_moves_cutoff_exponentially() {
        let p = FilterParams { cutoff: 200.0, env_amount: 1.0, ..fp() };
        assert!(close(effective_cutoff_hz(&p, Some(&full_env()), 0.0, NY), 200.0 * 64.0, 3));
        let p = FilterParams { cutoff: 8000.0, env_amount: -0.5, ..fp() };
        assert!(close(effective_cutoff_hz(&p, Some(&full_env()), 0.0, NY), 8000.0 / 8.0, 3));
    }

    #[test]
    fn key_tracking_follows_pitch_from_c4() {
        let v = voice(72, env(EnvStage::Sustain, 1.0, 0.0));
        let p = FilterParams { key_tracking: 1.0, ..fp() };
        assert!(close(effective_cutoff_hz(&p, Some(&v), 0.0, NY), 2000.0, 3));
        let p = FilterParams { key_tracking: 0.5, ..fp() };
        assert!(close(effective_cutoff_hz(&p, Some(&v), 0.0, NY), 1000.0 * SQRT_2, 3));
    }

    #[test]
    fn lfo_swings_cutoff_only_when_it_targets_it() {
        let p = FilterParams { lfo_depth: 0.5, ..fp() };
        assert!(close(effective_cutoff_hz(&p, Some(&v60()), 0.25, NY), 4000.0, 3));
        assert!(close(effective_cutoff_hz(&p, Some(&v60()), 0.75, NY), 250.0, 3));
        let p = FilterParams { lfo_destination: LfoDestination::Pitch, ..p };
        assert!(close(effective_cutoff_hz(&p, Some(&v60()), 0.25, NY), 1000.0, 6));
    }

    #[test]
    fn cutoff_stays_between_20_hz_and_nyquist() {
        let p = FilterParams { cutoff: 15000.0, env_amount: 1.0, ..fp() };
        assert_eq!(effective_cutoff_hz(&p, Some(&full_env()), 0.0, NY), 24000.0);
        let p = FilterParams { cutoff: 25.0, env_amount: -1.0, ..fp() };
        assert_eq!(effective_cutoff_hz(&p, Some(&full_env()), 0.0, NY), 20.0);
    }

    #[test]
    fn filter_params_read_from_a_patch() {
        let patch = PatchParams::default();
        let p = FilterParams::from(&patch);
        assert_eq!(p.cutoff, patch.filter_cutoff);
        assert_eq!(EnvShape::amp(&patch).release, patch.amp_env_release);
        assert_eq!(EnvShape::filter(&patch).decay, patch.filter_env_decay);
    }

    const SHAPE: EnvShape = EnvShape { attack: 0.05, decay: 0.4, sustain: 0.6, release: 1.2 };

    #[test]
    fn layout_sums_to_one_and_every_stage_is_visible() {
        let shapes = [
            SHAPE,
            EnvShape { attack: 0.001, decay: 0.001, sustain: 1.0, release: 0.001 },
            EnvShape { attack: 5.0, decay: 5.0, sustain: 0.0, release: 10.0 },
        ];
        for s in shapes {
            let l = envelope_layout(&s);
            assert!((l.attack + l.decay + l.hold + l.release - 1.0).abs() < 1e-10);
            assert!([l.attack, l.decay, l.hold, l.release].iter().all(|&v| v > 0.05));
        }
    }

    #[test]
    fn longer_stages_get_wider() {
        let a = envelope_layout(&EnvShape { attack: 0.01, ..SHAPE });
        let b = envelope_layout(&EnvShape { attack: 2.0, ..SHAPE });
        assert!(b.attack > a.attack);
    }

    #[test]
    fn draws_adsr_left_to_right_inside_the_unit_square() {
        let pts = envelope_points(&SHAPE, 24);
        assert_eq!(pts[0], Point { x: 0.0, y: 0.0 });
        let peak = pts.iter().find(|p| p.y == 1.0).unwrap();
        assert!((peak.x - envelope_layout(&SHAPE).attack).abs() < 1e-10);
        let last = pts.last().unwrap();
        assert!((last.x - 1.0).abs() < 1e-10);
        assert!(close(last.y, 0.6 / 1000.0, 6));
        assert!(pts.windows(2).all(|w| w[1].x >= w[0].x));
        assert!(pts.iter().all(|p| (0.0..=1.0 + 1e-9).contains(&p.x) && (0.0..=1.0 + 1e-9).contains(&p.y)));
    }

    #[test]
    fn uses_the_engine_60_db_time_constant() {
        assert_eq!(LN_1000, 1000f64.ln());
        let l = envelope_layout(&SHAPE);
        let pts = envelope_points(&SHAPE, 50);
        let end_of_decay = pts.iter().find(|p| (p.x - (l.attack + l.decay)).abs() < 1e-9).unwrap();
        assert!(close(end_of_decay.y, 0.6 + 0.4 / 1000.0, 6));
    }

    #[test]
    fn a_voice_dot_lies_on_the_drawn_curve() {
        let pts = envelope_points(&SHAPE, 200);
        let curve_y = |x: f64| match pts.iter().position(|p| p.x >= x) {
            None | Some(0) => pts[0].y,
            Some(i) => {
                let (a, b) = (pts[i - 1], pts[i]);
                if b.x == a.x { b.y } else { a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x) }
            }
        };
        let level_at = |stage: EnvStage, t: f64| match stage {
            EnvStage::Attack => t / SHAPE.attack,
            EnvStage::Decay => SHAPE.sustain + (1.0 - SHAPE.sustain) * (-t / SHAPE.decay * LN_1000).exp(),
            EnvStage::Release => SHAPE.sustain * (-t / SHAPE.release * LN_1000).exp(),
            EnvStage::Sustain => SHAPE.sustain,
        };
        let cases = [
            (EnvStage::Attack, 0.02),
            (EnvStage::Attack, 0.05),
            (EnvStage::Decay, 0.1),
            (EnvStage::Decay, 0.4),
            (EnvStage::Release, 0.3),
            (EnvStage::Release, 1.2),
        ];
        for (stage, t) in cases {
            let dot = envelope_dot(&SHAPE, &env(stage, t, level_at(stage, t) * 0.8), 0.8);
            assert!((dot.y - curve_y(dot.x)).abs() < 0.01, "{stage:?}@{t}");
        }
        let dot = envelope_dot(&SHAPE, &env(EnvStage::Attack, 0.05, 0.8), 0.8);
        assert!((dot.x - envelope_layout(&SHAPE).attack).abs() < 1e-10);
    }

    #[test]
    fn sustain_dot_stays_in_hold_and_quiet_notes_ride_the_same_curve() {
        let l = envelope_layout(&SHAPE);
        let d = envelope_dot(&SHAPE, &env(EnvStage::Sustain, 100.0, 0.3), 0.5);
        assert!(d.x > l.attack + l.decay);
        assert!(d.x < l.attack + l.decay + l.hold);
        assert_eq!(d.y, 0.6);
        let quiet = envelope_dot(&SHAPE, &env(EnvStage::Decay, 0.1, 0.25), 0.5);
        let loud = envelope_dot(&SHAPE, &env(EnvStage::Decay, 0.1, 0.5), 1.0);
        assert_eq!(quiet, loud);
    }

    #[test]
    fn lfo_plot_draws_one_cycle_in_the_unit_square() {
        for &s in LfoShape::ALL {
            let pts = lfo_points(s, 128);
            assert_eq!(pts[0].x, 0.0);
            assert_eq!(pts.last().unwrap().x, 1.0);
            assert!(pts.iter().all(|p| (0.0..=1.0).contains(&p.y)));
        }
    }

    #[test]
    fn lfo_marker_sits_on_the_curve_and_wraps() {
        assert_eq!(lfo_marker(LfoShape::Sine, 0.25), Point { x: 0.25, y: 1.0 });
        assert!((lfo_marker(LfoShape::Sine, 1.25).x - 0.25).abs() < 1e-10);
        assert_eq!(lfo_marker(LfoShape::Square, 0.1).y, 1.0);
        assert_eq!(lfo_marker(LfoShape::Square, 0.6).y, 0.0);
    }
}
