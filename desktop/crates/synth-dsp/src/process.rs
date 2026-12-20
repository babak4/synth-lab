//! Block processing traits (plan R2.1). Every DSP unit renders a block at a time into a caller's
//! buffer; nothing in `process` may allocate, lock, log or do I/O.

use synth_core::contracts::SampleTime;

/// Render quantum used by the offline harness and the tests. The real-time host may use any block
/// size; units must not assume this one.
pub const BLOCK: usize = 128;

/// A mono source or effect that renders into `out`. `start` is the frame of `out[0]`.
pub trait Process {
    fn process(&mut self, out: &mut [f32], start: SampleTime);
}

/// A stereo source or effect.
pub trait ProcessStereo {
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], start: SampleTime);
}

impl<F: FnMut(&mut [f32], SampleTime)> Process for F {
    fn process(&mut self, out: &mut [f32], start: SampleTime) {
        self(out, start);
    }
}
