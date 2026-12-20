//! Delay (`delay.ts` + `worklets/delay.worklet.js`): a stereo feedback delay with ping-pong, a
//! direct port of the worklet. Echo n lands exactly n × delay time after the input (no render
//! quantum in the loop, so tempo-synced repeats stay on the grid).
//!
//! Normal mode: L and R are independent lines fed back on themselves. Ping-pong: input enters on
//! the left only; L feeds R and R feeds L. `pingpong` morphs 0→1 (click-free); `send` gates new
//! input (0 lets the loop drain). Feedback is clamped to 0.9, so the loop gain never reaches unity.

use super::{Glide, RAMP_TC};

pub const MAX_FEEDBACK: f64 = 0.9;
pub const MAX_DELAY_S: f64 = 5.0;
const MIN_DELAY_S: f64 = 0.001;

/// The wet-only stereo delay processor (the worklet).
#[derive(Debug, Clone)]
pub struct StereoDelay {
    sample_rate: f64,
    size: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    w: usize,
    // Targets (the worklet's k-rate parameters).
    t_delay: f64,
    t_fb: f64,
    t_pp: f64,
    t_send: f64,
    // Smoothed values; delay is in samples.
    delay: f64,
    fb: f64,
    pp: f64,
    send: f64,
    init: bool,
    quiet: usize,
    a_delay: f64,
    a_fast: f64,
}

impl StereoDelay {
    /// Allocates `max_seconds` of line per channel.
    pub fn new(sample_rate: f64, max_seconds: f64) -> Self {
        let size = (max_seconds * sample_rate).ceil() as usize + 4;
        Self {
            sample_rate,
            size,
            buf_l: vec![0.0; size],
            buf_r: vec![0.0; size],
            w: 0,
            t_delay: 0.3,
            t_fb: 0.4,
            t_pp: 0.0,
            t_send: 1.0,
            delay: 0.0,
            fb: 0.0,
            pp: 0.0,
            send: 0.0,
            init: false,
            quiet: 0,
            // One-pole coefficients: ~50 ms for delay time (tape-style slide), ~10 ms for the rest.
            a_delay: 1.0 - (-1.0 / (0.05 * sample_rate)).exp(),
            a_fast: 1.0 - (-1.0 / (0.01 * sample_rate)).exp(),
        }
    }

    pub fn set_delay_time(&mut self, seconds: f64) {
        self.t_delay = seconds;
    }
    pub fn set_feedback(&mut self, feedback: f64) {
        self.t_fb = feedback;
    }
    pub fn set_pingpong(&mut self, amount: f64) {
        self.t_pp = amount;
    }
    pub fn set_send(&mut self, send: f64) {
        self.t_send = send;
    }

    #[inline]
    fn read(&self, buf: &[f32], delay: f64) -> f64 {
        let mut r = self.w as f64 - delay;
        if r < 0.0 {
            r += self.size as f64;
        }
        let i0 = r.floor();
        let frac = r - i0;
        let i0 = i0 as usize;
        let a = f64::from(buf[i0 % self.size]);
        let b = f64::from(buf[(i0 + 1) % self.size]);
        a + (b - a) * frac
    }

