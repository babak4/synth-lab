//! Multi-track mixer (ports `src/audio/track-mixer.ts`, plan T5.1): one channel strip per track slot.
//! Volume, mute and solo resolve to one linear gain per track with the rules of
//! `synth_core::mixing` (mute beats solo, -60 dB and below is silence). The gain moves to its target
//! like the JS `setTargetAtTime(gain, t, RAMP_MS / 3)`, so changes never click. The reverb send is
//! post-fader, so a muted track also stops feeding the reverb.
//!
//! The mixer does not know what a track is: each block it asks a [`TrackSource`] to render every
//! present slot into its own scratch buffer (the per-track engine plugs in there), applies the gains,
//! sums to the stereo out and fills one post-fader send buffer per track for a reverb hub.

use synth_core::contracts::engine::smoothing::RAMP_MS;
use synth_core::contracts::{MAX_TRACKS, SampleTime};
use synth_core::mixing::{ChannelState, fader_gain};

/// Something that renders a track's stereo output. `left` and `right` arrive zeroed; the source writes
/// (or adds) the track's signal. `start` is the frame of `left[0]`.
pub trait TrackSource {
    fn render(&mut self, track: usize, left: &mut [f32], right: &mut [f32], start: SampleTime);
}

/// A one-pole approach to a target, as Web Audio's `setTargetAtTime`.
#[derive(Debug, Clone, Copy, Default)]
struct Smoothed {
    value: f32,
    target: f32,
}

impl Smoothed {
    #[inline]
    fn next(&mut self, coef: f32) -> f32 {
        let v = self.value;
        self.value += (self.target - self.value) * coef;
        if (self.target - self.value).abs() < 1e-7 {
            self.value = self.target;
        }
        v
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    present: bool,
    state: ChannelState,
    gain: Smoothed,
    send: Smoothed,
    send_level: f32,
}

/// Eight channel strips summed to stereo, with post-fader reverb sends. Allocates only in `new`.
#[derive(Debug, Clone)]
pub struct Mixer {
    channels: [Channel; MAX_TRACKS],
    coef: f32,
    max_block: usize,
    /// Per-track post-fader send, `[track][frame]`, valid after `process` for its block length.
    send_l: Vec<Vec<f32>>,
    send_r: Vec<Vec<f32>>,
    scratch_l: Vec<f32>,
    scratch_r: Vec<f32>,
    block_len: usize,
}

impl Mixer {
    /// `max_block` is the longest block `process` will be given.
    pub fn new(sample_rate: f64, max_block: usize) -> Self {
        let tau = RAMP_MS / 3.0 / 1000.0;
        Mixer {
            channels: [Channel::default(); MAX_TRACKS],
            coef: (1.0 - (-1.0 / (tau * sample_rate)).exp()) as f32,
            max_block,
            send_l: vec![vec![0.0; max_block]; MAX_TRACKS],
            send_r: vec![vec![0.0; max_block]; MAX_TRACKS],
            scratch_l: vec![0.0; max_block],
            scratch_r: vec![0.0; max_block],
            block_len: 0,
        }
    }

    /// Put a track on slot `track` at 0 dB, unmuted, no send. Returns `false` if the slot is out of
    /// range or taken (the JS mixer refuses the same track twice).
    pub fn add_track(&mut self, track: usize) -> bool {
        match self.channels.get_mut(track) {
            Some(ch) if !ch.present => {
                *ch = Channel { present: true, ..Channel::default() };
                self.apply();
                // A new track starts at its gain rather than fading in.
                let ch = &mut self.channels[track];
                ch.gain.value = ch.gain.target;
                true
            }
            _ => false,
        }
    }

    /// Take a track off the mixer; it stops rendering at once. A solo that leaves with it releases
    /// the others (ramped).
    pub fn remove_track(&mut self, track: usize) {
        if let Some(ch) = self.channels.get_mut(track) {
            *ch = Channel::default();
            self.apply();
        }
    }

    pub fn has(&self, track: usize) -> bool {
        self.channels.get(track).is_some_and(|c| c.present)
    }

    pub fn set_volume_db(&mut self, track: usize, db: f64) {
        self.change(track, |s| s.volume_db = db);
    }

    pub fn set_mute(&mut self, track: usize, mute: bool) {
        self.change(track, |s| s.mute = mute);
    }

    pub fn set_solo(&mut self, track: usize, solo: bool) {
        self.change(track, |s| s.solo = solo);
    }

