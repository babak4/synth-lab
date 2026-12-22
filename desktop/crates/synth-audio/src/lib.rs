//! Real-time audio host for Synth Lab: opens the device with cpal, runs the engine on the audio
//! thread and bridges it to the UI with lock-free queues (plan 3.3, R3.1).
//!
//! - [`graph::AudioGraph`]: the audio thread. Drains [`message::Message`]s, renders every track's
//!   engine, the shared reverb and the master chain, and publishes clock, meter, voice states and
//!   scope samples ([`shared::Shared`] atomics, a seqlock and a ring buffer). Never allocates.
//! - [`bridge::Controller`]: the UI side. Sends commands, mirrors them for replay after a device
//!   change, and drops what the audio thread hands back. [`bridge::RealEngine`] and
//!   [`bridge::RealTrackMixer`] implement the `SynthEngine` and `TrackMixer` contracts on it.
//! - [`host::Host`]: the `AudioHost` on a cpal output stream, with device loss and reconnect.
//! - [`bench`]: the live benchmark (plan R3.2).

pub mod bench;
pub mod bridge;
pub mod graph;
pub mod host;
pub mod message;
pub mod shared;
pub mod transport;
pub mod view;

pub use bridge::{Controller, RealEngine, RealTrackMixer};
pub use graph::AudioGraph;
pub use host::Host;
pub use transport::{Feeder, SeqTransport};