    /// Reads `in_*`, writes the wet signal to `out_*`.
    pub fn process(&mut self, in_l: &[f32], in_r: &[f32], out_l: &mut [f32], out_r: &mut [f32]) {
        let t_delay = self.t_delay.clamp(MIN_DELAY_S, MAX_DELAY_S) * self.sample_rate;
        let t_fb = self.t_fb.clamp(0.0, MAX_FEEDBACK);
        let (t_pp, t_send) = (self.t_pp, self.t_send);
        if !self.init {
            self.delay = t_delay;
            self.fb = t_fb;
            self.pp = t_pp;
            self.send = t_send;
            self.init = true;
        }
        // Idle: nothing sent and the whole line has been silent for a full lap.
        if t_send == 0.0 && self.send < 1e-4 && self.quiet > self.size {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return;
        }
        for i in 0..out_l.len() {
            self.delay += (t_delay - self.delay) * self.a_delay;
            self.fb += (t_fb - self.fb) * self.a_fast;
            self.pp += (t_pp - self.pp) * self.a_fast;
            self.send += (t_send - self.send) * self.a_fast;

            let d = self.delay.max(1.0);
            let y_l = self.read(&self.buf_l, d);
            let y_r = self.read(&self.buf_r, d);
            let l = f64::from(in_l[i]);
            let r = f64::from(in_r[i]);
            let mono = f64::midpoint(l, r);
            let pp = self.pp;
            let send_l = self.send * (l * (1.0 - pp) + mono * pp);
            let send_r = self.send * (r * (1.0 - pp));
            let fb_l = self.fb * (y_l * (1.0 - pp) + y_r * pp);
            let fb_r = self.fb * (y_r * (1.0 - pp) + y_l * pp);
            let wl = send_l + fb_l;
            let wr = send_r + fb_r;
            self.quiet = if wl.abs() + wr.abs() < 1e-7 { self.quiet + 1 } else { 0 };
            self.buf_l[self.w] = wl as f32;
            self.buf_r[self.w] = wr as f32;
            out_l[i] = y_l as f32;
            out_r[i] = y_r as f32;
            self.w = (self.w + 1) % self.size;
        }
    }
}

/// The delay effect: dry path at unity plus the processor's wet output at `mix` (when on).
#[derive(Debug, Clone)]
pub struct Delay {
    sample_rate: f64,
    node: StereoDelay,
    wet: Glide,
    wet_l: Vec<f32>,
    wet_r: Vec<f32>,
    on: bool,
    mix: f64,
}

impl Delay {
    /// `max_block` is the largest block `process_stereo` will be given.
    pub fn new(sample_rate: f64, max_block: usize) -> Self {
        let mut node = StereoDelay::new(sample_rate, MAX_DELAY_S);
        node.set_send(0.0);
        Self {
            sample_rate,
            node,
            wet: Glide::new(0.0),
            wet_l: vec![0.0; max_block],
            wet_r: vec![0.0; max_block],
            on: false,
            mix: 0.3,
        }
    }

    /// Delay time in seconds (clamped to 1 ms … 5 s); the processor glides to it.
    pub fn set_time(&mut self, seconds: f64) {
        self.node.set_delay_time(seconds.clamp(MIN_DELAY_S, MAX_DELAY_S));
    }

    /// Feedback fraction, clamped to [0, 0.9].
    pub fn set_feedback(&mut self, feedback: f64) {
        self.node.set_feedback(feedback.clamp(0.0, MAX_FEEDBACK));
    }

    pub fn set_pingpong(&mut self, on: bool) {
        self.node.set_pingpong(if on { 1.0 } else { 0.0 });
    }

    pub fn set_on(&mut self, on: bool, immediate: bool) {
        self.on = on;
        // Closing the send lets the lines drain; the wet fade hides the cut.
        self.node.set_send(if on { 1.0 } else { 0.0 });
        self.update_wet(immediate);
    }

    pub fn set_mix(&mut self, mix: f64, immediate: bool) {
        self.mix = mix;
        self.update_wet(immediate);
    }

    fn update_wet(&mut self, immediate: bool) {
        self.wet.set(if self.on { self.mix } else { 0.0 }, RAMP_TC, self.sample_rate, immediate);
    }

    /// In place; `left.len()` must not exceed the constructor's `max_block`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        let (wl, wr) = (&mut self.wet_l[..n], &mut self.wet_r[..n]);
        self.node.process(left, right, wl, wr);
        if self.wet.settled_at(0.0) {
            return;
        }
        for i in 0..n {
            let g = self.wet.next();
            left[i] += (f64::from(wl[i]) * g) as f32;
            right[i] += (f64::from(wr[i]) * g) as f32;
        }
    }
}
