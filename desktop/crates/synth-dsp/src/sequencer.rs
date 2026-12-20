//! Sequencer (ports `src/audio/sequencer.ts`, plan T5.2): plays a [`SequencerPlan`] sample-exactly.
//!
//! The pure plan (`synth_core::sequencer_plan`) reads the project, so its events carry string ids
//! and it allocates. The work is therefore split in two, as the R1 As-built note asks:
//!
//! - [`SequencerFeed`] (control side, may allocate): owns the plan, advances it a lookahead ahead
//!   of the audio clock, maps track ids to mixer slots and turns plan events into id-free
//!   [`SeqEvent`]s on sample frames.
//! - [`Sequencer`] (audio side, never allocates after `new`): a fixed-capacity, frame-ordered event
//!   queue. Each block it hands the events due in that block to a [`NoteSink`] at their exact frame,
//!   triggers metronome clicks, and remembers which notes are sounding so that a stop, seek or plan
//!   swap ([`Sequencer::silence`]) releases exactly those and nothing is left stuck.
//!
//! [`SequencerDriver`] glues both together for offline rendering and tests (and is the shape the
//! real-time host follows, with the queue fed through a ring buffer).
//!
//! Every frame is `round(plan_time * sample_rate)`, and the plan computes each time from an exact
//! tick anchor, so however long a loop runs no error accumulates.

use synth_core::contracts::{MAX_TRACKS, Project, SampleTime, Seconds, Ticks};
use synth_core::sequencer_plan::{PlanEvent, PlanPosition, PlanStart, SequencerPlan};
use synth_core::transport::seconds_per_tick;

use crate::metronome::Metronome;

/// Seconds of events handed to the audio side ahead of the clock (as the JS sequencer).
pub const LOOKAHEAD_S: f64 = 0.1;
/// Gap between pressing play and the first event (as the JS sequencer).
pub const START_LEAD_S: f64 = 0.05;
/// Events the audio-side queue holds. A 100 ms lookahead of 8 dense tracks is far below this.
pub const QUEUE_CAPACITY: usize = 4096;

/// What the sequencer drives: the per-track engines. `at` is the frame the event takes effect.
pub trait NoteSink {
    fn note_on(&mut self, track: usize, pitch: u8, velocity: u8, at: SampleTime);
    fn note_off(&mut self, track: usize, pitch: u8, at: SampleTime);
    fn all_notes_off(&mut self, track: usize, at: SampleTime);
}

