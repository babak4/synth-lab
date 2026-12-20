//! Ports `src/core/sequencer-plan.test.ts`: the plan is driven the way the audio layer drives it, a call
//! every `STEP` seconds with a `LOOKAHEAD` horizon, and the events it returns are checked.

use synth_core::contracts::{LoopRegion, Note, PPQ, Patch, Project, Seconds, Ticks, TimeSignature, Track};
use synth_core::sequencer_plan::{PlanEvent, PlanStart, SequencerPlan};
use synth_core::transport::seconds_per_tick;

const PPQ64: u64 = PPQ as u64;
const BAR: u64 = PPQ64 * 4;
const STEP: f64 = 0.025;
const LOOKAHEAD: f64 = 0.1;
const LOOP_1_3: LoopRegion = LoopRegion { enabled: true, start_bar: 1, end_bar: 3 };
const LOOP_LEN: u64 = BAR * 2;
/// Two bars at 120 BPM.
const PASS_SECONDS: f64 = 4.0;

fn note(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
    Note { id: id.to_owned(), pitch, start: Ticks(start), duration: Ticks(duration), velocity: 100 }
}

fn project(notes: Vec<Note>) -> Project {
    let track = Track { id: "A".into(), notes, ..Track::new(0, Patch::default()) };
    Project {
        tracks: vec![track],
        length_bars: 16,
        loop_region: LoopRegion { enabled: false, start_bar: 0, end_bar: 16 },
        ..Project::default()
    }
}

fn with_notes(p: &Project, notes: Vec<Note>) -> Project {
    let mut q = p.clone();
    q.tracks[0].notes = notes;
    q
}

type Each<'a> = Box<dyn FnMut(f64, &Project, &SequencerPlan) -> Option<Project> + 'a>;

struct Run<'a> {
    until: f64,
    t0: f64,
    metronome: bool,
    /// Called before each scheduling pass; return a replacement project to edit it.
    each: Option<Each<'a>>,
    step: Option<Box<dyn FnMut() -> f64 + 'a>>,
}

impl<'a> Run<'a> {
    fn until(until: f64) -> Self {
        Run { until, t0: 0.0, metronome: false, each: None, step: None }
    }
    fn metronome(mut self) -> Self {
        self.metronome = true;
        self
    }
    fn from(mut self, t0: f64) -> Self {
        self.t0 = t0;
        self
    }
    fn each(mut self, f: impl FnMut(f64, &Project, &SequencerPlan) -> Option<Project> + 'a) -> Self {
        self.each = Some(Box::new(f));
        self
    }
    fn step(mut self, f: impl FnMut() -> f64 + 'a) -> Self {
        self.step = Some(Box::new(f));
        self
    }

    /// Simulate the audio-layer timer: call `advance` every step with a `LOOKAHEAD` horizon.
    fn go(mut self, plan: &mut SequencerPlan, p0: &Project) -> Vec<PlanEvent> {
        let mut events = Vec::new();
        let mut p = p0.clone();
        let mut now = self.t0;
        while now <= self.until && !plan.ended() {
            if let Some(q) = self.each.as_mut().and_then(|f| f(now, &p, plan)) {
                p = q;
            }
            events.extend(plan.advance(Seconds(now + LOOKAHEAD), Seconds(now), &p, self.metronome));
            now += self.step.as_mut().map_or(STEP, |f| f());
        }
        events
    }
}

fn ons(e: &[PlanEvent]) -> Vec<(f64, &str)> {
    e.iter()
        .filter_map(|x| match x {
            PlanEvent::NoteOn { time, note_id, .. } => Some((time.0, note_id.as_str())),
            _ => None,
        })
        .collect()
}

fn offs(e: &[PlanEvent]) -> Vec<(f64, &str)> {
    e.iter()
        .filter_map(|x| match x {
            PlanEvent::NoteOff { time, note_id, .. } => Some((time.0, note_id.as_str())),
            _ => None,
        })
        .collect()
}

