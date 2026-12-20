//! Low-frequency oscillator (plan R2.4, ports `src/audio/modulation/lfo.ts`, `lfo-source.ts` and
//! `worklets/sh-lfo.worklet.js`, T1.5).
//!
//! ```text
//!   source ─► xfade ─► raw (±1) ─┬─► pitch depth   ─► pitch offset (cents)
//!                                ├─► cutoff depth  ─► cutoff offset (cents)
//!                                ├─► pw depth      ─► pulse-width offset
//!                                └─► (raw − 1) ─► amp depth ─► 1 + … = tremolo gain
//! ```
//!
//! As in the JS the routing is static: only the four depth gains change, each gliding with a short
//! time constant, so switching destination or depth is click-free. Shape changes and retriggers
//! crossfade over 3 ms from the old source to a new one that starts its cycle at phase 0.
//!
//! The periodic shapes are exact (no band-limiting, peak exactly ±1) and come from
//! [`synth_core::modulation::lfo_value`], the same function the LFO plot draws. Sample-and-hold
//! picks a new value in [−1, 1) each cycle from a seeded PRNG, so renders are deterministic.
//!
//! Times are audio-clock seconds. Commands may be scheduled ahead of rendering: rate and depth
//! changes go through [`SmoothedParam`] timelines and shape swaps through a small fixed queue.

use synth_core::contracts::SampleTime;
use synth_core::modulation::{lfo_scale, lfo_value};
use synth_core::params::{LfoDestination, LfoShape};

use crate::param::SmoothedParam;
use crate::process::Process;

/// Crossfade time for shape changes and retriggers.
pub const FADE_S: f64 = 0.003;
/// Depth, destination and rate changes settle within about this time.
pub const SMOOTH_S: f64 = 0.01;
/// Most shape swaps (shape changes, retriggers) that may be scheduled ahead of rendering.
pub const MAX_PENDING_SWAPS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LfoSettings {
    pub shape: LfoShape,
    /// Cycles per second. For tempo sync, pass [`crate::rate::effective_rate_hz`].
    pub rate_hz: f64,
    /// 0 to 1.
    pub depth: f64,
    pub destination: LfoDestination,
}

/// What the LFO does to a destination at output `lfo` (−1 to 1) and `depth` (0 to 1), as
/// `lfo.ts` wires it. Pitch and cutoff return an offset in cents, pulse width an offset to add to
/// the set width (the oscillator clamps it), and amp a gain multiplier (1 = untouched) that
/// swings between 1 − depth and 1.
pub fn destination_value(destination: LfoDestination, depth: f64, lfo: f64) -> f64 {
    let gain = depth * lfo_scale(destination);
    match destination {
        LfoDestination::Amp => tremolo(gain, lfo),
        _ => gain * lfo,
    }
}

/// Tremolo gain for an amp depth gain of `depth × LFO_AMP_SCALE`, so 1 − depth to 1.
fn tremolo(gain: f64, lfo: f64) -> f64 {
    1.0 + gain * (lfo - 1.0)
}

/// Glide `param` to `target` from time `at` (not before `now`, the next sample to render) with a
/// [`SMOOTH_S`]`/3` time constant. A change that starts now, with nothing scheduled later, first
/// folds the curve so far into a constant: `SmoothedParam::prune` keeps target curves, so a chain
/// of targets would otherwise fill its event list.
fn glide(param: &mut SmoothedParam, target: f64, at: f64, now: f64) {
    let at = at.max(now);
    if at == now && param.events().iter().all(|e| e.time() <= at) {
        let v = param.value_at(at);
        param.set_value(v);
    }
    param.set_target_at_time(target, at, SMOOTH_S / 3.0);
}

/// Per-sample outputs of [`Lfo::process_mod`]. All slices must have the same length.
#[derive(Debug)]
pub struct ModOutputs<'a> {
    /// Raw LFO, −1 to 1.
    pub raw: &'a mut [f32],
    /// Pitch offset in cents.
    pub pitch_cents: &'a mut [f32],
    /// Cutoff offset in cents.
    pub cutoff_cents: &'a mut [f32],
    /// Amplitude gain multiplier, 1 when amp is not the destination.
    pub amp_gain: &'a mut [f32],
    /// Offset to add to the pulse width (fraction).
    pub pulse_width: &'a mut [f32],
}

