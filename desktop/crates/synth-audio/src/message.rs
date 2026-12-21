//! What crosses the queues between the UI side and the audio thread (plan 3.3).
//!
//! [`Message`] goes to the audio thread; [`Garbage`] comes back. Everything boxed is built on the UI
//! side and dropped there, so the callback never allocates or frees.

use synth_core::contracts::{EngineCommand, SampleTime, TrackSlot};
use synth_core::params::PatchParams;
use synth_dsp::engine::Engine;
use synth_dsp::sequencer::SeqEvent;

/// One instruction for the audio thread.
#[derive(Debug)]
pub enum Message {
    /// A contract command, applied at its frame by the track's engine.
    Command(EngineCommand),
    /// A fresh engine for a slot, built on the UI thread. Sent just before `AddTrack`, so a reused
    /// slot never carries the previous track's voices or reverb send.
    InstallEngine { track: TrackSlot, engine: Box<Engine> },
    /// A sequencer event, made by `SequencerFeed::pump` on the control side.
    Seq(SeqEvent),
    /// Stop, seek or plan swap: drop pending sequencer events and release the notes it started.
    SeqSilence { at: SampleTime },
}

/// Something the audio thread is done with, to be dropped on the UI thread.
#[derive(Debug)]
pub enum Garbage {
    Patch(Box<PatchParams>),
    Engine(Box<Engine>),
}