fn clicks(e: &[PlanEvent]) -> Vec<(f64, bool)> {
    e.iter()
        .filter_map(|x| match x {
            PlanEvent::Click { time, accent } => Some((time.0, *accent)),
            _ => None,
        })
        .collect()
}

fn on_times(e: &[PlanEvent], id: &str) -> Vec<f64> {
    ons(e).into_iter().filter(|x| x.1 == id).map(|x| x.0).collect()
}

fn at(tick: u64) -> f64 {
    at_bpm(tick, 120.0, 0.0)
}

fn at_bpm(tick: u64, bpm: f64, t0: f64) -> f64 {
    t0 + tick as f64 * seconds_per_tick(bpm)
}

fn mk(p: &Project, from_tick: u64, start_time: f64, count_in: u64) -> SequencerPlan {
    SequencerPlan::new(PlanStart {
        from_tick: Ticks(from_tick),
        start_time: Seconds(start_time),
        count_in_ticks: Ticks(count_in),
        tempo: p.tempo,
    })
}

fn close(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() < eps
}

#[track_caller]
fn assert_close(a: f64, b: f64, eps: f64) {
    assert!(close(a, b, eps), "{a} is not within {eps} of {b}");
}

/// A small deterministic generator for jitter and fuzzing.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn unit(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 31) as f64
    }
}

// Timing.

#[test]
fn sixteen_bars_of_sixteenths_at_120_bpm_land_on_their_exact_times() {
    let notes: Vec<Note> =
        (0..256).map(|i| note(&format!("n{i}"), 60 + (i % 12) as u8, i * 240, 120)).collect();
    let p = project(notes);
    let events = Run::until(40.0).go(&mut mk(&p, 0, 0.05, 0), &p);
    let on = ons(&events);
    assert_eq!(on.len(), 256);
    for (i, e) in on.iter().enumerate() {
        assert_close(e.0, at_bpm(i as u64 * 240, 120.0, 0.05), 1e-9);
    }
    let off = offs(&events);
    assert_eq!(off.len(), 256);
    for (i, e) in off.iter().enumerate() {
        assert_close(e.0, at_bpm(i as u64 * 240 + 120, 120.0, 0.05), 1e-9);
    }
}

#[test]
fn every_note_triggers_exactly_once_whatever_the_timer_jitter() {
    let notes: Vec<Note> =
        (0..200).map(|i| note(&format!("n{i}"), 40 + (i % 40) as u8, i * 77, 60)).collect();
    let p = project(notes.clone());
    let mut rng = Lcg(7);
    // Steps between 1 ms and 95 ms: the timer may be late, but never later than the lookahead.
    let events = Run::until(30.0).step(move || 0.001 + rng.unit() * 0.094).go(&mut mk(&p, 0, 0.0, 0), &p);
    let mut got: Vec<&str> = ons(&events).into_iter().map(|e| e.1).collect();
    got.sort_unstable();
    let mut want: Vec<&str> = notes.iter().map(|n| n.id.as_str()).collect();
    want.sort_unstable();
    assert_eq!(got, want);
    assert_eq!(offs(&events).len(), 200);
}

#[test]
fn count_in_is_one_bar_of_accented_clicks_and_notes_start_when_it_ends() {
    let p = project(vec![note("a", 60, 0, 480)]);
    let mut plan = mk(&p, 0, 1.0, BAR);
    let events = Run::until(6.0).metronome().from(0.9).go(&mut plan, &p);
    let c: Vec<(f64, bool)> = clicks(&events).into_iter().filter(|e| e.0 < 3.0).collect();
    let times: Vec<f64> = c.iter().map(|e| ((e.0 - 1.0) * 1e6).round() / 1e6).collect();
    assert_eq!(times, [0.0, 0.5, 1.0, 1.5]);
    assert_eq!(c.iter().map(|e| e.1).collect::<Vec<_>>(), [true, false, false, false]);
    assert_close(ons(&events)[0].0, 3.0, 1e-9);
    assert!(plan.position_at(Seconds(1.5)).count_in);
    assert!(!plan.position_at(Seconds(3.25)).count_in);
    assert_close(plan.position_at(Seconds(3.5)).tick, f64::from(PPQ), 1e-6);
}