/// An id-free event on a sample frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeqEventKind {
    NoteOn { track: u8, pitch: u8, velocity: u8 },
    NoteOff { track: u8, pitch: u8 },
    Click { accent: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeqEvent {
    pub frame: SampleTime,
    pub kind: SeqEventKind,
}

/// Audio-side sequencer: queue, dispatch, sounding-note tracking, metronome.
#[derive(Debug, Clone)]
pub struct Sequencer {
    queue: Vec<SeqEvent>,
    /// Bit `p % 64` of word `p / 64`: pitch `p` sounding on that track.
    sounding: [[u64; 2]; MAX_TRACKS],
    metronome: Metronome,
    dropped: usize,
}

impl Sequencer {
    pub fn new(sample_rate: f64) -> Self {
        Sequencer {
            queue: Vec::with_capacity(QUEUE_CAPACITY),
            sounding: [[0; 2]; MAX_TRACKS],
            metronome: Metronome::new(sample_rate),
            dropped: 0,
        }
    }

    /// Queue an event, keeping frame order (stable: equal frames keep push order, so a release pushed
    /// before an attack at the same frame stays first). Returns `false` and counts a drop when full.
    pub fn push(&mut self, e: SeqEvent) -> bool {
        if self.queue.len() >= QUEUE_CAPACITY {
            self.dropped += 1;
            return false;
        }
        let at = self.queue.partition_point(|q| q.frame <= e.frame);
        self.queue.insert(at, e);
        true
    }

    /// Events refused because the queue was full (should stay 0).
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// Notes the sequencer has started and not released.
    pub fn sounding_count(&self) -> usize {
        self.sounding.iter().flatten().map(|w| w.count_ones() as usize).sum()
    }

    /// Dispatch every event due before `start + left.len()` (late ones at `start`), then add the
    /// metronome clicks into `left` and `right`.
    pub fn process(
        &mut self,
        start: SampleTime,
        left: &mut [f32],
        right: &mut [f32],
        sink: &mut impl NoteSink,
    ) {
        let end = start.0 + left.len() as u64;
        let due = self.queue.partition_point(|q| q.frame.0 < end);
        for i in 0..due {
            let e = self.queue[i];
            let at = SampleTime(e.frame.0.max(start.0));
            self.dispatch(e.kind, at, sink);
        }
        self.queue.drain(..due);
        self.metronome.process(left, right, start);
    }

    fn dispatch(&mut self, kind: SeqEventKind, at: SampleTime, sink: &mut impl NoteSink) {
        match kind {
            SeqEventKind::NoteOn { track, pitch, velocity } => {
                let (t, p) = (usize::from(track), usize::from(pitch & 127));
                if t < MAX_TRACKS {
                    self.sounding[t][p / 64] |= 1 << (p % 64);
                    sink.note_on(t, pitch, velocity, at);
                }
            }
            SeqEventKind::NoteOff { track, pitch } => {
                let (t, p) = (usize::from(track), usize::from(pitch & 127));
                if t < MAX_TRACKS {
                    self.sounding[t][p / 64] &= !(1 << (p % 64));
                    sink.note_off(t, pitch, at);
                }
            }
            SeqEventKind::Click { accent } => self.metronome.trigger(at, accent),
        }
    }

    /// Stop, seek or plan swap: drop every pending event, cancel clicks, and release every note the
    /// sequencer started at `at`. Live keyboard notes on the same engines are not touched.
    pub fn silence(&mut self, at: SampleTime, sink: &mut impl NoteSink) {
        self.queue.clear();
        self.metronome.cancel_all();
        for (t, words) in self.sounding.iter_mut().enumerate() {
            for (w, bits) in words.iter_mut().enumerate() {
                while *bits != 0 {
                    let b = bits.trailing_zeros();
                    *bits &= *bits - 1;
                    sink.note_off(t, (w * 64) as u8 + b as u8, at);
                }
            }
        }
    }
}

/// The playhead as heard at some frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playhead {
    /// Song position in ticks (fractional). During the count-in this is the start position.
    pub tick: f64,
    /// The same position in seconds at the project tempo.
    pub seconds: f64,
    pub count_in: bool,
    pub ended: bool,
}

/// Control-side half: advances the plan and converts its events to frames and slots.
#[derive(Debug, Clone)]
pub struct SequencerFeed {
    plan: Option<SequencerPlan>,
    sample_rate: f64,
    lookahead: f64,
}

impl SequencerFeed {
    pub fn new(sample_rate: f64) -> Self {
        SequencerFeed { plan: None, sample_rate, lookahead: LOOKAHEAD_S }
    }

    /// Replace the plan (start, seek). The audio side must be silenced at the same time
    /// (see [`SequencerDriver::set_plan`]).
    pub fn set_plan(&mut self, plan: Option<SequencerPlan>) {
        self.plan = plan;
    }

    pub fn plan(&self) -> Option<&SequencerPlan> {
        self.plan.as_ref()
    }

    pub fn playing(&self) -> bool {
        self.plan.is_some()
    }