    /// Reverb send level (linear, 0 to 1), applied after the fader.
    pub fn set_send(&mut self, track: usize, level: f32) {
        if let Some(ch) = self.channels.get_mut(track).filter(|c| c.present) {
            ch.send_level = level.max(0.0);
            ch.send.target = ch.gain.target * ch.send_level;
        }
    }

    /// The resolved gain the track is moving to.
    pub fn target_gain(&self, track: usize) -> f32 {
        self.channels.get(track).map_or(0.0, |c| c.gain.target)
    }

    /// The track's gain right now (mid-ramp values included).
    pub fn gain(&self, track: usize) -> f32 {
        self.channels.get(track).map_or(0.0, |c| c.gain.value)
    }

    /// The post-fader send of `track` for the last processed block, `(left, right)`.
    pub fn send(&self, track: usize) -> (&[f32], &[f32]) {
        (&self.send_l[track][..self.block_len], &self.send_r[track][..self.block_len])
    }

    fn change(&mut self, track: usize, f: impl FnOnce(&mut ChannelState)) {
        if let Some(ch) = self.channels.get_mut(track).filter(|c| c.present) {
            f(&mut ch.state);
            self.apply();
        }
    }

    /// Resolve gains (same rules as `mixing::resolve_gains`, without allocating).
    fn apply(&mut self) {
        let any_solo = self.channels.iter().any(|c| c.present && c.state.solo);
        for ch in self.channels.iter_mut().filter(|c| c.present) {
            let s = ch.state;
            let g = if s.mute || (any_solo && !s.solo) { 0.0 } else { fader_gain(s.volume_db) as f32 };
            ch.gain.target = g;
            ch.send.target = g * ch.send_level;
        }
    }

