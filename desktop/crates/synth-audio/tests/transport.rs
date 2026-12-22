//! The real transport driver end to end without a device (plan R7.2): the driver feeds the
//! sequencer through the `Controller`, the `AudioGraph` renders as a device callback would, and
//! `pump` is called between callbacks (or, in the last test, by the feeder thread alone).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use synth_audio::graph::AudioGraph;
use synth_audio::{Controller, RealEngine, SeqTransport};
use synth_core::contracts::{LoopRegion, Note, PPQ, Patch, Project, SynthEngine, Ticks, Track, TrackSlot};
use synth_core::params::Waveform;
use synth_core::transport::{DriverEvent, TransportDriver};
use synth_dsp::master::Limiter;
use synth_dsp::measure::rms;

const SR: f64 = 48_000.0;
const CALLBACK: usize = 200;
/// Callbacks between two `pump`s (about one 60 Hz UI frame).
const PUMP_EVERY: usize = 4;
const BAR: u64 = PPQ as u64 * 4;
const BEAT: u64 = BAR / 4;
/// `START_LEAD_S` in frames.
const LEAD: usize = 2400;

fn lookahead() -> usize {
    (Limiter::LOOKAHEAD_S * SR).round() as usize
}

fn sine_patch() -> Patch {
    let mut p = Patch::default();
    p.params.osc_a_waveform = Waveform::Sine;
    p.params.amp_env_attack = 0.001;
    p.params.amp_env_release = 0.02;
    p.params.reverb_mix = 0.0;
    p.params.delay_mix = 0.0;
    p
}

fn project(notes: &[(u8, u64, u64)], bars: u32, looped: bool) -> Project {
    let notes = notes
        .iter()
        .enumerate()
        .map(|(i, &(pitch, start, duration))| Note {
            id: format!("n{i}"),
            pitch,
            start: Ticks(start),
            duration: Ticks(duration),
            velocity: 100,
        })
        .collect();
    Project {
        tracks: vec![Track { id: "t0".to_owned(), notes, ..Track::new(0, sine_patch()) }],
        length_bars: bars,
        loop_region: LoopRegion { enabled: looped, start_bar: 0, end_bar: bars },
        ..Project::default()
    }
}

struct Rig {
    graph: AudioGraph,
    transport: SeqTransport,
    engine: RealEngine,
    events: Arc<Mutex<Vec<DriverEvent>>>,
}

fn rig(p: &Project) -> Rig {
    let c = Controller::new();
    let graph = c.connect(SR);
    let engine = RealEngine::new(&c, sine_patch()).unwrap();
    let mut transport = SeqTransport::new(Arc::clone(&c));
    transport.update(p, &[("t0".to_owned(), engine.slot())]);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    transport.on_event(Box::new(move |e| sink.lock().unwrap().push(e)));
    Rig { graph, transport, engine, events }
}

impl Rig {
    /// Renders `seconds` in callbacks, pumping the driver between them; returns the left channel.
    fn run(&mut self, seconds: f64) -> Vec<f32> {
        let frames = (seconds * SR) as usize;
        let mut left = Vec::with_capacity(frames);
        let mut buf = vec![0.0f32; CALLBACK * 2];
        let mut n = 0;
        while left.len() < frames {
            if n % PUMP_EVERY == 0 {
                self.transport.pump();
            }
            n += 1;
            self.graph.render(&mut buf, 2);
            left.extend(buf.iter().step_by(2));
        }
        left.truncate(frames);
        left
    }

    fn events(&self) -> Vec<DriverEvent> {
        self.events.lock().unwrap().clone()
    }
}

fn onset(out: &[f32]) -> Option<usize> {
    out.iter().position(|s| s.abs() > 1e-6)
}

