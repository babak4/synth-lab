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
//! `Box<dyn TransportDriver>`, the app keeps another to call [`SeqTransport::update`] (project and
//! track slots). [`SeqTransport::pump`] feeds events
//! [`LOOKAHEAD_S`](synth_dsp::sequencer::LOOKAHEAD_S) ahead and reports `Playing` / `Ended`. UI
//! frames stop while the window is hidden, so a thread of its own calls it
//! ([`SeqTransport::spawn_feeder`]) every [`FEED_EVERY`], far shorter than the lookahead, and the
//! audio side never runs dry.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use synth_core::contracts::{ListenerId, Project, SampleTime, Seconds, Ticks, TrackSlot};
use synth_core::sequencer_plan::{PlanStart, SequencerPlan};
use synth_core::transport::{DriverEvent, DriverListener, TransportDriver};
use synth_dsp::sequencer::{START_LEAD_S, SequencerFeed};

use crate::bridge::Controller;
use crate::shared::Shared;

/// How often the feeder thread pumps while playing.
pub const FEED_EVERY: Duration = Duration::from_millis(10);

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
    /// Signalled (with `inner`) when a plan begins or the feeder is told to stop.
    wake: Arc<Condvar>,
}

/// The running feeder thread (see [`SeqTransport::spawn_feeder`]). Dropping it stops and joins
/// the thread.
#[derive(Debug)]
pub struct Feeder {
    transport: SeqTransport,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Feeder {
    fn drop(&mut self) {
        {
            // Under the lock, so the thread cannot be between its check and its wait.
            let _inner = self.transport.lock();
            self.stop.store(true, Ordering::Relaxed);
            self.transport.wake.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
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
            wake: Arc::default(),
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

    /// Starts a thread that pumps while a plan runs and sleeps while stopped, until the returned
    /// guard is dropped.
    pub fn spawn_feeder(&self) -> Feeder {
        let transport = self.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("synth-seq-feeder".into())
            .spawn(move || transport.feed_until(&stopped))
            .expect("could not start the sequencer feeder thread");
        Feeder { transport: self.clone(), stop, thread: Some(thread) }
    }

    fn feed_until(&self, stop: &AtomicBool) {
        let mut inner = self.lock();
        while !stop.load(Ordering::Relaxed) {
            inner = if inner.feed.playing() {
                inner.pump();
                let waited = self.wake.wait_timeout(inner, FEED_EVERY);
                waited.unwrap_or_else(PoisonError::into_inner).0
            } else {
                self.wake.wait(inner).unwrap_or_else(PoisonError::into_inner)
            };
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
    /// the end of the count-in (`Playing`) and the song end (`Ended`) to the listeners. Safe to
    /// call from any thread. Listeners run under the driver's lock, so they must not call back
    /// into it (the transport store's listener only queues the event).
    pub fn pump(&self) {
        self.lock().pump();
    }
}

impl Inner {
    fn pump(&mut self) {
        if !self.feed.playing() {
            return;
        }
        let graph = self.controller.shared();
        let same_graph = match (&graph, &self.graph) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_graph {
            // A new device: its clock and queues start afresh, so start again where we were, with
            // the whole count-in if it had not finished.
            if self.in_count_in {
                self.begin(self.from_tick, true);
            } else {
                self.begin(self.last_tick, false);
            }
            return;
        }
        self.feed_ahead();
        let now = self.now_frame();
        let tempo = self.project.tempo;
        let Some(head) = self.feed.playhead(now, tempo) else { return };
        self.last_tick = head.tick;
        let mut events = Vec::new();
        if self.in_count_in && !head.count_in {
            self.in_count_in = false;
            events.push(DriverEvent::Playing);
        }
        if self.feed.finished_at(now) {
            // The plan released every note at the song end; nothing is left to silence.
            self.feed.set_plan(None);
            self.from_tick = 0.0;
            self.last_tick = 0.0;
            events.push(DriverEvent::Ended);
        }
        for e in events {
            for (_, listener) in &mut self.listeners {
                listener(e);
            }
        }
    }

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
        self.wake.notify_all();
    }

    fn seek(&mut self, tick: Ticks) {
        let mut inner = self.lock();
        if !inner.feed.playing() {
            return;
        }
        inner.silence();
        inner.begin(tick.0 as f64, false);
        self.wake.notify_all();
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