#[test]
fn metronome_accents_the_downbeat_and_six_eight_clicks_twice_a_bar() {
    let p = Project { length_bars: 2, ..project(vec![]) };
    let events = Run::until(6.0).metronome().go(&mut mk(&p, 0, 0.0, 0), &p);
    let accents: Vec<bool> = clicks(&events).iter().map(|e| e.1).collect();
    assert_eq!(accents, [true, false, false, false, true, false, false, false]);

    let p68 = Project { length_bars: 2, time_signature: TimeSignature::SIX_EIGHT, ..project(vec![]) };
    let events = Run::until(6.0).metronome().go(&mut mk(&p68, 0, 0.0, 0), &p68);
    let accents: Vec<bool> = clicks(&events).iter().map(|e| e.1).collect();
    assert_eq!(accents, [true, false, true, false]);
}

#[test]
fn the_count_in_clicks_even_with_the_metronome_off() {
    let p = Project { length_bars: 2, ..project(vec![note("a", 60, 0, 480)]) };
    let events = Run::until(8.0).go(&mut mk(&p, 0, 0.0, BAR), &p);
    let c = clicks(&events);
    assert_eq!(c.iter().map(|e| e.1).collect::<Vec<_>>(), [true, false, false, false]);
    assert!(c.iter().all(|e| e.0 < 2.0));
    assert_close(ons(&events)[0].0, 2.0, 1e-9);
}

#[test]
fn metronome_off_schedules_no_clicks() {
    let p = Project { length_bars: 2, ..project(vec![]) };
    assert_eq!(clicks(&Run::until(6.0).go(&mut mk(&p, 0, 0.0, 0), &p)).len(), 0);
}

#[test]
fn starting_mid_song_plays_from_there_and_does_not_chase_notes_already_sounding() {
    let p = project(vec![
        note("a", 60, 0, BAR * 4),
        note("b", 62, BAR * 2, 480),
        note("c", 64, BAR * 2 + 960, 480),
    ]);
    let events = Run::until(10.0).go(&mut mk(&p, BAR * 2 + 100, 0.0, 0), &p);
    let on = ons(&events);
    assert_eq!(on.iter().map(|e| e.1).collect::<Vec<_>>(), ["c"]);
    assert_close(on[0].0, at(860), 1e-9);
}

#[test]
fn ends_at_the_song_end_and_releases_what_is_still_sounding() {
    let p = Project { length_bars: 2, ..project(vec![note("a", 60, BAR * 2 - 240, BAR)]) };
    let mut plan = mk(&p, 0, 0.0, 0);
    let events = Run::until(20.0).go(&mut plan, &p);
    assert!(plan.ended());
    assert_close(offs(&events)[0].0, at(BAR * 2), 1e-9);
    assert_close(plan.end_time().0, at(BAR * 2), 1e-9);
    assert_eq!(plan.position_at(Seconds(100.0)).tick, (BAR * 2) as f64);
    assert!(plan.position_at(Seconds(100.0)).ended);
    assert_eq!(plan.active_count(), 0);
}

// Looping.

