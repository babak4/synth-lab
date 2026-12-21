//! Oscillators (plan R2.2; ports `voice/osc-slot.ts`, `osc-source.ts`, `worklets/pulse-osc.worklet.js`,
//! `voice/noise.ts` and `tuning.ts`, JS plan T1.2 and T1.3).
//!
//! - [`Oscillator`]: one band-limited waveform (wavetable saw, square and triangle, polyBLEP pulse,
//!   sine) driven by a per-sample frequency buffer in Hz.
//! - [`wavetable`]: the band-limited tables, one per partial count, as Web Audio's built-in waves.
//! - [`OscSlot`]: one oscillator position in a voice (A, B or sub). Applies its detune (cents),
//!   pulse width and modulation inputs, gates on start/stop times and crossfades waveform swaps
//!   over [`XFADE_S`], as the JS slot does.
//! - [`Noise`]: seeded white noise (mulberry32, the PRNG `effects/impulse.ts` uses).
//! - [`tuning`]: detune, octave and master-tune helpers.
//!
//! Phase and level follow Web Audio's `OscillatorNode`: at phase 0 every shape is at 0 (square
//! and pulse sit mid-edge) and rising, and Chromium peak-normalises the band-limited saw and
//! square, so they play at [`SAW_LEVEL`] and [`SQUARE_LEVEL`]. The pulse is the worklet's
//! flat-topped ±1.

mod blep;
mod noise;
mod oscillator;
mod slot;
pub mod tuning;
pub mod wavetable;

pub use blep::{poly_blamp, poly_blep};
pub use noise::{Mulberry32, Noise};
pub use oscillator::{OscShape, Oscillator, SAW_LEVEL, SQUARE_LEVEL};
pub use slot::{MAX_INSTANCES, OscSlot, SlotInputs, SlotKind, XFADE_S};

#[cfg(test)]
mod tests;