    /// Render every present track through `source`, apply gains, and write the stereo sum into `left`
    /// and `right` (overwritten). Blocks longer than `max_block` are truncated to it.
    pub fn process(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        start: SampleTime,
        source: &mut impl TrackSource,
    ) {
        let n = left.len().min(right.len()).min(self.max_block);
        debug_assert_eq!(n, left.len(), "mixer block longer than max_block");
        let (left, right) = (&mut left[..n], &mut right[..n]);
        left.fill(0.0);
        right.fill(0.0);
        self.block_len = n;
        let coef = self.coef;
        for t in 0..MAX_TRACKS {
            let (sl, sr) = (&mut self.send_l[t][..n], &mut self.send_r[t][..n]);
            sl.fill(0.0);
            sr.fill(0.0);
            if !self.channels[t].present {
                continue;
            }
            let (xl, xr) = (&mut self.scratch_l[..n], &mut self.scratch_r[..n]);
            xl.fill(0.0);
            xr.fill(0.0);
            source.render(t, xl, xr, start);
            let ch = &mut self.channels[t];
            for i in 0..n {
                let g = ch.gain.next(coef);
                let s = ch.send.next(coef);
                left[i] += xl[i] * g;
                right[i] += xr[i] * g;
                sl[i] = xl[i] * s;
                sr[i] = xr[i] * s;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{max_step, peak, tone_amplitude};
    use synth_core::mixing::resolve_gains;

    const SR: f64 = 48_000.0;
    const BLOCK: usize = 128;

    /// Track `t` plays a sine at `200 * (t + 1)` Hz, amplitude 0.25, identical in both channels.
    struct Sines;
    impl TrackSource for Sines {
        fn render(&mut self, track: usize, left: &mut [f32], right: &mut [f32], start: SampleTime) {
            let hz = 200.0 * (track + 1) as f64;
            for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                let t = (start.0 + i as u64) as f64 / SR;
                let v = (0.25 * (std::f64::consts::TAU * hz * t).sin()) as f32;
                *l = v;
                *r = v;
            }
        }
    }

    fn run(m: &mut Mixer, from: usize, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        let mut r = vec![0.0; frames];
        for (i, (bl, br)) in out.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
            m.process(bl, br, SampleTime((from + i * BLOCK) as u64), &mut Sines);
        }
        assert_eq!(out, r);
        out
    }

    fn amp(x: &[f32], track: usize) -> f64 {
        tone_amplitude(x, SR, 200.0 * (track + 1) as f64)
    }

    #[test]
    fn sums_the_tracks_mute_removes_one_solo_leaves_only_the_soloed() {
        let mut m = Mixer::new(SR, BLOCK);
        assert!(m.add_track(0) && m.add_track(1));
        let all = run(&mut m, 0, 4800);
        assert!((amp(&all, 0) - 0.25).abs() < 1e-3 && (amp(&all, 1) - 0.25).abs() < 1e-3);

        m.set_mute(0, true);
        let _ = run(&mut m, 4800, 4800); // let the ramp settle
        let muted = run(&mut m, 9600, 4800);
        assert!(amp(&muted, 0) < 1e-4 && (amp(&muted, 1) - 0.25).abs() < 1e-3);

        m.set_mute(0, false);
        m.set_solo(0, true);
        let _ = run(&mut m, 14_400, 4800);
        let solo = run(&mut m, 19_200, 4800);
        assert!((amp(&solo, 0) - 0.25).abs() < 1e-3 && amp(&solo, 1) < 1e-4);
    }

    #[test]
    fn fader_minus_6_db_is_about_half_and_minus_60_is_silent() {
        let mut m = Mixer::new(SR, BLOCK);
        m.add_track(0);
        m.add_track(1);
        m.set_volume_db(0, -6.0);
        m.set_volume_db(1, -60.0);
        let _ = run(&mut m, 0, 4800);
        let out = run(&mut m, 4800, 4800);
        assert!((amp(&out, 0) / 0.25 - 0.501).abs() < 2e-3);
        assert!(amp(&out, 1) < 1e-6);
    }

    #[test]
    fn gain_ramps_over_about_15_ms_without_a_step() {
        let mut m = Mixer::new(SR, BLOCK);
        m.add_track(0);
        let _ = run(&mut m, 0, 1280);
        m.set_mute(0, true);
        let out = run(&mut m, 1280, 4800);
        // No jump bigger than the sine's own per-sample step.
        let sine_step = 0.25 * std::f64::consts::TAU * 200.0 / SR;
        assert!(max_step(&out) <= sine_step * 1.01, "{}", max_step(&out));
        // Most of the way down at 15 ms (three time constants: 95%), silent by 40 ms.
        let g15 = peak(&out[600..760]);
        assert!(g15 < 0.25 * 0.08 && g15 > 0.25 * 0.02, "{g15}");
        assert!(peak(&out[1920..]) < 1e-4);
        assert_eq!(m.gain(0), 0.0);
    }

    #[test]
    fn removing_a_soloed_track_releases_the_others() {
        let mut m = Mixer::new(SR, BLOCK);
        m.add_track(0);
        m.add_track(1);
        m.set_solo(0, true);
        assert_eq!(m.target_gain(1), 0.0);
        m.remove_track(0);
        assert!(!m.has(0));
        assert_eq!(m.target_gain(1), 1.0);
        let _ = run(&mut m, 0, 4800);
        let out = run(&mut m, 4800, 4800);
        assert!(amp(&out, 0) < 1e-6 && (amp(&out, 1) - 0.25).abs() < 1e-3);
    }

    #[test]
    fn refuses_a_taken_slot_or_one_out_of_range() {
        let mut m = Mixer::new(SR, BLOCK);
        assert!(m.add_track(3));
        assert!(!m.add_track(3));
        assert!(!m.add_track(MAX_TRACKS));
    }

    #[test]
    fn gains_follow_the_core_rules_including_mute_beats_solo() {
        let mut m = Mixer::new(SR, BLOCK);
        let states = [(0.0, true, true), (-6.0, false, true), (0.0, false, false), (-60.0, false, true)];
        for (t, &(db, mute, solo)) in states.iter().enumerate() {
            m.add_track(t);
            m.set_volume_db(t, db);
            m.set_mute(t, mute);
            m.set_solo(t, solo);
        }
        let expected =
            resolve_gains(&states.map(|(volume_db, mute, solo)| ChannelState { volume_db, mute, solo }));
        for (t, g) in expected.iter().enumerate() {
            assert!((f64::from(m.target_gain(t)) - g).abs() < 1e-6);
        }
    }

    #[test]
    fn send_is_post_fader_and_follows_mute() {
        let mut m = Mixer::new(SR, BLOCK);
        m.add_track(0);
        m.set_send(0, 0.5);
        m.set_volume_db(0, -6.0);
        let _ = run(&mut m, 0, 4800);
        let mut l = [0.0; BLOCK];
        let mut r = [0.0; BLOCK];
        m.process(&mut l, &mut r, SampleTime(4800), &mut Sines);
        let (sl, _) = m.send(0);
        let ratio = peak(sl) / peak(&l);
        assert!((ratio - 0.5).abs() < 0.01, "{ratio}");
        m.set_mute(0, true);
        let _ = run(&mut m, 4928, 4800);
        m.process(&mut l, &mut r, SampleTime(9728), &mut Sines);
        assert!(peak(m.send(0).0) < 1e-6);
    }
}