    /// Advance the plan to `now + LOOKAHEAD_S` and emit the new events. `slot_of` maps a track id to
    /// its mixer slot; events for unknown tracks are dropped.
    pub fn pump(
        &mut self,
        now: SampleTime,
        project: &Project,
        metronome: bool,
        slot_of: impl Fn(&str) -> Option<usize>,
        mut emit: impl FnMut(SeqEvent),
    ) {
        let Some(plan) = self.plan.as_mut() else { return };
        let now_s = now.to_seconds(self.sample_rate);
        let events = plan.advance(Seconds(now_s.0 + self.lookahead), now_s, project, metronome);
        let sr = self.sample_rate;
        let slot = |id: &str| slot_of(id).filter(|&s| s < MAX_TRACKS).map(|s| s as u8);
        for e in events {
            let frame = e.time().to_samples(sr);
            let kind = match e {
                PlanEvent::NoteOn { track_id, pitch, velocity, .. } => {
                    let Some(track) = slot(&track_id) else { continue };
                    SeqEventKind::NoteOn { track, pitch, velocity }
                }
                PlanEvent::NoteOff { track_id, pitch, .. } => {
                    let Some(track) = slot(&track_id) else { continue };
                    SeqEventKind::NoteOff { track, pitch }
                }
                PlanEvent::Click { accent, .. } => SeqEventKind::Click { accent },
            };
            emit(SeqEvent { frame, kind });
        }
    }

    /// The playhead at frame `at`, or `None` when stopped.
    pub fn playhead(&self, at: SampleTime, tempo: f64) -> Option<Playhead> {
        let plan = self.plan.as_ref()?;
        let PlanPosition { tick, count_in, ended } = plan.position_at(at.to_seconds(self.sample_rate));
        Some(Playhead { tick, seconds: tick * seconds_per_tick(tempo), count_in, ended })
    }

    /// The song has ended and its end has been reached by frame `at`.
    pub fn finished_at(&self, at: SampleTime) -> bool {
        self.plan.as_ref().is_some_and(|p| p.ended() && at.to_seconds(self.sample_rate).0 >= p.end_time().0)
    }
}

/// Feed and audio side together, driven block by block (offline render and tests).
#[derive(Debug, Clone)]
pub struct SequencerDriver {
    pub feed: SequencerFeed,
    pub seq: Sequencer,
    sample_rate: f64,
}

impl SequencerDriver {
    pub fn new(sample_rate: f64) -> Self {
        SequencerDriver {
            feed: SequencerFeed::new(sample_rate),
            seq: Sequencer::new(sample_rate),
            sample_rate,
        }
    }

    /// Start playing at `from` (song ticks), `START_LEAD_S` after frame `now`, with an optional
    /// one-bar count-in. Anything the previous plan left sounding is released at `now`.
    pub fn start(
        &mut self,
        now: SampleTime,
        from: Ticks,
        count_in: bool,
        project: &Project,
        sink: &mut impl NoteSink,
    ) {
        let start = PlanStart {
            from_tick: from,
            start_time: Seconds(now.to_seconds(self.sample_rate).0 + START_LEAD_S),
            count_in_ticks: if count_in { project.time_signature.ticks_per_bar() } else { Ticks(0) },
            tempo: project.tempo,
        };
        self.set_plan(Some(SequencerPlan::new(start)), now, sink);
    }

    /// Swap in another plan (or `None` to stop) at frame `at`: pending events of the old plan are
    /// dropped and its sounding notes released, so nothing sticks.
    pub fn set_plan(&mut self, plan: Option<SequencerPlan>, at: SampleTime, sink: &mut impl NoteSink) {
        self.seq.silence(at, sink);
        self.feed.set_plan(plan);
    }

    pub fn stop(&mut self, at: SampleTime, sink: &mut impl NoteSink) {
        self.set_plan(None, at, sink);
    }

