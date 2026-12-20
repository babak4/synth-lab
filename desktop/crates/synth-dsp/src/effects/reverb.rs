//! Reverb send (`reverb.ts`): a per-track send into the shared [`ReverbHub`]. The dry path is
//! always unity (the send leaves the track's signal untouched); the send gain glides to `mix` when
//! on and to 0 when off. Size changes crossfade between two ports (50 ms). When the reverb goes
//! off, the port is detached 250 ms later (after the fade), so an unused reverb costs nothing.

use synth_core::params::ReverbSize;

use super::reverb_hub::{ReverbHub, ReverbPort};
use super::{Glide, MAX_BLOCK, RAMP_TC};

const SIZE_FADE_TC: f64 = 0.05 / 3.0;
/// Delay before an off port is detached (long enough for its fade).
const DETACH_AFTER_S: f64 = 0.25;
/// Delay before a port replaced by a size change is detached.
const SIZE_DETACH_AFTER_S: f64 = 0.4;

#[derive(Debug)]
struct Port {
    port: ReverbPort,
    gain: Glide,
}

/// One track's reverb send; see the module docs.
#[derive(Debug)]
pub struct ReverbSend {
    sample_rate: f64,
    on: bool,
    mix: f64,
    size: ReverbSize,
    send: Glide,
    active: Option<Port>,
    fading: Option<Port>,
    /// Frames until `active` is detached after switching off.
    off_in: Option<usize>,
    /// Frames until `fading` is detached after a size change.
    fade_in: Option<usize>,
    send_buf: Vec<f32>,
    gain_buf: Vec<f32>,
}

impl ReverbSend {
    pub fn new(sample_rate: f64, size: ReverbSize) -> Self {
        Self {
            sample_rate,
            on: false,
            mix: 0.25,
            size,
            send: Glide::new(0.0),
            active: None,
            fading: None,
            off_in: None,
            fade_in: None,
            send_buf: vec![0.0; MAX_BLOCK],
            gain_buf: vec![0.0; MAX_BLOCK],
        }
    }

    /// True while this send is attached to a convolver.
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn size(&self) -> ReverbSize {
        self.size
    }

    fn frames(&self, seconds: f64) -> usize {
        (seconds * self.sample_rate).round() as usize
    }

    /// Apply on / size / mix. May attach a port, which builds a convolver if the hub has none
    /// running for the size (allocates).
    pub fn set(&mut self, hub: &mut ReverbHub, on: bool, size: ReverbSize, mix: f64, immediate: bool) {
        let was_on = self.on;
        self.on = on;
        self.mix = mix;
        if size != self.size {
            self.size = size;
            if self.on && self.active.is_some() {
                self.change_size(hub, size);
            }
        }
        if self.on {
            self.off_in = None;
            if self.active.is_none() {
                self.active = Some(Port { port: hub.attach(self.size), gain: Glide::new(1.0) });
            }
        } else if was_on && self.active.is_some() {
            self.off_in = Some(self.frames(DETACH_AFTER_S));
        }
        self.send.set(if self.on { self.mix } else { 0.0 }, RAMP_TC, self.sample_rate, immediate);
    }

    fn change_size(&mut self, hub: &mut ReverbHub, size: ReverbSize) {
        if let Some(old) = self.fading.take() {
            hub.detach(old.port); // an earlier fade-out that has not finished
        }
        let mut old = self.active.take().expect("change_size needs an active port");
        old.gain.set(0.0, SIZE_FADE_TC, self.sample_rate, false);
        self.fading = Some(old);
        let mut gain = Glide::new(0.0);
        gain.set(1.0, SIZE_FADE_TC, self.sample_rate, false);
        self.active = Some(Port { port: hub.attach(size), gain });
        self.fade_in = Some(self.frames(SIZE_DETACH_AFTER_S));
    }

    /// Detach every port now (the effect's `dispose`).
    pub fn detach_all(&mut self, hub: &mut ReverbHub) {
        for p in [self.active.take(), self.fading.take()].into_iter().flatten() {
            hub.detach(p.port);
        }
        self.off_in = None;
        self.fade_in = None;
    }

    /// Add this block's send (taken from `left/right`, which are not modified) to the hub.
    /// Allocation-free; `left.len() <= MAX_BLOCK`.
    pub fn process(&mut self, hub: &mut ReverbHub, left: &[f32], right: &[f32]) {
        let n = left.len();
        let silent = self.send.settled_at(0.0);
        for v in &mut self.send_buf[..n] {
            *v = self.send.next() as f32;
        }
        if !silent {
            for p in [&mut self.active, &mut self.fading].into_iter().flatten() {
                for (g, s) in self.gain_buf[..n].iter_mut().zip(&self.send_buf[..n]) {
                    *g = s * p.gain.next() as f32;
                }
                hub.accumulate(&p.port, left, right, &self.gain_buf[..n]);
            }
        } else {
            for p in [&mut self.active, &mut self.fading].into_iter().flatten() {
                for _ in 0..n {
                    p.gain.next();
                }
            }
        }
        if let Some(f) = self.fade_in {
            if f <= n {
                self.fade_in = None;
                if let Some(old) = self.fading.take() {
                    hub.detach(old.port);
                }
            } else {
                self.fade_in = Some(f - n);
            }
        }
        if let Some(f) = self.off_in {
            if f <= n {
                self.off_in = None;
                if !self.on {
                    self.detach_all(hub);
                }
            } else {
                self.off_in = Some(f - n);
            }
        }
    }
}
