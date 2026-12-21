//! The command bridge end to end without a device (plan R3.1): commands go through the
//! `Controller` and the queues, the `AudioGraph` renders them as a device callback would, and the
//! UI reads back the clock, meter, voice states and scope.

use synth_audio::graph::AudioGraph;
use synth_audio::{Controller, RealEngine, RealTrackMixer};
use synth_core::contracts::{
    AnalyserLike, CommandKind, EngineCommand, Patch, SampleTime, Seconds, SynthEngine, TrackMixer,
};
use synth_core::params::{ParamId, ParamValue, ReverbSize, Waveform};
use synth_dsp::master::Limiter;
use synth_dsp::measure::{cents, pitch_by_zero_crossings, rms};
use synth_dsp::sequencer::{SeqEvent, SeqEventKind};

const SR: f64 = 48_000.0;
/// A typical `CoreAudio` buffer, not a multiple of the 128-frame render quantum on purpose.
const CALLBACK: usize = 200;

/// Renders `seconds` of interleaved stereo in device-sized callbacks; returns the left channel.
fn run(graph: &mut AudioGraph, seconds: f64) -> Vec<f32> {
    let frames = (seconds * graph.sample_rate()) as usize;
    let mut left = Vec::with_capacity(frames);
    let mut buf = vec![0.0f32; CALLBACK * 2];
    while left.len() < frames {
        graph.render(&mut buf, 2);
        left.extend(buf.iter().step_by(2));
    }
    left.truncate(frames);
    left
}

/// The master limiter's look-ahead in frames: output lags the engines by this much.
fn lookahead() -> usize {
    (Limiter::LOOKAHEAD_S * SR).round() as usize
}

fn sine_patch() -> Patch {
    let mut p = Patch::default();
    p.params.osc_a_waveform = Waveform::Sine;
    p.params.amp_env_attack = 0.001;
    p.params.amp_env_release = 0.02;
    p
}

#[test]
fn a_note_sent_from_the_ui_side_sounds_at_its_pitch_and_releases() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).expect("a free slot");
    run(&mut graph, 0.05);
    engine.note_on(69, 100, None);
    let held = run(&mut graph, 0.5);
    let states = engine.voice_states();
    assert_eq!(states.len(), 1);
    assert_eq!((states[0].pitch, states[0].held), (69, true));
    let hz = pitch_by_zero_crossings(&held[4800..], SR).expect("a tone");
    assert!(cents(hz, 440.0).abs() < 1.0, "pitch {hz}");
    assert!(rms(&held[4800..]) > 0.01);
    assert!(c.now().0 > 0.54, "the clock advances with the callbacks");
    assert!(c.shared().unwrap().take_meter().peak > 0.01);

    engine.note_off(69, None);
    let released = run(&mut graph, 0.5);
    assert!(rms(&released[12_000..]) < 1e-4, "silent after the release");
    assert_eq!(engine.voice_states().len(), 0);
}

#[test]
fn timestamped_commands_land_on_their_frame() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    engine.note_on(81, 127, Some(Seconds(0.25)));
    let out = run(&mut graph, 0.5);
    let onset = out.iter().position(|s| s.abs() > 1e-6).expect("the note sounds");
    // The first non-zero sample follows frame 12000, delayed by the limiter's look-ahead.
    assert_eq!(onset, 12_000 + lookahead() + 1);
}

#[test]
fn parameter_changes_reach_the_engine() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    engine.set_param(ParamId::OscAOctave, ParamValue::Number(1.0), None).unwrap();
    assert!(engine.set_param(ParamId::MasterVolume, ParamValue::Number(-6.0), None).is_err());
    engine.note_on(57, 100, None);
    let out = run(&mut graph, 0.4);
    let hz = pitch_by_zero_crossings(&out[4800..], SR).unwrap();
    assert!(cents(hz, 440.0).abs() < 1.0, "an octave up from A3 is A4, got {hz}");
    assert_eq!(engine.patch().params.osc_a_octave, 1.0);
}

#[test]
fn a_new_device_gets_the_tracks_replayed_at_its_sample_rate() {
    let c = Controller::new();
    let first = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    engine.set_param(ParamId::OscAOctave, ParamValue::Number(1.0), None).unwrap();
    drop(first);
    c.disconnect();
    // Commands while no device is open only update the mirror.
    engine.set_param(ParamId::OscASemitone, ParamValue::Number(2.0), None).unwrap();

    let mut graph = c.connect(44_100.0);
    assert_eq!(c.sample_rate(), 44_100.0);
    engine.note_on(57, 100, None);
    let out = run(&mut graph, 0.4);
    let hz = pitch_by_zero_crossings(&out[4410..], 44_100.0).unwrap();
    let expected = 440.0 * 2f64.powf(2.0 / 12.0);
    assert!(cents(hz, expected).abs() < 1.0, "octave and semitone replayed: {hz}");
}

