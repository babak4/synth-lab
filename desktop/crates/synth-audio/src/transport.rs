//! The real transport driver (plan R7.2): `synth_core::transport::TransportDriver` on the audio
//! host, as `src/audio/sequencer.ts` is in the web app.
//!
//! [`SeqTransport`] is the control side of the sequencer. It owns a [`SequencerFeed`] and a copy
//! of the project, and sends the feed's events to the audio-side sequencer through
//! [`Controller::send_seq`]; stop and seek go out as [`Controller::silence_seq`], which releases
//! exactly the notes the sequencer started. Nothing here runs on the audio thread, so the shared
//! state behind a `Mutex` is fine.
//!
//! It is a cheap handle (`Clone`): one clone goes into the `TransportStore` as its
//! `Box<dyn TransportDriver>`, the app keeps another to call, once per UI frame,
//! [`SeqTransport::update`] (project and track slots) and [`SeqTransport::pump`] (feeds events
//! [`LOOKAHEAD_S`](synth_dsp::sequencer::LOOKAHEAD_S) ahead and reports `Playing` / `Ended`).
//! A UI frame is far shorter than the lookahead, so the audio side never runs dry.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use synth_core::contracts::{ListenerId, Project, SampleTime, Seconds, Ticks, TrackSlot};
use synth_core::sequencer_plan::{PlanStart, SequencerPlan};
use synth_core::transport::{DriverEvent, DriverListener, TransportDriver};
use synth_dsp::sequencer::{START_LEAD_S, SequencerFeed};

use crate::bridge::Controller;
use crate::shared::Shared;

struct Inner {
    controller: Arc<Controller>,
    feed: SequencerFeed,
    /// The graph the current plan was started on; a new graph (device change) restarts the plan.
    graph: Option<Arc<Shared>>,
    project: Project,
    slots: Vec<(String, TrackSlot)>,
    metronome: bool,
    in_count_in: bool,
    /// Where the last start or seek began, and where the playhead rests when stopped.
    from_tick: f64,
    /// Last playhead seen by `pump`, to resume from after a device change.
    last_tick: f64,
    listeners: Vec<(ListenerId, DriverListener)>,
    next_listener: u64,
}

/// The sequencer's control side as a [`TransportDriver`]. See the module docs.
#[derive(Clone)]
pub struct SeqTransport {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for SeqTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("SeqTransport")
            .field("playing", &inner.feed.playing())
            .field("from_tick", &inner.from_tick)
            .field("metronome", &inner.metronome)
            .finish_non_exhaustive()
    }
}