#[test]
fn wraps_seamlessly_with_every_pass_exactly_one_loop_length_apart() {
    let p = Project {
        loop_region: LOOP_1_3,
        ..project(vec![
            note("in1", 60, BAR, 480),
            note("in2", 62, BAR * 2 + 960, 480),
            note("out", 64, 0, 480),
            note("late", 65, BAR * 3, 480),
        ])
    };
    let events = Run::until(4.0 * PASS_SECONDS + 0.5).go(&mut mk(&p, BAR, 0.0, 0), &p);
    assert_eq!(on_times(&events, "out").len(), 0);
    assert_eq!(on_times(&events, "late").len(), 0);
    let a = on_times(&events, "in1");
    assert!(a.len() >= 4);
    for (k, t) in a.iter().enumerate() {
        assert_close(*t, at(LOOP_LEN * k as u64), 1e-9);
    }
    for (k, t) in on_times(&events, "in2").iter().enumerate() {
        assert_close(*t, at(960 + BAR + LOOP_LEN * k as u64), 1e-9);
    }
}

#[test]
fn a_note_spanning_the_loop_end_is_cut_there_and_retriggered_next_pass() {
    let p = Project { loop_region: LOOP_1_3, ..project(vec![note("long", 67, BAR * 2 + 960, BAR * 2)]) };
    let events = Run::until(13.0).go(&mut mk(&p, BAR, 0.0, 0), &p);
    let on = ons(&events);
    let off = offs(&events);
    assert!(on.len() >= 3);
    // Cut exactly at the loop end (one loop length after the start position, then every pass).
    for k in 0..3 {
        assert_close(off[k].0, at(LOOP_LEN + LOOP_LEN * k as u64), 1e-9);
        assert_close(on[k].0, at(BAR + 960 + LOOP_LEN * k as u64), 1e-9);
    }
    // Strictly alternating on and off: nothing double-triggered, nothing stuck.
    let mut seq: Vec<(f64, bool)> =
        on.iter().map(|e| (e.0, true)).chain(off.iter().map(|e| (e.0, false))).collect();
    seq.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (i, (_, is_on)) in seq.iter().enumerate() {
        assert_eq!(*is_on, i % 2 == 0);
    }
}

#[test]
fn notes_at_the_very_start_and_end_of_the_loop_are_neither_doubled_nor_missed() {
    let p = Project {
        loop_region: LOOP_1_3,
        ..project(vec![note("first", 60, BAR, 480), note("last", 62, BAR * 3 - 480, 480)])
    };
    let events = Run::until(12.5).go(&mut mk(&p, BAR, 0.0, 0), &p);
    let first = on_times(&events, "first");
    let last = on_times(&events, "last");
    for (k, t) in first.iter().enumerate() {
        assert_close(*t, k as f64 * PASS_SECONDS, 1e-9);
    }
    for (k, t) in last.iter().enumerate() {
        assert_close(*t, PASS_SECONDS - 0.25 + k as f64 * PASS_SECONDS, 1e-9);
    }
    assert!(first.len() >= 3);
    assert!(last.len() >= 3);
    let last_offs: Vec<f64> = offs(&events).into_iter().filter(|e| e.1 == "last").map(|e| e.0).collect();
    for (k, t) in last.iter().enumerate() {
        assert_close(last_offs[k], t + 0.25, 1e-9);
    }
}

#[test]
fn plays_on_to_the_loop_end_from_before_the_loop_then_wraps() {
    let p =
        Project { loop_region: LOOP_1_3, ..project(vec![note("x", 60, 0, 240), note("y", 61, BAR, 240)]) };
    let events = Run::until(10.0).go(&mut mk(&p, 0, 0.0, 0), &p);
    assert_eq!(ons(&events).iter().map(|e| e.1).collect::<Vec<_>>(), ["x", "y", "y", "y"]);
}

#[test]
fn positions_wrap_with_the_loop() {
    let p = Project { loop_region: LOOP_1_3, ..project(vec![]) };
    let mut plan = mk(&p, BAR, 0.0, 0);
    Run::until(3.9).go(&mut plan, &p);
    let bar = BAR as f64;
    let ppq = f64::from(PPQ);
    assert_close(plan.position_at(Seconds(1.0)).tick, bar + 2.0 * ppq, 1e-6);
    assert!(plan.position_at(Seconds(3.999)).tick < bar * 3.0);
    assert!(plan.position_at(Seconds(3.999)).tick > bar * 3.0 - 20.0);
    assert_close(plan.position_at(Seconds(4.5)).tick, bar + ppq, 1e-6);
}