#[test]
fn the_mixer_mutes_and_solos_tracks() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut mixer = RealTrackMixer::new();
    mixer.add_track("a", RealEngine::new(&c, sine_patch()).unwrap());
    mixer.add_track("b", RealEngine::new(&c, sine_patch()).unwrap());
    mixer.engine_mut("a").unwrap().note_on(60, 100, None);
    mixer.engine_mut("b").unwrap().note_on(67, 100, None);
    let both = rms(&run(&mut graph, 0.3)[4800..]);
    mixer.set_mute("a", true);
    mixer.set_mute("b", true);
    let muted = rms(&run(&mut graph, 0.3)[4800..]);
    mixer.set_solo("b", true);
    let solo_muted = rms(&run(&mut graph, 0.3)[4800..]);
    mixer.set_mute("b", false);
    let solo = rms(&run(&mut graph, 0.3)[4800..]);
    assert!(both > 0.01);
    assert!(muted < 1e-5, "{muted}");
    assert!(solo_muted < 1e-5, "mute beats solo: {solo_muted}");
    assert!(solo > 0.01 && solo < both, "{solo} vs {both}");
    let removed = mixer.remove_track("b").expect("present");
    assert!(mixer.remove_track("b").is_none());
    assert_eq!(removed.slot().0, 1);
}

#[test]
fn removing_a_track_frees_its_slot_for_a_fresh_engine() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let engines: Vec<RealEngine> = (0..8).map(|_| RealEngine::new(&c, sine_patch()).unwrap()).collect();
    assert!(RealEngine::new(&c, sine_patch()).is_none(), "eight tracks at most");
    let mut third = engines.into_iter().nth(2).unwrap();
    third.note_on(60, 100, None);
    run(&mut graph, 0.1);
    third.dispose();
    run(&mut graph, 0.05);
    let mut again = RealEngine::new(&c, sine_patch()).expect("slot 2 is free again");
    assert_eq!(again.slot().0, 2);
    run(&mut graph, 0.05);
    assert_eq!(again.voice_states().len(), 0, "the old track's voices are gone");
    again.note_on(64, 100, None);
    run(&mut graph, 0.05);
    assert_eq!(again.voice_states().len(), 1);
}

#[test]
fn master_volume_and_clip_reset_reach_the_master_chain() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    engine.note_on(69, 127, None);
    let loud = rms(&run(&mut graph, 0.3)[4800..]);
    c.send(EngineCommand { at: SampleTime(0), kind: CommandKind::SetMasterGain { gain: 0.1 } });
    let quiet = rms(&run(&mut graph, 0.3)[4800..]);
    assert!(quiet < loud * 0.5, "{quiet} vs {loud}");

    c.send(EngineCommand { at: SampleTime(0), kind: CommandKind::SetMasterGain { gain: 40.0 } });
    run(&mut graph, 0.2);
    let shared = c.shared().unwrap();
    assert!(shared.take_meter().clipped);
    c.send(EngineCommand { at: SampleTime(0), kind: CommandKind::SetMasterGain { gain: 0.1 } });
    run(&mut graph, 0.2);
    assert!(shared.take_meter().clipped, "the clip latch holds");
    shared.request_clip_reset();
    run(&mut graph, 0.2);
    assert!(!shared.take_meter().clipped);
}

#[test]
fn the_scope_analyser_reads_the_master_output() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    engine.note_on(69, 127, None);
    run(&mut graph, 0.2);
    let analyser: &dyn AnalyserLike = engine.analyser();
    let mut wave = vec![0.0; analyser.fft_size()];
    analyser.float_time_domain_data(&mut wave);
    assert!(rms(&wave) > 0.01);
    let mut bins = vec![0.0; analyser.frequency_bin_count()];
    analyser.float_frequency_data(&mut bins);
    let peak = bins.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
    let hz = peak as f64 * SR / analyser.fft_size() as f64;
    assert!((hz - 440.0).abs() < 2.0 * SR / analyser.fft_size() as f64, "peak bin at {hz} Hz");
}

#[test]
fn sequencer_events_play_and_silence_releases_them() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let engine = RealEngine::new(&c, sine_patch()).unwrap();
    c.send_seq(SeqEvent {
        frame: SampleTime(4800),
        kind: SeqEventKind::NoteOn { track: 0, pitch: 60, velocity: 100 },
    });
    c.send_seq(SeqEvent {
        frame: SampleTime(9600),
        kind: SeqEventKind::NoteOn { track: 0, pitch: 64, velocity: 100 },
    });
    let out = run(&mut graph, 0.25);
    assert_eq!(out.iter().position(|s| s.abs() > 1e-6), Some(4800 + lookahead() + 1));
    assert_eq!(engine.voice_states().len(), 2);
    c.silence_seq(SampleTime(0));
    run(&mut graph, 0.3);
    assert_eq!(engine.voice_states().len(), 0, "no stuck notes after a stop");
}

#[test]
fn reverb_uses_the_shared_hub() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut p = sine_patch();
    p.params.reverb_on = true;
    p.params.reverb_mix = 1.0;
    let mut engine = RealEngine::new(&c, p).unwrap();
    engine.note_on(69, 127, None);
    run(&mut graph, 0.1);
    engine.note_off(69, None);
    let tail = run(&mut graph, 0.5);
    assert!(rms(&tail[12_000..]) > 1e-4, "the reverb tail rings on after the note");
    engine.set_param(ParamId::ReverbSize, ParamValue::Enum(ReverbSize::Hall.id()), None).unwrap();
    run(&mut graph, 0.1);
    assert_eq!(engine.patch().params.reverb_size, ReverbSize::Hall);
}

#[test]
fn commands_beyond_the_queue_are_counted_not_blocking() {
    let c = Controller::new();
    let _graph = c.connect(SR);
    let mut engine = RealEngine::new(&c, sine_patch()).unwrap();
    for i in 0..synth_audio::graph::MESSAGE_CAPACITY + 10 {
        engine.note_on((i % 100) as u8, 100, None);
    }
    assert!(c.shared().unwrap().dropped() > 0);
}