#[test]
fn the_first_note_starts_on_its_frame_and_stop_silences() {
    let p = project(&[(69, 0, BAR * 4)], 8, false);
    let mut r = rig(&p);
    r.transport.start(Ticks(0), false);
    let out = r.run(0.5);
    assert_eq!(onset(&out), Some(LEAD + lookahead() + 1));
    assert_eq!(r.engine.voice_states().len(), 1);
    let at = r.transport.position_ticks();
    assert!(at > 0.0, "the playhead moves: {at}");

    r.transport.stop();
    assert!(!r.transport.playing());
    let after = r.run(0.3);
    assert!(rms(&after[6000..]) < 1e-4, "silent after stop");
    assert_eq!(r.engine.voice_states().len(), 0, "no stuck notes");
    let rest = r.transport.position_ticks();
    assert!((rest - 0.0).abs() < 1e-9, "stopped: back to where the last start began ({rest})");
}

#[test]
fn a_start_mid_song_plays_from_there() {
    // A note in bar 2 only: starting at bar 2 plays it after the start lead.
    let p = project(&[(69, BAR, BEAT)], 4, false);
    let mut r = rig(&p);
    r.transport.start(Ticks(BAR), false);
    let out = r.run(0.3);
    assert_eq!(onset(&out), Some(LEAD + lookahead() + 1));
}

#[test]
fn seek_jumps_and_releases_what_was_sounding() {
    let p = project(&[(60, 0, BAR * 2), (72, BAR * 2, BEAT)], 4, false);
    let mut r = rig(&p);
    r.transport.start(Ticks(0), false);
    r.run(0.3);
    assert_eq!(r.engine.voice_states().len(), 1);
    r.transport.seek(Ticks(BAR * 2));
    r.run(0.1);
    let states = r.engine.voice_states();
    assert!(states.iter().all(|v| v.pitch != 60 || !v.held), "the long note was released");
    assert!(states.iter().any(|v| v.pitch == 72 && v.held), "the note at the seek target plays");
    let at = r.transport.position_ticks();
    assert!(at >= (BAR * 2) as f64 && at < (BAR * 2 + BEAT) as f64, "playhead after seek {at}");
}

#[test]
fn count_in_clicks_for_a_bar_then_reports_playing() {
    let p = project(&[(69, 0, BEAT)], 2, false);
    let mut r = rig(&p);
    r.transport.start(Ticks(0), true);
    let out = r.run(1.0);
    assert_eq!(onset(&out), Some(LEAD + lookahead() + 1), "the first click");
    assert_eq!(r.engine.voice_states().len(), 0, "no notes during the count-in");
    assert_eq!(r.events(), vec![]);
    assert_eq!(r.transport.position_ticks(), 0.0, "the playhead waits at the start");
    // One bar at 120 BPM is 2 s; the note lands then.
    r.run(1.2);
    assert_eq!(r.events(), vec![DriverEvent::Playing]);
    assert_eq!(r.engine.voice_states().len(), 1);
}

#[test]
fn the_song_end_reports_ended_and_a_loop_plays_again() {
    // Without a loop: one bar at 120 BPM ends after 2 s.
    let p = project(&[(69, 0, BEAT)], 1, false);
    let mut r = rig(&p);
    r.transport.start(Ticks(0), false);
    r.run(2.2);
    assert_eq!(r.events(), vec![DriverEvent::Ended]);
    assert!(!r.transport.playing());

    // Looped: the note sounds again on the second pass.
    let p = project(&[(69, 0, BEAT)], 1, true);
    let mut r = rig(&p);
    r.transport.start(Ticks(0), false);
    let out = r.run(2.5);
    let window = |a: f64, b: f64| rms(&out[(a * SR) as usize..(b * SR) as usize]);
    assert!(window(0.1, 0.5) > 0.01, "first pass");
    assert!(window(1.0, 2.0) < 1e-4, "gap");
    assert!(window(2.1, 2.5) > 0.01, "second pass");
    assert_eq!(r.events(), vec![], "a loop never ends");
    assert!(r.transport.playing());
}