impl SeqTransport {
    pub fn new(controller: Arc<Controller>) -> Self {
        let sample_rate = controller.sample_rate();
        SeqTransport {
            inner: Arc::new(Mutex::new(Inner {
                controller,
                feed: SequencerFeed::new(sample_rate),
                graph: None,
                project: Project::default(),
                slots: Vec::new(),
                metronome: false,
                in_count_in: false,
                from_tick: 0.0,
                last_tick: 0.0,
                listeners: Vec::new(),
                next_listener: 0,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The project to play and which engine slot each track id plays on. Call it every frame (it
    /// only copies when something changed); edits made while playing are picked up by the next
    /// [`pump`](Self::pump), as the plan reads the project each time.
    pub fn update(&self, project: &Project, slots: &[(String, TrackSlot)]) {
        let mut inner = self.lock();
        if inner.project != *project {
            inner.project.clone_from(project);
        }
        if inner.slots.as_slice() != slots {
            inner.slots = slots.to_vec();
        }
    }

    /// Whether metronome clicks play along with the song (the transport store's switch).
    pub fn set_metronome(&self, on: bool) {
        self.lock().metronome = on;
    }

    /// Whether a plan is running (count-in or playing).
    pub fn playing(&self) -> bool {
        self.lock().feed.playing()
    }

    /// One control-side pass: hand the audio side everything due within the lookahead, then report
    /// the end of the count-in (`Playing`) and the song end (`Ended`) to the listeners. Call it once
    /// per UI frame. Listeners run under the driver's lock, so they must not call back into it
    /// (the transport store's listener only queues the event).
    pub fn pump(&self) {
        let mut guard = self.lock();
        let inner = &mut *guard;
        if !inner.feed.playing() {
            return;
        }
        let graph = inner.controller.shared();
        let same_graph = match (&graph, &inner.graph) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_graph {
            // A new device: its clock and queues start afresh, so start again where we were.
            let at = inner.last_tick;
            inner.begin(at, false);
            return;
        }
        inner.feed_ahead();
        let now = inner.now_frame();
        let tempo = inner.project.tempo;
        let Some(head) = inner.feed.playhead(now, tempo) else { return };
        inner.last_tick = head.tick;
        let mut events = Vec::new();
        if inner.in_count_in && !head.count_in {
            inner.in_count_in = false;
            events.push(DriverEvent::Playing);
        }
        if inner.feed.finished_at(now) {
            // The plan released every note at the song end; nothing is left to silence.
            inner.feed.set_plan(None);
            inner.from_tick = 0.0;
            inner.last_tick = 0.0;
            events.push(DriverEvent::Ended);
        }
        for e in events {
            for (_, listener) in &mut inner.listeners {
                listener(e);
            }
        }
    }
}

impl Inner {
    fn now_frame(&self) -> SampleTime {
        SampleTime(self.controller.shared().map_or(0, |s| s.frames()))
    }

    fn begin(&mut self, from: f64, count_in: bool) {
        self.graph = self.controller.shared();
        let sample_rate = self.controller.sample_rate();
        let now = self.now_frame();
        self.from_tick = from;
        self.last_tick = from;
        self.in_count_in = count_in;
        let start = PlanStart {
            from_tick: Ticks(from.max(0.0).round() as u64),
            start_time: Seconds(now.to_seconds(sample_rate).0 + START_LEAD_S),
            count_in_ticks: if count_in { self.project.time_signature.ticks_per_bar() } else { Ticks(0) },
            tempo: self.project.tempo,
        };
        self.feed = SequencerFeed::new(sample_rate);
        self.feed.set_plan(Some(SequencerPlan::new(start)));
        self.feed_ahead();
    }

    fn feed_ahead(&mut self) {
        let now = self.now_frame();
        let Inner { controller, feed, project, slots, metronome, .. } = self;
        let slot_of = |id: &str| slots.iter().find(|s| s.0 == id).map(|s| usize::from(s.1.0));
        feed.pump(now, project, *metronome, slot_of, |e| {
            controller.send_seq(e);
        });
    }

    fn silence(&mut self) {
        let now = self.now_frame();
        self.controller.silence_seq(now);
    }
}

impl TransportDriver for SeqTransport {
    fn start(&mut self, from_tick: Ticks, count_in: bool) {
        let mut inner = self.lock();
        if inner.feed.playing() {
            inner.feed.set_plan(None);
            inner.silence();
        }
        inner.begin(from_tick.0 as f64, count_in);
    }

    fn seek(&mut self, tick: Ticks) {
        let mut inner = self.lock();
        if !inner.feed.playing() {
            return;
        }
        inner.silence();
        inner.begin(tick.0 as f64, false);
    }

    fn stop(&mut self) {
        let mut inner = self.lock();
        if !inner.feed.playing() {
            return;
        }
        inner.feed.set_plan(None);
        inner.silence();
    }

    fn position_ticks(&self) -> f64 {
        let inner = self.lock();
        let now = inner.now_frame();
        inner.feed.playhead(now, inner.project.tempo).map_or(inner.from_tick, |p| p.tick)
    }

    fn on_event(&mut self, listener: DriverListener) -> ListenerId {
        let mut inner = self.lock();
        let id = ListenerId(inner.next_listener);
        inner.next_listener += 1;
        inner.listeners.push((id, listener));
        id
    }

    fn remove_listener(&mut self, id: ListenerId) {
        self.lock().listeners.retain(|(l, _)| *l != id);
    }
}