#[test]
fn the_playhead_read_at_the_heard_time_never_leaves_the_loop_after_a_wrap() {
    let p = Project { loop_region: LOOP_1_3, ..project(vec![]) };
    let mut plan = mk(&p, BAR, 0.0, 0);
    let lat = 0.3;
    let mut checked = 0;
    Run::until(20.0)
        .each(|now, _, plan| {
            if now > lat + 0.2 {
                let tick = plan.position_at(Seconds(now - lat)).tick;
                assert!(tick >= BAR as f64 - 1e-6, "at {now}: {tick}");
                assert!(tick <= (BAR * 3) as f64 + 1e-6, "at {now}: {tick}");
                checked += 1;
            }
            None
        })
        .go(&mut plan, &p);
    assert!(checked > 500);
}

#[test]
fn a_loop_edited_so_its_end_is_behind_the_playhead_wraps_at_once() {
    let p = Project {
        length_bars: 4,
        loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 4 },
        ..project(vec![note("a", 60, 0, 240)])
    };
    let mut plan = mk(&p, 0, 0.0, 0);
    let mut edited = false;
    let mut ticks = Vec::new();
    let events = Run::until(12.0)
        .each(|now, q, plan| {
            ticks.push(plan.position_at(Seconds(now)).tick);
            if now < 5.0 || edited {
                return None;
            }
            edited = true; // 2.5 bars in
            Some(Project { loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 1 }, ..q.clone() })
        })
        .go(&mut plan, &p);
    assert!(!plan.ended());
    let after = ticks.iter().enumerate().skip_while(|(i, _)| *i as f64 * STEP <= 5.3).map(|(_, t)| *t);
    assert!(after.fold(f64::NEG_INFINITY, f64::max) < BAR as f64 + 1.0);
    // Bar 0's note keeps coming round: once at the start, then every 2 s after the edit.
    assert!(ons(&events).len() >= 4);
    assert!(plan.active_count() <= 1);
}

#[test]
fn starting_past_the_loop_end_with_the_loop_on_plays_on_to_the_song_end() {
    let p = Project {
        length_bars: 4,
        loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 1 },
        ..project(vec![])
    };
    let mut plan = mk(&p, BAR * 2, 0.0, 0);
    Run::until(10.0).go(&mut plan, &p);
    assert!(plan.ended());
    assert_close(plan.end_time().0, at(BAR * 2), 1e-9);
}

#[test]
fn turning_the_loop_on_and_off_while_playing() {
    let p = Project { length_bars: 4, ..project(vec![note("a", 60, 0, 240), note("b", 61, BAR * 2, 240)]) };
    let events = Run::until(14.0)
        .each(|now, q, _| {
            if now > 0.2 && now < 0.3 {
                Some(Project {
                    loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 1 },
                    ..q.clone()
                })
            } else if now >= 6.0 && q.loop_region.enabled {
                Some(Project { loop_region: LoopRegion { enabled: false, ..q.loop_region }, ..q.clone() })
            } else {
                None
            }
        })
        .go(&mut mk(&p, 0, 0.0, 0), &p);
    assert!(on_times(&events, "a").len() > 2);
    assert_eq!(on_times(&events, "b").len(), 1);
}