/// One running waveform.
#[derive(Debug, Clone, Copy)]
struct Source {
    shape: LfoShape,
    /// Cycle position, 0 to 1.
    phase: f64,
    /// Sample-and-hold value.
    held: f64,
    /// Start time; the source fades in from here when `fade_in` is set.
    at: f64,
    fade_in: bool,
}

impl Source {
    fn gain(&self, t: f64) -> f64 {
        if self.fade_in { ((t - self.at) / FADE_S).clamp(0.0, 1.0) } else { 1.0 }
    }

    /// Value at the current phase, then advance by `inc` cycles.
    fn tick(&mut self, inc: f64, rng: &mut Rng) -> f64 {
        if self.shape == LfoShape::SampleHold {
            // The worklet's order: advance, pick a new value on wrap, then output.
            self.phase += inc;
            if self.phase >= 1.0 {
                self.phase -= self.phase.floor();
                self.held = rng.bipolar();
            }
            return self.held;
        }
        let v = lfo_value(self.shape, self.phase);
        self.phase += inc;
        self.phase -= self.phase.floor();
        v
    }
}

#[derive(Debug, Clone, Copy)]
struct Swap {
    at: f64,
    shape: LfoShape,
}

/// xorshift32: tiny, seeded, allocation-free.
#[derive(Debug, Clone, Copy)]
struct Rng(u32);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9) | 1)
    }

    fn bipolar(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        f64::from(x) / 4_294_967_296.0 * 2.0 - 1.0
    }
}

const DESTINATIONS: [LfoDestination; 4] =
    [LfoDestination::Pitch, LfoDestination::Cutoff, LfoDestination::Amp, LfoDestination::PulseWidth];

/// An LFO. Runs from time 0; [`Lfo::restart`] retriggers it (for example on note-on in
/// retrigger mode).
#[derive(Debug, Clone)]
pub struct Lfo {
    sample_rate: f64,
    settings: LfoSettings,
    rate: SmoothedParam,
    /// Depth gains (`depth × lfo_scale`), indexed like [`DESTINATIONS`].
    depths: [SmoothedParam; 4],
    current: Source,
    fading: Option<(Source, f64)>,
    pending: [Swap; MAX_PENDING_SWAPS],
    pending_len: usize,
    rng: Rng,
    /// Time of the next sample to render.
    next_t: f64,
    // Phase bookkeeping for the UI marker.
    phase0: f64,
    t0: f64,
}

impl Lfo {
    /// `seed` drives sample-and-hold.
    pub fn new(sample_rate: f64, settings: LfoSettings, seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        let current =
            Source { shape: settings.shape, phase: 0.0, held: rng.bipolar(), at: 0.0, fade_in: false };
        let depths = DESTINATIONS.map(|d| SmoothedParam::new(Self::depth_gain(&settings, d)));
        Self {
            sample_rate,
            settings,
            rate: SmoothedParam::new(settings.rate_hz),
            depths,
            current,
            fading: None,
            pending: [Swap { at: 0.0, shape: settings.shape }; MAX_PENDING_SWAPS],
            pending_len: 0,
            rng,
            next_t: 0.0,
            phase0: 0.0,
            t0: 0.0,
        }
    }

    pub fn settings(&self) -> LfoSettings {
        self.settings
    }

    /// Cycle position 0 to 1 at audio time `t`, for display.
    pub fn phase_at(&self, t: f64) -> f64 {
        if t < self.t0 {
            return self.phase0;
        }
        let p = self.phase0 + (t - self.t0) * self.settings.rate_hz;
        p - p.floor()
    }

    // Settings

    /// Change shape at `at`: crossfades to the new shape, which starts its cycle at phase 0.
    pub fn set_shape(&mut self, shape: LfoShape, at: f64) {
        if shape == self.settings.shape {
            return;
        }
        self.settings.shape = shape;
        self.swap(at);
        // The new source starts at phase 0, so the marker does too (the TS left it running on).
        self.phase0 = 0.0;
        self.t0 = at.max(self.next_t);
    }

    /// Change rate (Hz) at `at`, gliding over about [`SMOOTH_S`].
    pub fn set_rate(&mut self, hz: f64, at: f64) {
        self.phase0 = self.phase_at(at);
        self.t0 = at;
        self.settings.rate_hz = hz;
        glide(&mut self.rate, hz, at, self.next_t);
    }

    pub fn set_depth(&mut self, depth: f64, at: f64) {
        self.settings.depth = depth;
        self.route(at);
    }