    /// One block: advance the plan, then dispatch the block's events and add its clicks to `left` and
    /// `right`. Drops the plan once the song end has been reached. Returns `true` while playing.
    #[allow(clippy::too_many_arguments)]
    pub fn process_block(
        &mut self,
        start: SampleTime,
        left: &mut [f32],
        right: &mut [f32],
        project: &Project,
        metronome: bool,
        slot_of: impl Fn(&str) -> Option<usize>,
        sink: &mut impl NoteSink,
    ) -> bool {
        let seq = &mut self.seq;
        self.feed.pump(start, project, metronome, slot_of, |e| {
            seq.push(e);
        });
        self.seq.process(start, left, right, sink);
        let end = SampleTime(start.0 + left.len() as u64);
        if self.feed.finished_at(end) && self.seq.pending() == 0 {
            self.feed.set_plan(None);
        }
        self.feed.playing()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use synth_core::contracts::{LoopRegion, Note, PPQ, Patch, Track};

    const SR: f64 = 48_000.0;
    const BLOCK: usize = 128;
    const BAR: u64 = PPQ as u64 * 4;
    const SIXTEENTH: u64 = PPQ as u64 / 4;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ev {
        On(usize, u8, u64),
        Off(usize, u8, u64),
        AllOff(usize),
    }

    /// Records every call and checks the engine-side invariant: an attack never lands on a pitch the
    /// sequencer still holds (retriggers come as off then on), and a release always has a note.
    #[derive(Default)]
    struct Rec {
        events: Vec<Ev>,
        held: Vec<(usize, u8)>,
    }

    impl NoteSink for Rec {
        fn note_on(&mut self, track: usize, pitch: u8, _velocity: u8, at: SampleTime) {
            assert!(!self.held.contains(&(track, pitch)), "double note-on {track}:{pitch} at {}", at.0);
            self.held.push((track, pitch));
            self.events.push(Ev::On(track, pitch, at.0));
        }
        fn note_off(&mut self, track: usize, pitch: u8, at: SampleTime) {
            let i = self.held.iter().position(|&h| h == (track, pitch));
            assert!(i.is_some(), "note-off without a note {track}:{pitch} at {}", at.0);
            self.held.swap_remove(i.unwrap_or(0));
            self.events.push(Ev::Off(track, pitch, at.0));
        }
        fn all_notes_off(&mut self, track: usize, _at: SampleTime) {
            self.held.retain(|h| h.0 != track);
            self.events.push(Ev::AllOff(track));
        }
    }

    impl Rec {
        fn ons(&self) -> Vec<(usize, u8, u64)> {
            self.events
                .iter()
                .filter_map(|e| if let Ev::On(t, p, f) = *e { Some((t, p, f)) } else { None })
                .collect()
        }
        fn offs(&self) -> Vec<(usize, u8, u64)> {
            self.events
                .iter()
                .filter_map(|e| if let Ev::Off(t, p, f) = *e { Some((t, p, f)) } else { None })
                .collect()
        }
    }

    fn note(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
        Note { id: id.to_owned(), pitch, start: Ticks(start), duration: Ticks(duration), velocity: 100 }
    }

    fn project(tracks: Vec<Vec<Note>>, bars: u32, loop_region: Option<(u32, u32)>) -> Project {
        let tracks = tracks
            .into_iter()
            .enumerate()
            .map(|(i, notes)| Track { id: format!("t{i}"), notes, ..Track::new(i, Patch::default()) })
            .collect();
        let (enabled, start_bar, end_bar) = loop_region.map_or((false, 0, bars), |(s, e)| (true, s, e));
        Project {
            tracks,
            length_bars: bars,
            loop_region: LoopRegion { enabled, start_bar, end_bar },
            ..Project::default()
        }
    }

    fn slot(id: &str) -> Option<usize> {
        id.strip_prefix('t').and_then(|n| n.parse().ok())
    }

    fn sixteenths(bars: u64, pitch: u8) -> Vec<Note> {
        (0..bars * 16).map(|k| note(&format!("n{k}"), pitch, k * SIXTEENTH, SIXTEENTH / 2)).collect()
    }

    /// Drive the sequencer block by block from frame `from` to `to`; returns the clicks buffer.
    fn drive(
        d: &mut SequencerDriver,
        p: &Project,
        metronome: bool,
        from: u64,
        to: u64,
        sink: &mut Rec,
    ) -> Vec<f32> {
        let mut l = vec![0.0; (to - from) as usize];
        let mut r = vec![0.0; l.len()];
        for (i, (bl, br)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
            d.process_block(SampleTime(from + (i * BLOCK) as u64), bl, br, p, metronome, slot, sink);
        }
        l
    }

    #[test]
    fn sixteen_bars_of_sixteenths_at_120_bpm_start_on_the_exact_sample() {
        let p = project(vec![sixteenths(16, 60)], 16, None);
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        drive(&mut d, &p, false, 0, (34.0 * SR) as u64, &mut rec);
        // START_LEAD 50 ms = 2400 frames; a sixteenth at 120 BPM is 125 ms = 6000 frames.
        let ons = rec.ons();
        assert_eq!(ons.len(), 256);
        for (k, &(t, pitch, f)) in ons.iter().enumerate() {
            assert_eq!((t, pitch, f), (0, 60, 2400 + 6000 * k as u64), "note {k}");
        }
        let offs = rec.offs();
        assert_eq!(offs.len(), 256);
        for (k, &(_, _, f)) in offs.iter().enumerate() {
            assert_eq!(f, 2400 + 6000 * k as u64 + 3000);
        }
        // The song ended: the plan is gone and nothing is held.
        assert!(!d.feed.playing());
        assert!(rec.held.is_empty() && d.seq.sounding_count() == 0);
    }

    /// `round(sr * (lead + u * 60 / (bpm * PPQ)))` in exact integer arithmetic.
    fn exact_frame(u: u64, sr: u64, bpm: u64, lead_frames: u64) -> u64 {
        let num = u128::from(u) * 60 * u128::from(sr);
        let den = u128::from(bpm) * u128::from(PPQ);
        lead_frames + u64::try_from((2 * num + den) / (2 * den)).unwrap()
    }

    #[test]
    fn thirty_minutes_of_looping_lands_every_event_on_its_exact_frame() {
        // 97 BPM at 44.1 kHz: a sixteenth is 6818.04... frames, so any accumulated error would show.
        let sr = 44_100u64;
        let mut p = project(vec![sixteenths(1, 64)], 4, Some((0, 1)));
        p.tempo = 97.0;
        let mut d = SequencerDriver::new(sr as f64);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        let total = 30 * 60 * sr;
        let mut l = [0.0; BLOCK];
        let mut r = [0.0; BLOCK];
        let mut start = 0;
        while start < total {
            d.process_block(SampleTime(start), &mut l, &mut r, &p, false, slot, &mut rec);
            start += BLOCK as u64;
        }
        let lead = 2205; // 50 ms at 44.1 kHz
        let ons = rec.ons();
        let expected = (0..u64::MAX)
            .map(|k: u64| exact_frame(k * SIXTEENTH, sr, 97, lead))
            .take_while(|&f| f < total)
            .count();
        assert_eq!(ons.len(), expected, "no lost or doubled notes");
        for (k, &(_, _, f)) in ons.iter().enumerate() {
            assert_eq!(f, exact_frame(k as u64 * SIXTEENTH, sr, 97, lead), "note {k}");
        }
        for (k, &(_, _, f)) in rec.offs().iter().enumerate() {
            assert_eq!(f, exact_frame(k as u64 * SIXTEENTH + SIXTEENTH / 2, sr, 97, lead), "release {k}");
        }
        assert_eq!(d.seq.dropped(), 0);
    }

    #[test]
    fn the_loop_point_neither_doubles_nor_misses_and_cuts_a_spanning_note() {
        // Loop bars 1..3. Notes at the loop start, on the last sixteenth, and one spanning the end.
        let notes = vec![
            note("first", 60, BAR, SIXTEENTH),
            note("last", 62, 3 * BAR - SIXTEENTH, SIXTEENTH),
            note("span", 64, 3 * BAR - 2 * SIXTEENTH, BAR),
        ];
        let p = project(vec![notes], 8, Some((1, 3)));
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(BAR), false, &p, &mut rec);
        // Loop length 2 bars = 4 s = 192000 frames; run 5 passes.
        let pass = 192_000u64;
        drive(&mut d, &p, false, 0, 2400 + 5 * pass, &mut rec);
        let frame = |tick: u64| 2400 + (tick - BAR) * 25; // 25 frames per tick at 120 BPM / 48 kHz
        for (pitch, tick) in [(60, BAR), (62, 3 * BAR - SIXTEENTH), (64, 3 * BAR - 2 * SIXTEENTH)] {
            let ons: Vec<u64> = rec.ons().into_iter().filter(|e| e.1 == pitch).map(|e| e.2).collect();
            let want: Vec<u64> = (0..5).map(|k| frame(tick) + k * pass).collect();
            assert_eq!(ons, want, "pitch {pitch}");
        }
        // The spanning note is released at the loop end on every pass.
        let span_offs: Vec<u64> = rec.offs().into_iter().filter(|e| e.1 == 64).map(|e| e.2).collect();
        assert_eq!(span_offs[..4], (1..5).map(|k| 2400 + k * pass).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn plan_swaps_never_leave_stuck_notes() {
        // Two tracks of long overlapping notes; seek to pseudo-random positions at random blocks.
        let long = |pitch: u8| -> Vec<Note> {
            (0..32)
                .map(|k| {
                    note(
                        &format!("n{k}{pitch}"),
                        pitch + (k % 5) as u8,
                        k * u64::from(PPQ),
                        3 * u64::from(PPQ),
                    )
                })
                .collect()
        };
        let p = project(vec![long(48), long(60)], 8, Some((0, 4)));
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        let mut swaps = 0;
        for b in 0..20_000u64 {
            let at = SampleTime(b * BLOCK as u64);
            if rand(97) == 0 {
                let from = Ticks(rand(8 * BAR));
                d.start(at, from, rand(4) == 0, &p, &mut rec);
                swaps += 1;
                assert!(rec.held.is_empty(), "a swap left notes held");
            }
            d.process_block(at, &mut l, &mut r, &p, true, slot, &mut rec);
        }
        assert!(swaps > 100);
        assert_ne!(rec.ons(), vec![]);
        d.stop(SampleTime(20_000 * BLOCK as u64), &mut rec);
        assert!(rec.held.is_empty() && d.seq.sounding_count() == 0 && d.seq.pending() == 0);
    }

    #[test]
    fn count_in_is_one_bar_of_clicks_with_an_accented_downbeat_then_the_notes() {
        let p = project(vec![vec![note("a", 60, 0, SIXTEENTH)]], 2, None);
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), true, &p, &mut rec);
        assert_eq!(d.feed.playhead(SampleTime(0), p.tempo).map(|h| h.count_in), Some(true));
        let clicks = drive(&mut d, &p, false, 0, 2400 + 2 * 24_000 * 4, &mut rec);
        // Clicks every half second from 50 ms; the downbeat louder.
        let peaks: Vec<f64> = (0..4)
            .map(|k| crate::measure::peak(&clicks[2400 + k * 24_000..2400 + k * 24_000 + 2400]))
            .collect();
        assert!(
            (peaks[0] - 0.5).abs() < 0.02 && peaks[1..].iter().all(|&x| (x - 0.3).abs() < 0.02),
            "{peaks:?}"
        );
        for k in 0..4 {
            let f = 2400 + k * 24_000;
            assert!(clicks[f - 50..=f].iter().all(|&s| s == 0.0), "click {k} early");
        }
        // Metronome off: no clicks after the count-in.
        assert_eq!(crate::measure::peak(&clicks[2400 + 96_000..]), 0.0);
        assert_eq!(rec.ons(), vec![(0, 60, 2400 + 96_000)]);
        let head = d.feed.playhead(SampleTime(2400 + 96_000 + 24_000), p.tempo);
        // Song ended after 2 bars (at frame 2400 + 4 s count-in... the plan is dropped by now).
        assert!(head.is_none_or(|h| !h.count_in));
    }