#[test]
fn thirty_minutes_of_looping_shows_no_drift_and_no_lost_or_doubled_notes() {
    for bpm in [120.0, 137.3, 63.0] {
        let notes =
            vec![note("a", 60, BAR, 240), note("b", 64, BAR + 1920, 7000), note("c", 67, BAR * 3 - 1, 1)];
        let p = Project { loop_region: LOOP_1_3, tempo: bpm, ..project(notes) };
        let mut plan = mk(&p, BAR, 0.05, 0);
        let mut events = Vec::new();
        let end = 30.0 * 60.0;
        let mut i = 0;
        while f64::from(i) * STEP < end {
            let now = f64::from(i) * STEP;
            events.extend(plan.advance(Seconds(now + LOOKAHEAD), Seconds(now), &p, false));
            i += 1;
        }
        let passes = on_times(&events, "a");
        let pass_len = LOOP_LEN as f64 * 60.0 / (bpm * f64::from(PPQ));
        assert!(passes.len() as f64 > end / pass_len * 0.99, "bpm {bpm}");
        for (k, t) in passes.iter().enumerate() {
            assert_close(*t, 0.05 + k as f64 * pass_len, 1e-9);
        }
        // Every pass has one of each note, and every on has its off (at most the last pass still open).
        for id in ["b", "c"] {
            assert!(on_times(&events, id).len().abs_diff(passes.len()) <= 1);
        }
        let (on_count, off_count) = (ons(&events).len(), offs(&events).len());
        assert!(on_count >= off_count && on_count - off_count <= 3);
        assert!(plan.active_count() <= 3);
    }
}

// Live edits.

#[test]
fn a_note_added_ahead_plays_and_one_added_inside_the_window_is_caught_up_once() {
    let mut p = project(vec![]);
    let mut plan = mk(&p, 0, 0.0, 0);
    let mut events = Vec::new();
    let mut now = 0.0;
    while now < 3.0 {
        if (now - 1.0f64).abs() < 1e-9 {
            let window_tick = (1.06 / seconds_per_tick(120.0)).round() as u64;
            p = with_notes(&p, vec![note("ahead", 60, 3000, 240), note("window", 62, window_tick, 240)]);
        }
        events.extend(plan.advance(Seconds(now + LOOKAHEAD), Seconds(now), &p, false));
        now += STEP;
    }
    let win = on_times(&events, "window");
    assert_eq!(win.len(), 1);
    assert!(win[0] >= 1.0 - 1e-9);
    assert_close(win[0], 1.06, 1e-3);
    let ahead = on_times(&events, "ahead");
    assert_eq!(ahead.len(), 1);
    assert_close(ahead[0], at(3000), 1e-9);
}

#[test]
fn a_note_or_track_deleted_while_sounding_is_released_at_once() {
    for delete_track in [false, true] {
        let p0 = project(vec![note("a", 60, 0, BAR * 4), note("b", 64, 0, BAR * 4)]);
        let mut plan = mk(&p0, 0, 0.0, 0);
        let events = Run::until(2.0)
            .each(|now, p, _| {
                (now >= 1.0).then(|| {
                    if delete_track { Project { tracks: vec![], ..p.clone() } } else { with_notes(p, vec![]) }
                })
            })
            .go(&mut plan, &p0);
        let off = offs(&events);
        assert_eq!(off.len(), 2);
        for o in off {
            assert!(o.0 >= 1.0 - 1e-9 && o.0 < 1.1, "{}", o.0);
        }
        assert_eq!(plan.active_count(), 0);
    }
}

#[test]
fn shortening_a_sounding_note_ends_it_and_lengthening_extends_it() {
    let p0 = project(vec![note("a", 60, 0, BAR * 4), note("b", 62, 0, 960)]);
    let mut edited = false;
    let events = Run::until(6.0)
        .each(|now, p, _| {
            if now < 0.2 || edited {
                return None;
            }
            edited = true;
            Some(with_notes(p, vec![note("a", 60, 0, 3 * PPQ64), note("b", 62, 0, 4 * PPQ64)]))
        })
        .go(&mut mk(&p0, 0, 0.0, 0), &p0);
    let off = |id: &str| offs(&events).into_iter().find(|e| e.1 == id).unwrap().0;
    assert_close(off("a"), at(3 * PPQ64), 1e-9); // 1.5 s
    assert_close(off("b"), at(4 * PPQ64), 1e-9); // 2 s: it was due at 0.5 s but was lengthened first
}

