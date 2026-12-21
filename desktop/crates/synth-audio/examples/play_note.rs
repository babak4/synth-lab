//! Plays a note on the default output through the real host (plan R3.1 acceptance: "plays a note
//! from a test binary"). `cargo run -p synth-audio --example play_note`.
//!
//! With `--features alloc-check`, debug builds abort if the audio callback allocates.

use std::time::Duration;

use synth_audio::{Controller, Host, RealEngine};
use synth_core::contracts::{AudioHost, Patch, SynthEngine};

#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let controller = Controller::new();
    let mut host = Host::new(controller.clone());
    host.on_state_change(Box::new(|s| eprintln!("audio: {s:?}")));
    host.start()?;
    eprintln!("device open at {} Hz", host.sample_rate());
    let mut engine = RealEngine::new(&controller, Patch::default()).expect("a free track slot");
    for pitch in [57u8, 61, 64, 69] {
        engine.note_on(pitch, 100, None);
        std::thread::sleep(Duration::from_millis(400));
        engine.note_off(pitch, None);
    }
    std::thread::sleep(Duration::from_millis(800));
    if let Some(s) = controller.callback_stats() {
        eprintln!(
            "{} callbacks, load p50 {:.0}% p99 {:.0}% max {:.0}%, {} over the deadline, {} xruns",
            s.callbacks,
            s.p50 * 100.0,
            s.p99 * 100.0,
            s.max * 100.0,
            s.overruns,
            s.xruns
        );
    }
    host.stop()?;
    Ok(())
}