    pub fn set_destination(&mut self, destination: LfoDestination, at: f64) {
        self.settings.destination = destination;
        self.route(at);
    }

    /// Restart the cycle from phase 0 at `when` (retrigger mode). Crossfades to hide the jump.
    pub fn restart(&mut self, when: f64) {
        self.swap(when);
        self.phase0 = 0.0;
        self.t0 = when.max(self.next_t);
    }

    // Rendering

    /// Raw LFO (−1 to 1) for each sample of the block starting at `start`.
    pub fn fill_raw(&mut self, out: &mut [f32], start: SampleTime) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.tick(self.time(start, i)) as f32;
        }
        self.end_block(self.time(start, out.len()));
    }

    /// Raw LFO plus what it does to each destination, for each sample of the block.
    pub fn process_mod(&mut self, out: &mut ModOutputs<'_>, start: SampleTime) {
        let n = out.raw.len();
        debug_assert!(
            [out.pitch_cents.len(), out.cutoff_cents.len(), out.amp_gain.len(), out.pulse_width.len()]
                .iter()
                .all(|&l| l == n)
        );
        for i in 0..n {
            let t = self.time(start, i);
            let raw = self.tick(t);
            let [pitch, cutoff, amp, pw] = [0, 1, 2, 3].map(|d| self.depths[d].value_at(t));
            out.raw[i] = raw as f32;
            out.pitch_cents[i] = (pitch * raw) as f32;
            out.cutoff_cents[i] = (cutoff * raw) as f32;
            out.amp_gain[i] = tremolo(amp, raw) as f32;
            out.pulse_width[i] = (pw * raw) as f32;
        }
        self.end_block(self.time(start, n));
    }

    // Internals

    /// Audio time of frame `i` of a block starting at `start`.
    fn time(&self, start: SampleTime, i: usize) -> f64 {
        (start.0 + i as u64) as f64 / self.sample_rate
    }

    fn depth_gain(settings: &LfoSettings, d: LfoDestination) -> f64 {
        if d == settings.destination { settings.depth * lfo_scale(d) } else { 0.0 }
    }

    fn route(&mut self, at: f64) {
        for (param, d) in self.depths.iter_mut().zip(DESTINATIONS) {
            glide(param, Self::depth_gain(&self.settings, d), at, self.next_t);
        }
    }

    fn swap(&mut self, at: f64) {
        if self.pending_len == MAX_PENDING_SWAPS {
            debug_assert!(false, "too many LFO swaps scheduled ahead");
            self.pending.copy_within(1.., 0);
            self.pending_len -= 1;
        }
        self.pending[self.pending_len] = Swap { at: at.max(self.next_t), shape: self.settings.shape };
        self.pending_len += 1;
    }

    fn apply_swap(&mut self, swap: Swap, t: f64) {
        self.fading = Some((self.current, swap.at));
        let rate = self.rate.value_at(t);
        let phase = (t - swap.at) * rate;
        self.current = Source {
            shape: swap.shape,
            phase: phase - phase.floor(),
            held: self.rng.bipolar(),
            at: swap.at,
            fade_in: true,
        };
    }

    fn tick(&mut self, t: f64) -> f64 {
        while self.pending_len > 0 && self.pending[0].at <= t {
            let swap = self.pending[0];
            self.pending.copy_within(1..self.pending_len, 0);
            self.pending_len -= 1;
            self.apply_swap(swap, t);
        }
        let inc = self.rate.value_at(t) / self.sample_rate;
        let mut v = self.current.gain(t) * self.current.tick(inc, &mut self.rng);
        if let Some((src, from)) = &mut self.fading {
            let g = 1.0 - ((t - *from) / FADE_S).clamp(0.0, 1.0);
            if g <= 0.0 {
                self.fading = None;
            } else {
                v += g * src.tick(inc, &mut self.rng);
            }
        }
        v
    }

    fn end_block(&mut self, t_end: f64) {
        self.next_t = t_end;
        self.rate.prune(t_end);
        for d in &mut self.depths {
            d.prune(t_end);
        }
    }
}

impl Process for Lfo {
    fn process(&mut self, out: &mut [f32], start: SampleTime) {
        self.fill_raw(out, start);
    }
}