#[test]
fn a_note_shortened_to_end_in_the_past_releases_immediately_never_before_it_started() {
    let p0 = project(vec![note("a", 60, 3000, BAR)]);
    let events = Run::until(6.0)
        .each(|now, p, _| (now >= 2.0).then(|| with_notes(p, vec![note("a", 60, 3000, 10)])))
        .go(&mut mk(&p0, 0, 0.0, 0), &p0);
    let off = offs(&events);
    assert_eq!(off.len(), 1);
    assert!(off[0].0 >= 2.0 - 1e-9);
    assert!(off[0].0 > ons(&events)[0].0);
}

#[test]
fn same_pitch_back_to_back_on_a_track_retriggers_with_off_before_on() {
    let p = project(vec![note("a", 60, 0, 960), note("b", 60, 480, 480)]);
    let events = Run::until(3.0).go(&mut mk(&p, 0, 0.0, 0), &p);
    let seq: Vec<String> = events
        .iter()
        .map(|e| match e {
            PlanEvent::NoteOn { note_id, .. } => format!("on:{note_id}"),
            PlanEvent::NoteOff { note_id, .. } => format!("off:{note_id}"),
            PlanEvent::Click { .. } => "click".to_owned(),
        })
        .collect();
    assert_eq!(seq, ["on:a", "off:a", "on:b", "off:b"]);
    assert_close(events[1].time().0, events[2].time().0, 1e-12);
}

#[test]
fn fuzz_any_sequence_of_edits_leaves_nothing_stuck_and_never_double_triggers() {
    for seed in 1..=25u64 {
        let mut rng = Lcg(seed * 9973);
        let mut p = Project {
            length_bars: 4,
            loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 2 },
            ..project(vec![])
        };
        let mut plan = mk(&p, 0, 0.0, 0);
        let mut events = Vec::new();
        let mut id = 0;
        let mut i = 0;
        while f64::from(i) * STEP < 20.0 {
            let now = f64::from(i) * STEP;
            if rng.below(3) == 0 {
                let mut notes = p.tracks[0].notes.clone();
                let action = rng.below(5);
                if action <= 1 || notes.is_empty() {
                    let pitch = 55 + rng.below(4) as u8;
                    let start = rng.below(BAR * 4 - 100);
                    notes.push(note(&format!("n{id}"), pitch, start, 1 + rng.below(BAR)));
                    id += 1;
                } else if action == 2 {
                    notes.remove(rng.below(notes.len() as u64) as usize);
                } else {
                    let k = rng.below(notes.len() as u64) as usize;
                    if action == 3 {
                        notes[k].duration = Ticks(1 + rng.below(2000));
                    } else {
                        notes[k].start = Ticks(rng.below(BAR * 4 - 100));
                    }
                }
                p = with_notes(&p, notes);
                if rng.below(20) == 0 {
                    p.tempo = 60.0 + rng.below(120) as f64;
                }
                if rng.below(30) == 0 {
                    p.loop_region.enabled = !p.loop_region.enabled;
                }
            }
            events.extend(plan.advance(Seconds(now + LOOKAHEAD), Seconds(now), &p, false));
            i += 1;
        }
        // Let it run out with the loop off: everything must end up released.
        p.loop_region.enabled = false;
        let mut now = 20.0;
        for _ in 0..4000 {
            if plan.ended() {
                break;
            }
            events.extend(plan.advance(Seconds(now + LOOKAHEAD), Seconds(now), &p, false));
            now += STEP;
        }
        assert!(plan.ended(), "seed {seed}");
        assert_eq!(plan.active_count(), 0, "seed {seed}");
        // In dispatch order the stream per pitch alternates on and off, and a release is never earlier
        // than its attack.
        let mut state: [Option<f64>; 128] = [None; 128];
        for e in &events {
            match e {
                PlanEvent::NoteOn { time, pitch, .. } => {
                    let slot = &mut state[usize::from(*pitch)];
                    assert!(slot.is_none(), "seed {seed}: double on {pitch} at {}", time.0);
                    *slot = Some(time.0);
                }
                PlanEvent::NoteOff { time, pitch, .. } => {
                    let on = state[usize::from(*pitch)].take();
                    let on = on.unwrap_or_else(|| panic!("seed {seed}: stray off {pitch} at {}", time.0));
                    assert!(time.0 >= on, "seed {seed}: off before on for {pitch}");
                }
                PlanEvent::Click { .. } => {}
            }
        }
        assert!(state.iter().all(Option::is_none), "seed {seed}");
    }
}

