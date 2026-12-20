//! The behavioural contract every `SynthEngine` must satisfy (ports `src/core/engine-contract.ts`),
//! run here against `MockEngine`. The real engine (R2.7) runs the same functions.

use std::sync::{Arc, Mutex};

use synth_core::contracts::{
    AudioHost, AudioHostState, CommandKind, EngineCommand, Patch, SampleTime, Seconds, SynthEngine,
    TrackMixer, TrackSlot,
};
use synth_core::mock::{MockAudioHost, MockCall, MockEngine};
use synth_core::params::{ParamId, ParamValue, PatchParams, Waveform};

fn round_trips_params(e: &mut dyn SynthEngine) {
    e.set_param(ParamId::FilterCutoff, ParamValue::Number(1234.0), None).unwrap();
    e.set_param(ParamId::OscAWaveform, ParamValue::Enum("square"), None).unwrap();
    e.set_param(ParamId::LfoSync, ParamValue::Bool(true), None).unwrap();
    let p = e.patch().params;
    assert_eq!(p.filter_cutoff, 1234.0);
    assert_eq!(p.osc_a_waveform, Waveform::Square);
    assert!(p.lfo_sync);
    assert!(e.set_param(ParamId::MasterVolume, ParamValue::Number(-6.0), None).is_err());
    e.dispose();
}

fn load_patch_replaces_and_patch_returns_a_copy(e: &mut dyn SynthEngine) {
    let mut next = Patch::new("Other");
    next.params.filter_cutoff = 500.0;
    next.params.amp_env_release = 1.5;
    e.load_patch(&next);
    let mut got = e.patch();
    assert_eq!(got.name, "Other");
    assert_eq!(got.params.filter_cutoff, 500.0);
    got.params.filter_cutoff = 1.0; // mutating the copy must not leak back
    assert_eq!(e.patch().params.filter_cutoff, 500.0);
    e.dispose();
}

fn reports_voices_for_held_notes(e: &mut dyn SynthEngine) {
    e.note_on(60, 100, None);
    e.note_on(64, 100, None);
    let mut pitches: Vec<u8> = e.voice_states().iter().map(|v| v.pitch).collect();
    pitches.sort_unstable();
    assert_eq!(pitches, [60, 64]);
    assert!(e.voice_states().iter().all(|v| v.held));
    e.all_notes_off();
    assert!(e.voice_states().iter().all(|v| !v.held));
    e.dispose();
}

fn exposes_an_analyser(e: &mut dyn SynthEngine) {
    let a = e.analyser();
    let mut buf = vec![1.0; a.fft_size()];
    a.float_time_domain_data(&mut buf);
    assert_eq!(a.frequency_bin_count(), a.fft_size() / 2);
    assert!((0.0..1.0).contains(&e.lfo_phase()));
    e.dispose();
}

fn accepts_events_and_calls_after_dispose(e: &mut dyn SynthEngine) {
    e.set_tempo(90.0);
    e.set_sustain(true, None);
    e.note_on(48, 80, Some(Seconds(0.5)));
    e.note_off(48, None);
    e.set_sustain(false, None);
    e.dispose();
    e.note_on(60, 100, None);
    e.note_off(60, None);
    let _ = e.set_param(ParamId::FilterCutoff, ParamValue::Number(100.0), None);
    e.dispose();
}

/// Runs the whole contract against fresh engines from `factory`.
fn engine_contract(factory: impl Fn() -> Box<dyn SynthEngine>) {
    round_trips_params(factory().as_mut());
    load_patch_replaces_and_patch_returns_a_copy(factory().as_mut());
    reports_voices_for_held_notes(factory().as_mut());
    exposes_an_analyser(factory().as_mut());
    accepts_events_and_calls_after_dispose(factory().as_mut());
}

#[test]
fn mock_engine_satisfies_the_engine_contract() {
    engine_contract(|| Box::new(MockEngine::default()));
}

#[test]
fn mock_engine_records_calls_in_order() {
    let mut e = MockEngine::default();
    e.note_on(60, 100, Some(Seconds(1.0)));
    e.set_param(ParamId::FilterCutoff, ParamValue::Number(440.0), None).unwrap();
    e.set_tempo(90.0);
    e.load_patch(&Patch::new("Lead"));
    assert_eq!(
        e.calls,
        [
            MockCall::NoteOn { pitch: 60, velocity: 100, at: Some(Seconds(1.0)) },
            MockCall::SetParam { id: ParamId::FilterCutoff, value: ParamValue::Number(440.0), at: None },
            MockCall::SetTempo { bpm: 90.0 },
            MockCall::LoadPatch { name: "Lead".into() },
        ]
    );
}

#[test]
fn sustain_holds_released_notes_until_lifted() {
    let mut e = MockEngine::default();
    e.set_sustain(true, None);
    e.note_on(60, 100, None);
    e.note_off(60, None);
    assert_eq!(e.sounding_pitches(), [60]);
    assert!(!e.voice_states()[0].held);
    e.set_sustain(false, None);
    assert_eq!(e.sounding_pitches(), Vec::<u8>::new());
}

#[test]
fn mock_audio_host_reports_state_changes() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut host: Box<dyn AudioHost> = Box::new(MockAudioHost::new());
    let s = seen.clone();
    let id = host.on_state_change(Box::new(move |state| s.lock().unwrap().push(state)));
    assert_eq!(host.current_time(), Seconds(0.0));
    host.start().unwrap();
    host.stop().unwrap();
    host.remove_listener(id);
    host.start().unwrap();
    assert_eq!(*seen.lock().unwrap(), [AudioHostState::Running, AudioHostState::Suspended]);
    assert_eq!(host.state(), AudioHostState::Running);
    assert_eq!(host.sample_rate(), 48_000.0);
}

struct NullMixer;

impl TrackMixer for NullMixer {
    type Source = Box<dyn SynthEngine>;
    fn add_track(&mut self, _: &str, _: Self::Source) {}
    fn remove_track(&mut self, _: &str) -> Option<Self::Source> {
        None
    }
    fn set_volume_db(&mut self, _: &str, _: f64) {}
    fn set_mute(&mut self, _: &str, _: bool) {}
    fn set_solo(&mut self, _: &str, _: bool) {}
    fn dispose(&mut self) {}
}

#[test]
fn the_traits_are_object_safe_and_engines_are_send() {
    fn assert_send<T: Send + ?Sized>() {}
    assert_send::<dyn SynthEngine>();
    assert_send::<dyn AudioHost>();
    let mut mixer: Box<dyn TrackMixer<Source = Box<dyn SynthEngine>>> = Box::new(NullMixer);
    mixer.add_track("trk_1", Box::new(MockEngine::default()));
    assert!(mixer.remove_track("trk_1").is_none());
}

#[test]
fn engine_commands_carry_boxed_patches() {
    let cmd = EngineCommand {
        at: Seconds(0.25).to_samples(48_000.0),
        kind: CommandKind::LoadPatch { track: TrackSlot(0), params: Box::new(PatchParams::default()) },
    };
    assert_eq!(cmd.at, SampleTime(12_000));
    // Small enough to move through a fixed-capacity queue without copying a whole patch.
    assert!(size_of::<EngineCommand>() <= 48, "EngineCommand is {} bytes", size_of::<EngineCommand>());
}