#[test]
fn unknown_tracks_and_removed_listeners_are_ignored() {
    let p = project(&[(69, 0, BEAT)], 1, false);
    let mut r = rig(&p);
    r.transport.update(&p, &[("other".to_owned(), TrackSlot(0))]);
    r.transport.start(Ticks(0), false);
    let out = r.run(0.5);
    assert_eq!(onset(&out), None, "a track without a slot stays silent");
    r.transport.remove_listener(synth_core::contracts::ListenerId(0));
    r.run(2.0);
    assert_eq!(r.events(), vec![]);
}

/// A driver with the count-in requested before any device is open.
fn counting_in() -> (Arc<Controller>, SeqTransport, RealEngine, Arc<Mutex<Vec<DriverEvent>>>) {
    let c = Controller::new();
    let engine = RealEngine::new(&c, sine_patch()).unwrap();
    let mut transport = SeqTransport::new(Arc::clone(&c));
    transport.update(&project(&[(69, 0, BEAT)], 2, false), &[("t0".to_owned(), engine.slot())]);
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    transport.on_event(Box::new(move |e| sink.lock().unwrap().push(e)));
    transport.start(Ticks(0), true);
    (c, transport, engine, events)
}

/// One bar of count-in (2 s), then the song: nothing plays early and `Playing` arrives.
fn assert_counts_in_then_plays(r: &mut Rig) {
    r.run(1.0);
    assert_eq!(r.engine.voice_states().len(), 0, "still counting in");
    assert_eq!(r.events(), Vec::new());
    r.run(1.3);
    assert_eq!(r.events(), vec![DriverEvent::Playing]);
    assert_eq!(r.engine.voice_states().len(), 1);
}

#[test]
fn the_count_in_survives_audio_connecting_after_play() {
    let (c, transport, engine, events) = counting_in();
    let graph = c.connect(SR);
    assert_counts_in_then_plays(&mut Rig { graph, transport, engine, events });
}

#[test]
fn the_count_in_starts_again_when_the_device_changes_during_it() {
    let (c, transport, engine, events) = counting_in();
    let graph = c.connect(SR);
    let mut r = Rig { graph, transport, engine, events };
    r.run(0.5);
    r.graph = c.connect(SR);
    assert_counts_in_then_plays(&mut r);
}

/// Renders in real time (never faster), so the feeder thread has to keep up as it would for a
/// device. Nothing here calls `pump`.
fn run_in_real_time(graph: &mut AudioGraph, seconds: f64) -> Vec<f32> {
    const BLOCK: usize = 480;
    let mut left = Vec::new();
    let mut buf = vec![0.0f32; BLOCK * 2];
    while left.len() < (seconds * SR) as usize {
        graph.render(&mut buf, 2);
        left.extend(buf.iter().step_by(2));
        std::thread::sleep(Duration::from_secs_f64(BLOCK as f64 / SR));
    }
    left
}

#[test]
fn the_feeder_keeps_the_song_playing_and_releasing_notes_on_its_own() {
    // Three quarter notes of half a beat each: they sound 0.05-0.3, 0.55-0.8 and 1.05-1.3 s.
    let p = project(&[(69, 0, BEAT / 2), (69, BEAT, BEAT / 2), (69, BEAT * 2, BEAT / 2)], 4, false);
    let mut r = rig(&p);
    let feeder = r.transport.spawn_feeder();
    std::thread::sleep(Duration::from_millis(30)); // parked: `start` must wake it
    r.transport.start(Ticks(0), false);
    let out = run_in_real_time(&mut r.graph, 1.4);
    let at = |from: f64, to: f64| rms(&out[(from * SR) as usize..(to * SR) as usize]);
    assert!(at(1.1, 1.25) > 0.01, "the third note plays: {}", at(1.1, 1.25));
    assert!(at(0.9, 1.0) < 0.01, "the second note was released: {}", at(0.9, 1.0));
    assert!(at(1.37, 1.4) < 0.01, "the third note was released: {}", at(1.37, 1.4));
    drop(feeder); // joins the thread
}