// Tempo change while playing.

#[test]
fn a_tempo_change_applies_from_the_first_unscheduled_event_with_a_continuous_timeline() {
    let notes: Vec<Note> = (0..40).map(|i| note(&format!("n{i}"), 60, i * PPQ64, 100)).collect();
    let p = project(notes);
    let mut plan = mk(&p, 0, 0.0, 0);
    let mut samples: Vec<(f64, f64)> = Vec::new();
    let events = Run::until(30.0)
        .each(|now, q, plan| {
            samples.push((now, plan.position_at(Seconds(now)).tick));
            (now >= 4.0).then(|| Project { tempo: 240.0, ..q.clone() })
        })
        .go(&mut plan, &p);
    let t: Vec<f64> = ons(&events).iter().map(|e| e.0).collect();
    assert_eq!(t.len(), 40);
    // Spacing is 0.5 s at 120 BPM and 0.25 s at 240: one blended gap at the change, no gap or overlap.
    let gaps_ns: Vec<i64> = t.windows(2).map(|w| ((w[1] - w[0]) * 1e9).round() as i64).collect();
    let change = gaps_ns.iter().position(|&g| g != 500_000_000).unwrap();
    assert!(change > 6, "events inside the 100 ms lookahead keep the old tempo");
    assert!(change < 10);
    assert!((250_000_000..=500_000_000).contains(&gaps_ns[change]));
    assert!(gaps_ns[change + 1..].iter().all(|&g| g == 250_000_000));
    // The reported position is monotonic and consistent with the note times on both sides of the change.
    for w in samples.windows(2) {
        assert!(w[1].1 >= w[0].1);
    }
    let near = |time: f64| *samples.iter().find(|s| s.0 >= time).unwrap();
    let ppq = f64::from(PPQ);
    assert!(near(t[2]).1 > 2.0 * ppq - 60.0);
    assert!(near(t[2]).1 < 2.0 * ppq + 60.0 + 0.025 * 1920.0);
    let late = near(t[30] + 0.01);
    assert!((late.1 - (30.0 * ppq + (late.0 - t[30]) * 3840.0)).abs() < 3840.0 * 0.03);
}

#[test]
fn repeated_tempo_changes_keep_the_position_moving_forward_between_loop_wraps() {
    let p0 =
        Project { loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 2 }, ..project(vec![]) };
    let mut plan = mk(&p0, 0, 0.0, 0);
    let mut last = -1.0;
    let mut wraps = 0;
    Run::until(20.0)
        .each(|now, q, plan| {
            let tick = plan.position_at(Seconds(now)).tick;
            if tick < last {
                wraps += 1;
                // Only a loop wrap may go backwards.
                assert!(last > (BAR * 2) as f64 - f64::from(PPQ) / 2.0, "{last} -> {tick}");
            }
            last = tick;
            Some(Project { tempo: 80.0 + (((now * 3.0).floor() * 7.0) % 120.0), ..q.clone() })
        })
        .go(&mut plan, &p0);
    assert!(wraps > 1);
}