    #[test]
    fn playhead_reports_ticks_and_seconds_and_wraps_with_the_loop() {
        let p = project(vec![vec![]], 8, Some((0, 1)));
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        // Read near the clock, as the UI does (the plan forgets anchors older than PRUNE_GRACE_S).
        drive(&mut d, &p, false, 0, 2400 + 48_000, &mut rec);
        // 1 s after the start: half a bar (1920 ticks, 1 s).
        let h = d.feed.playhead(SampleTime(2400 + 48_000), p.tempo).unwrap();
        assert!((h.tick - 1920.0).abs() < 1e-6 && (h.seconds - 1.0).abs() < 1e-9 && !h.count_in, "{h:?}");
        // 2.5 s after the start: wrapped once, a quarter bar in.
        drive(&mut d, &p, false, 2400 + 48_000, 2400 + 120_000, &mut rec);
        let h = d.feed.playhead(SampleTime(2400 + 120_000), p.tempo).unwrap();
        assert!((h.tick - 960.0).abs() < 1e-6);
    }

    #[test]
    fn stop_releases_sounding_notes_at_once_and_cancels_pending_clicks() {
        let p = project(vec![vec![note("a", 60, 0, 4 * BAR)], vec![note("b", 67, 0, 4 * BAR)]], 4, None);
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        drive(&mut d, &p, true, 0, 23_936, &mut rec);
        assert_eq!(d.seq.sounding_count(), 2);
        // The click at 24400 is already queued (within the lookahead).
        assert!(d.seq.pending() > 0);
        d.stop(SampleTime(23_936), &mut rec);
        let mut offs = rec.offs();
        offs.sort_unstable();
        assert_eq!(offs, vec![(0, 60, 23_936), (1, 67, 23_936)]);
        let after = drive(&mut d, &p, true, 23_936, 48_000, &mut rec);
        assert!(after.iter().all(|&s| s == 0.0));
        assert_eq!(rec.ons().len(), 2);
    }

