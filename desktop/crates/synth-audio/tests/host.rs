//! The cpal host's lifecycle on whatever machine runs the tests. A build machine may have no audio
//! device: then `start` must fail with an error, not a panic, and the host must stay usable.

use std::sync::{Arc, Mutex};

use synth_audio::{Controller, Host};
use synth_core::contracts::{AudioHost, AudioHostState};

#[test]
fn start_stop_and_drop_never_panic_with_or_without_a_device() {
    let controller = Controller::new();
    let mut host = Host::new(Arc::clone(&controller));
    assert_eq!(host.state(), AudioHostState::Uninitialised);
    assert_eq!(host.sample_rate(), 48_000.0);
    assert_eq!(host.current_time().0, 0.0);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    host.on_state_change(Box::new(move |s| log.lock().unwrap().push(s)));

    match host.start() {
        Ok(()) => {
            assert_eq!(host.state(), AudioHostState::Running);
            assert!(controller.is_connected());
            host.stop().unwrap();
            assert_eq!(host.state(), AudioHostState::Suspended);
            host.start().unwrap();
            assert_eq!(
                *seen.lock().unwrap(),
                [AudioHostState::Running, AudioHostState::Suspended, AudioHostState::Running]
            );
        }
        Err(e) => {
            eprintln!("no audio device here: {e}");
            assert_ne!(host.state(), AudioHostState::Running);
            assert!(!controller.is_connected());
            host.stop().unwrap();
            host.set_master_volume_db(-6.0);
            assert_eq!(host.meter().peak, 0.0);
        }
    }
    drop(host);
    assert!(!controller.is_connected(), "dropping the host closes the device");
}