#[cfg(test)]
mod tests {
    //! Ports of `lfo.audio.test.ts` (shapes, rate, sample-and-hold, crossfades, destinations,
    //! retrigger, phase), asserting on rendered samples.
    use super::*;
    use crate::measure::{max_step, peak, pitch_by_zero_crossings, rms};
    use crate::process::BLOCK;
    use crate::rate::synced_rate_hz;
    use crate::render::render;
    use synth_core::params::Division;

    const SR: f64 = 48000.0;
    const DEFAULTS: LfoSettings =
        LfoSettings { shape: LfoShape::Sine, rate_hz: 2.0, depth: 1.0, destination: LfoDestination::Pitch };

    fn lfo(shape: LfoShape, rate_hz: f64) -> Lfo {
        Lfo::new(SR, LfoSettings { shape, rate_hz, ..DEFAULTS }, 1)
    }

    fn ups(x: &[f32]) -> usize {
        x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    fn idx(t: f64) -> usize {
        (t * SR).round() as usize
    }

    #[test]
    fn shapes_have_the_right_level_and_are_centred() {
        for (shape, expected_rms) in [
            (LfoShape::Sine, std::f64::consts::FRAC_1_SQRT_2),
            (LfoShape::Triangle, 1.0 / 3f64.sqrt()),
            (LfoShape::Sawtooth, 1.0 / 3f64.sqrt()),
            (LfoShape::Square, 1.0),
        ] {
            let out = render(2.0, SR, &mut lfo(shape, 2.0));
            assert!(peak(&out) > 0.99 && peak(&out) < 1.01, "{shape:?}");
            assert!((rms(&out) - expected_rms).abs() < 0.005, "{shape:?} rms {}", rms(&out));
            let mean = out.iter().map(|&v| f64::from(v)).sum::<f64>() / out.len() as f64;
            assert!(mean.abs() < 0.02, "{shape:?} mean {mean}");
        }
    }

    #[test]
    fn runs_at_the_set_rate() {
        for hz in [0.5, 2.0, 7.0, 20.0] {
            let out = render(4.0, SR, &mut lfo(LfoShape::Sine, hz));
            assert!((ups(&out) as f64 - hz * 4.0).abs() <= 1.0, "{hz} Hz: {} ups", ups(&out));
            if hz >= 1.0 {
                let measured = pitch_by_zero_crossings(&out, SR).unwrap();
                assert!((measured / hz - 1.0).abs() < 1e-4, "{hz} Hz measured {measured}");
            }
        }
    }

    #[test]
    fn every_shape_runs_at_the_set_rate() {
        for &shape in &[LfoShape::Triangle, LfoShape::Sawtooth, LfoShape::Square] {
            let out = render(4.0, SR, &mut lfo(shape, 3.0));
            // Square and saw start at or above 0, so count every rising crossing of the cycle.
            assert!((ups(&out) as f64 - 12.0).abs() <= 1.0, "{shape:?}: {}", ups(&out));
        }
    }

    #[test]
    fn tempo_synced_rate_is_what_renders() {
        let hz = synced_rate_hz(120.0, Division::Eighth);
        assert_eq!(hz, 4.0);
        let out = render(2.0, SR, &mut lfo(LfoShape::Sine, hz));
        let measured = pitch_by_zero_crossings(&out, SR).unwrap();
        assert!((measured - 4.0).abs() < 1e-3, "{measured}");
    }

    #[test]
    fn follows_a_rate_change_made_while_running() {
        let mut u = lfo(LfoShape::Sine, 2.0);
        u.set_rate(8.0, 2.0);
        let out = render(4.0, SR, &mut u);
        assert!((ups(&out[..idx(2.0)]) as f64 - 4.0).abs() <= 1.0);
        assert!((ups(&out[idx(2.1)..]) as f64 - 15.0).abs() <= 2.0); // 1.9 s × 8 Hz
    }

    #[test]
    fn sample_and_hold_holds_random_values_and_steps_once_per_cycle() {
        let out = render(2.0, SR, &mut lfo(LfoShape::SampleHold, 8.0));
        let changes = out.windows(2).filter(|w| w[0] != w[1]).count();
        assert!((changes as f64 - 16.0).abs() <= 2.0, "{changes}");
        let mut values: Vec<f32> = out.clone();
        values.sort_by(f32::total_cmp);
        values.dedup();
        assert!(values.len() > 10);
        assert!(peak(&out) <= 1.0);
        // Seeded: the same seed renders the same, another seed differs.
        assert_eq!(out, render(2.0, SR, &mut lfo(LfoShape::SampleHold, 8.0)));
        let mut other =
            Lfo::new(SR, LfoSettings { shape: LfoShape::SampleHold, rate_hz: 8.0, ..DEFAULTS }, 2);
        assert_ne!(out, render(2.0, SR, &mut other));
    }

    #[test]
    fn changing_shape_while_running_crossfades_without_a_step() {
        let mut u = lfo(LfoShape::Sine, 1.0);
        u.set_shape(LfoShape::Square, 0.6);
        u.set_shape(LfoShape::Sawtooth, 1.3);
        let out = render(2.0, SR, &mut u);
        assert!(max_step(&out[idx(0.58)..idx(0.595)]) < 0.03);
        // Across each swap: at most a 2-unit change spread over the 144-sample crossfade.
        assert!(max_step(&out[idx(0.595)..idx(0.61)]) < 0.03);
        assert!(max_step(&out[idx(1.295)..idx(1.31)]) < 0.03);
        // The new shape is playing after the fade: square starts at +1.
        assert_eq!(out[idx(0.61)], 1.0);
    }

    fn render_mod(u: &mut Lfo, seconds: f64) -> [Vec<f32>; 5] {
        let n = crate::render::frames(seconds, SR);
        let mut bufs: [Vec<f32>; 5] = std::array::from_fn(|_| vec![0.0; n]);
        let [raw, pitch, cutoff, amp, pw] = &mut bufs;
        let mut start = 0;
        while start < n {
            let end = (start + BLOCK).min(n);
            let mut o = ModOutputs {
                raw: &mut raw[start..end],
                pitch_cents: &mut pitch[start..end],
                cutoff_cents: &mut cutoff[start..end],
                amp_gain: &mut amp[start..end],
                pulse_width: &mut pw[start..end],
            };
            u.process_mod(&mut o, SampleTime(start as u64));
            start = end;
        }
        bufs
    }

    #[test]
    fn destination_helpers_match_the_ts_scales() {
        use LfoDestination::*;
        assert_eq!(destination_value(Pitch, 0.5, 1.0), 100.0);
        assert_eq!(destination_value(Cutoff, 1.0, -1.0), -4800.0);
        assert_eq!(destination_value(PulseWidth, 1.0, 1.0), 0.45);
        assert_eq!(destination_value(Amp, 1.0, 1.0), 1.0);
        assert_eq!(destination_value(Amp, 1.0, -1.0), 0.0);
        assert_eq!(destination_value(Amp, 0.5, -1.0), 0.5);
        assert_eq!(destination_value(Amp, 0.0, -1.0), 1.0);
    }

    #[test]
    fn pitch_vibrato_is_depth_times_200_cents_at_the_lfo_rate() {
        let mut u = Lfo::new(SR, LfoSettings { depth: 0.5, rate_hz: 5.0, ..DEFAULTS }, 1);
        let [raw, pitch, cutoff, amp, pw] = render_mod(&mut u, 1.0);
        // 5 Hz: peaks at t = 0.05 + k·0.2.
        assert!((pitch[idx(0.25)] - 100.0).abs() < 0.01);
        assert!((pitch[idx(0.15)] + 100.0).abs() < 0.01);
        for i in 0..raw.len() {
            assert!((pitch[i] - 100.0 * raw[i]).abs() < 1e-4);
            assert_eq!((cutoff[i], amp[i], pw[i]), (0.0, 1.0, 0.0));
        }
    }

    #[test]
    fn cutoff_sweeps_depth_times_4_octaves() {
        let mut u = Lfo::new(SR, LfoSettings { destination: LfoDestination::Cutoff, ..DEFAULTS }, 1);
        let [_, _, cutoff, _, _] = render_mod(&mut u, 0.6);
        assert!((cutoff[idx(0.125)] - 4800.0).abs() < 0.1); // open at the LFO peak
        assert!((cutoff[idx(0.375)] + 4800.0).abs() < 0.1); // closed at the trough
    }

    #[test]
    fn tremolo_swings_between_1_minus_depth_and_1() {
        for (depth, lo) in [(0.5, 0.5), (1.0, 0.0), (0.0, 1.0)] {
            let mut u = Lfo::new(SR, LfoSettings { depth, destination: LfoDestination::Amp, ..DEFAULTS }, 1);
            let [_, _, _, amp, _] = render_mod(&mut u, 0.6);
            assert!((amp[idx(0.125)] - 1.0).abs() < 1e-6);
            assert!((f64::from(amp[idx(0.375)]) - lo).abs() < 1e-6, "depth {depth}");
        }
    }

    #[test]
    fn pulse_width_moves_up_to_045_at_the_peak() {
        let mut u = Lfo::new(
            SR,
            LfoSettings { rate_hz: 1.0, destination: LfoDestination::PulseWidth, ..DEFAULTS },
            1,
        );
        let [_, _, _, _, pw] = render_mod(&mut u, 1.0);
        assert!((pw[idx(0.25)] - 0.45).abs() < 1e-6);
        assert!(pw[idx(0.5)].abs() < 1e-3);
    }

    #[test]
    fn depth_0_leaves_every_destination_untouched() {
        for destination in DESTINATIONS {
            let mut u = Lfo::new(SR, LfoSettings { depth: 0.0, destination, ..DEFAULTS }, 1);
            let [_, pitch, cutoff, amp, pw] = render_mod(&mut u, 0.5);
            assert!(pitch.iter().chain(&cutoff).chain(&pw).all(|&v| v == 0.0));
            assert!(amp.iter().all(|&v| v == 1.0));
        }
    }

    #[test]
    fn switching_destination_and_depth_while_playing_glides() {
        let mut u = Lfo::new(SR, LfoSettings { depth: 0.5, rate_hz: 3.0, ..DEFAULTS }, 1);
        u.set_destination(LfoDestination::Amp, 0.4);
        u.set_destination(LfoDestination::Cutoff, 0.8);
        u.set_destination(LfoDestination::Pitch, 1.1);
        u.set_depth(1.0, 1.3);
        let [_, pitch, cutoff, amp, _] = render_mod(&mut u, 1.5);
        // Each step is bounded by the LFO's own slope plus a glide of the full depth over the
        // smoothing time constant (an instant switch would jump by up to the full depth).
        let tau_samples = SMOOTH_S / 3.0 * SR;
        let natural = 2.0 * std::f64::consts::PI * 3.0 / SR;
        let bound = |scale: f64| scale * (natural + 1.0 / tau_samples) * 1.1;
        assert!(max_step(&pitch) < bound(200.0), "pitch {}", max_step(&pitch));
        assert!(max_step(&cutoff) < bound(4800.0), "cutoff {}", max_step(&cutoff));
        assert!(max_step(&amp) < bound(1.0), "amp {}", max_step(&amp));
        // And the routing landed where asked.
        assert!(cutoff[idx(1.45)].abs() < 1e-6);
        assert!((amp[idx(1.45)] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn free_running_vs_retrigger() {
        let start = |retrigger: bool| {
            let mut u = lfo(LfoShape::Sine, 1.0);
            if retrigger {
                u.restart(0.25); // what the engine does on note-on in retrigger mode
            }
            let out = render(0.6, SR, &mut u);
            200.0 * f64::from(out[idx(0.265)])
        };
        assert!(start(false) > 150.0); // 0.25 s into a 1 Hz cycle: the free LFO is at its peak
        assert!(start(true).abs() < 45.0); // just left phase 0
    }

    #[test]
    fn retrigger_mid_block_is_click_free() {
        let mut u = lfo(LfoShape::Sine, 1.0);
        u.restart(0.25);
        let out = render(0.6, SR, &mut u);
        // From +1 to 0 over a 3 ms crossfade.
        assert!(max_step(&out[idx(0.24)..idx(0.26)]) < 0.01);
    }

    #[test]
    fn reports_its_phase_through_rate_changes_and_restarts() {
        let mut u = lfo(LfoShape::Sine, 2.0);
        assert!((u.phase_at(0.125) - 0.25).abs() < 1e-6);
        u.set_rate(4.0, 0.5);
        assert!(u.phase_at(0.5).abs() < 1e-6);
        assert!((u.phase_at(0.625) - 0.5).abs() < 1e-6);
        u.restart(1.0);
        assert!((u.phase_at(1.0625) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn phase_at_matches_the_rendered_waveform() {
        let mut u = lfo(LfoShape::Triangle, 3.0);
        let out = render(1.0, SR, &mut u);
        for i in (0..out.len()).step_by(997) {
            let t = i as f64 / SR;
            assert!((f64::from(out[i]) - lfo_value(LfoShape::Triangle, u.phase_at(t))).abs() < 1e-5);
        }
    }
}