    #[test]
    fn events_for_tracks_without_a_slot_are_dropped() {
        let mut p = project(vec![vec![note("a", 60, 0, SIXTEENTH)]], 1, None);
        p.tracks[0].id = "unknown".into();
        let mut d = SequencerDriver::new(SR);
        let mut rec = Rec::default();
        d.start(SampleTime(0), Ticks(0), false, &p, &mut rec);
        drive(&mut d, &p, false, 0, 48_000, &mut rec);
        assert_eq!(rec.events, vec![]);
    }

    #[test]
    fn the_queue_keeps_frame_order_and_push_order_at_one_frame() {
        let mut s = Sequencer::new(SR);
        let on = |f, pitch| SeqEvent {
            frame: SampleTime(f),
            kind: SeqEventKind::NoteOn { track: 0, pitch, velocity: 9 },
        };
        let off =
            |f, pitch| SeqEvent { frame: SampleTime(f), kind: SeqEventKind::NoteOff { track: 0, pitch } };
        // Pushed out of order; a release pushed before an attack at the same frame stays first.
        s.push(off(300, 60));
        s.push(on(300, 60));
        s.push(on(10, 60));
        let mut rec = Rec::default();
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        s.process(SampleTime(0), &mut l, &mut r, &mut rec);
        assert_eq!(rec.events, vec![Ev::On(0, 60, 10)]);
        s.process(SampleTime(256), &mut l, &mut r, &mut rec);
        assert_eq!(rec.events[1..], [Ev::Off(0, 60, 300), Ev::On(0, 60, 300)]);
        assert_eq!(s.sounding_count(), 1);
    }
}
