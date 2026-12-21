//! Shared reverb convolvers (`reverb-hub.ts`, plan T1.6 / T6.2).
//!
//! Convolution is linear, so one convolver per size fed by every track's send sounds the same as a
//! convolver per track, at a fraction of the CPU. A convolver exists only while at least one send is
//! attached: [`ReverbHub::attach`] builds it (allocates: call it off the audio thread, or before
//! rendering); after the last [`ReverbHub::detach`] it keeps running for its tail (RT60 × 1.1 +
//! 0.5 s of processed audio) and then stops; [`ReverbHub::take_released`] hands the stopped
//! convolver back so it can be dropped off the audio thread.
//!
//! Per block: every track adds its post-fader send with [`ReverbHub::accumulate`], then
//! [`ReverbHub::process_stereo`] adds the wet signal of every size into the destination buffers.

use synth_core::params::ReverbSize;

use super::MAX_BLOCK;
use super::convolver::Convolver;
use super::impulse::{TAIL_FACTOR, size_index, spec};

/// Handle for one attached send. Not `Clone`: [`ReverbHub::detach`] consumes it, so a send can be
/// detached once only.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a port must be detached or the convolver is never released"]
pub struct ReverbPort {
    size: ReverbSize,
}

impl ReverbPort {
    pub fn size(&self) -> ReverbSize {
        self.size
    }
}

#[derive(Debug)]
struct Slot {
    conv: Option<Box<Convolver>>,
    refs: u32,
    /// Frames left before an unreferenced convolver stops; `None` while referenced.
    release_in: Option<usize>,
    /// Stopped and waiting for `take_released`.
    released: bool,
    bus_l: Vec<f32>,
    bus_r: Vec<f32>,
}

/// One convolver per reverb size, shared by every track; see the module docs.
#[derive(Debug)]
pub struct ReverbHub {
    sample_rate: f64,
    slots: [Slot; 3],
}

impl ReverbHub {
    pub fn new(sample_rate: f64) -> Self {
        let slot = || Slot {
            conv: None,
            refs: 0,
            release_in: None,
            released: false,
            bus_l: vec![0.0; MAX_BLOCK],
            bus_r: vec![0.0; MAX_BLOCK],
        };
        Self { sample_rate, slots: [slot(), slot(), slot()] }
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Number of convolvers currently running (CPU cost indicator).
    pub fn active_convolvers(&self) -> usize {
        self.slots.iter().filter(|s| s.conv.is_some() && !s.released).count()
    }

    /// The running convolver for `size`, if any.
    pub fn convolver(&self, size: ReverbSize) -> Option<&Convolver> {
        let s = &self.slots[size_index(size)];
        if s.released { None } else { s.conv.as_deref() }
    }

    /// Hands the hub a convolver built off the audio thread, so a later [`ReverbHub::attach`] of
    /// that size reuses it instead of allocating (plan R3.1). It waits stopped, costing no CPU,
    /// until a send attaches. Gives the convolver back when the slot already has one.
    pub fn install(&mut self, size: ReverbSize, conv: Box<Convolver>) -> Option<Box<Convolver>> {
        let s = &mut self.slots[size_index(size)];
        if s.conv.is_some() {
            return Some(conv);
        }
        s.conv = Some(conv);
        s.released = true;
        s.refs = 0;
        s.release_in = None;
        None
    }

    /// Attach a send of `size`, building its convolver if none is running (allocates then).
    pub fn attach(&mut self, size: ReverbSize) -> ReverbPort {
        let sr = self.sample_rate;
        let s = &mut self.slots[size_index(size)];
        if s.released {
            // Stopped but not yet collected: reuse it from silence.
            if let Some(c) = s.conv.as_mut() {
                c.reset();
            }
            s.released = false;
        }
        if s.conv.is_none() {
            s.conv = Some(Box::new(Convolver::for_size(size, sr)));
        }
        s.refs += 1;
        s.release_in = None;
        ReverbPort { size }
    }

    /// Detach a send (no allocation; safe on the audio thread). The convolver rings out its tail.
    #[allow(clippy::needless_pass_by_value)] // consuming the port makes a double detach impossible
    pub fn detach(&mut self, port: ReverbPort) {
        let tail = ((spec(port.size).rt60 * TAIL_FACTOR + 0.5) * self.sample_rate) as usize;
        let s = &mut self.slots[size_index(port.size)];
        s.refs = s.refs.saturating_sub(1);
        if s.refs == 0 {
            s.release_in = Some(tail);
        }
    }

    /// Add `gain[i] × (left[i], right[i])` to the send bus of `port`'s size for this block.
    pub fn accumulate(&mut self, port: &ReverbPort, left: &[f32], right: &[f32], gain: &[f32]) {
        let s = &mut self.slots[size_index(port.size)];
        let n = left.len();
        for (((b, x), g), (br, xr)) in
            s.bus_l[..n].iter_mut().zip(left).zip(gain).zip(s.bus_r[..n].iter_mut().zip(right))
        {
            *b += x * g;
            *br += xr * g;
        }
    }

    /// Run every live convolver on this block's sends and ADD the wet signal into `left/right`.
    /// Must be called once per block after all tracks have accumulated; `left.len() <= MAX_BLOCK`.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len();
        assert!(n <= MAX_BLOCK, "block longer than MAX_BLOCK");
        for s in &mut self.slots {
            let Some(conv) = s.conv.as_mut() else { continue };
            if s.released {
                continue;
            }
            conv.process_add(&s.bus_l[..n], &s.bus_r[..n], left, right);
            s.bus_l[..n].fill(0.0);
            s.bus_r[..n].fill(0.0);
            if let Some(left_frames) = s.release_in {
                if left_frames <= n {
                    s.release_in = None;
                    s.released = true;
                } else {
                    s.release_in = Some(left_frames - n);
                }
            }
        }
    }

    /// Hand back one stopped convolver so the caller can drop it off the audio thread.
    pub fn take_released(&mut self) -> Option<Box<Convolver>> {
        self.slots.iter_mut().find(|s| s.released).and_then(|s| {
            s.released = false;
            s.conv.take()
        })
    }

    /// Drop every convolver (the hub's `dispose`). Allocator work: not for the audio thread.
    pub fn clear(&mut self) {
        for s in &mut self.slots {
            s.conv = None;
            s.refs = 0;
            s.release_in = None;
            s.released = false;
            s.bus_l.fill(0.0);
            s.bus_r.fill(0.0);
        }
    }
}
