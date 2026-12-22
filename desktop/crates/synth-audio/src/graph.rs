//! The audio-thread half (plan 3.3): drains the command queue, renders every track's engine into
//! one bus with a shared reverb hub, runs the master chain, and publishes the clock, meter, voice
//! states and scope samples.
//!
//! ```text
//!   Message queue ─► engines[slot].schedule (sample-accurate)    Seq events ─► Sequencer ─► engines
//!   per track: Engine::process_with_hub ─► bus ─► ReverbHub wet ─► metronome ─► MasterChain ─► device
//! ```
//!
//! Real-time safety: everything is allocated in [`AudioGraph::new`] (or on the UI thread and moved
//! in through the queue). The hub starts with a stopped convolver for every reverb size, so a send
//! attaching on the audio thread reuses one instead of building it. Replaced engines and patches
//! go back through the garbage queue. `tests/no_alloc_graph.rs` checks all of this.
//!
//! Voice states go to the UI through a [`ViewCell`](crate::view::ViewCell) in [`Shared`]: the
//! callback overwrites it once per callback and never waits for the reader.

use std::sync::Arc;
use std::time::Instant;

use rtrb::{Consumer, Producer};
use synth_core::contracts::{
    CommandKind, EngineCommand, EnvPosition, EnvStage, MAX_TRACKS, SampleTime, TrackSlot, VoiceState,
};
use synth_core::params::{PatchParams, ReverbSize};
use synth_dsp::allocator::POOL_SIZE;
use synth_dsp::effects::{Convolver, ReverbHub};
use synth_dsp::engine::{Engine, QUEUE_CAPACITY};
use synth_dsp::master::{DEFAULT_MASTER_DB, MasterChain};
use synth_dsp::process::{BLOCK, ProcessStereo};
use synth_dsp::sequencer::{NoteSink, Sequencer};

use crate::message::{Garbage, Message};
use crate::shared::Shared;

/// Messages the UI side can queue before the callback drains them.
pub const MESSAGE_CAPACITY: usize = 8192;
/// Replaced engines and patches waiting to be dropped on the UI thread.
pub const GARBAGE_CAPACITY: usize = 256;
/// Mono scope samples buffered for the UI's analyser (about 0.3 s at 48 kHz).
pub const SCOPE_CAPACITY: usize = 16_384;
/// Garbage held on the audio thread while the garbage queue is full.
const PARKED_CAPACITY: usize = 64;

pub const REVERB_SIZES: [ReverbSize; 3] = [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall];

/// One track as the UI sees it: its voices and LFO phase at the end of the latest callback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackView {
    pub active: bool,
    pub voices: [VoiceState; POOL_SIZE],
    pub voice_count: usize,
    pub lfo_phase: f64,
}

impl Default for TrackView {
    fn default() -> Self {
        let env = EnvPosition { stage: EnvStage::Attack, elapsed: 0.0, level: 0.0 };
        let idle =
            VoiceState { id: 0, pitch: 0, velocity: 0, held: false, amp: env, filter: env, lfo_phase: 0.0 };
        TrackView { active: false, voices: [idle; POOL_SIZE], voice_count: 0, lfo_phase: 0.0 }
    }
}

/// Every track slot's view, published once per callback.
pub type EngineView = [TrackView; MAX_TRACKS];

/// The UI-side ends of one graph's queues; see [`AudioGraph::new`].
#[derive(Debug)]
pub struct GraphLink {
    pub shared: Arc<Shared>,
    pub commands: Producer<Message>,
    pub garbage: Consumer<Garbage>,
    pub scope: Consumer<f32>,
}

/// The audio thread's state. Built on the UI thread, then moved into the device callback.
pub struct AudioGraph {
    sample_rate: f64,
    frame: u64,
    shared: Arc<Shared>,
    commands: Consumer<Message>,
    garbage: Producer<Garbage>,
    parked: Vec<Garbage>,
    view: EngineView,
    scope: Producer<f32>,
    engines: [Option<Box<Engine>>; MAX_TRACKS],
    active: [bool; MAX_TRACKS],
    hub: ReverbHub,
    master: MasterChain,
    sequencer: Sequencer,
    bus_l: [f32; BLOCK],
    bus_r: [f32; BLOCK],
    track_l: [f32; BLOCK],
    track_r: [f32; BLOCK],
}

impl std::fmt::Debug for AudioGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioGraph")
            .field("sample_rate", &self.sample_rate)
            .field("frame", &self.frame)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl AudioGraph {
    /// Builds a graph and the UI-side ends of its queues. Allocates (convolvers included); call it
    /// off the audio thread.
    pub fn new(sample_rate: f64) -> (AudioGraph, GraphLink) {
        let shared = Arc::new(Shared::new(sample_rate));
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(MESSAGE_CAPACITY);
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::new(GARBAGE_CAPACITY);
        let (scope_tx, scope_rx) = rtrb::RingBuffer::new(SCOPE_CAPACITY);
        let mut hub = ReverbHub::new(sample_rate);
        for size in REVERB_SIZES {
            let spare = hub.install(size, Box::new(Convolver::for_size(size, sample_rate)));
            debug_assert!(spare.is_none(), "a new hub has no convolvers");
        }
        let graph = AudioGraph {
            sample_rate,
            frame: 0,
            shared: Arc::clone(&shared),
            commands: cmd_rx,
            garbage: garbage_tx,
            parked: Vec::with_capacity(PARKED_CAPACITY),
            view: [TrackView::default(); MAX_TRACKS],
            scope: scope_tx,
            engines: Default::default(),
            active: [false; MAX_TRACKS],
            hub,
            master: MasterChain::new(sample_rate, DEFAULT_MASTER_DB),
            sequencer: Sequencer::new(sample_rate),
            bus_l: [0.0; BLOCK],
            bus_r: [0.0; BLOCK],
            track_l: [0.0; BLOCK],
            track_r: [0.0; BLOCK],
        };
        let link = GraphLink { shared, commands: cmd_tx, garbage: garbage_rx, scope: scope_rx };
        (graph, link)
    }

    /// A fresh engine for a track slot: the patch arrives with `AddTrack`, so the engine starts
    /// from the defaults with reverb off (its send must attach to this graph's hub, not its own).
    pub fn new_engine(sample_rate: f64) -> Box<Engine> {
        Box::new(Engine::new(&PatchParams { reverb_on: false, ..PatchParams::default() }, sample_rate))
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Puts the master level at `gain` with no ramp, for a graph that has not rendered yet. A new
    /// graph would otherwise fade from the default level, which a muted run must not do.
    pub(crate) fn start_at_master_gain(&mut self, gain: f32) {
        self.master = MasterChain::new(self.sample_rate, gain_to_db(gain));
    }

    /// The next frame to render.
    pub fn frame(&self) -> SampleTime {
        SampleTime(self.frame)
    }

    /// The device callback: renders into an interleaved buffer of `channels` channels. Left and
    /// right go to the first two channels (their average on a mono device); others are silent.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        let started = Instant::now();
        let channels = channels.max(1);
        if self.shared.take_clip_reset() {
            self.master.reset_clip();
        }
        self.drain_messages();
        let frames = out.len() / channels;
        let mut done = 0;
        while done < frames {
            let n = BLOCK.min(frames - done);
            self.render_block(n);
            for i in 0..n {
                let (l, r) = (self.bus_l[i], self.bus_r[i]);
                let frame = &mut out[(done + i) * channels..(done + i + 1) * channels];
                if channels == 1 {
                    frame[0] = l.midpoint(r);
                } else {
                    frame[0] = l;
                    frame[1] = r;
                    frame[2..].fill(0.0);
                }
                // A full scope buffer means the UI is not reading; drop samples rather than block.
                let _ = self.scope.push(l.midpoint(r));
            }
            done += n;
        }
        out[frames * channels..].fill(0.0);
        let m = self.master.read_meter();
        self.shared.publish_meter(m.peak, m.rms, m.clipped);
        self.collect_garbage();
        self.publish_view();
        if frames > 0 {
            let deadline = frames as f64 / self.sample_rate;
            self.shared.record_load(frames, started.elapsed().as_secs_f64() / deadline);
        }
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.commands.pop() {
            match msg {
                Message::Command(cmd) => self.apply(cmd),
                Message::InstallEngine { track, engine } => {
                    let Some(slot) = self.engines.get_mut(usize::from(track.0)) else {
                        self.discard(Garbage::Engine(engine));
                        continue;
                    };
                    if let Some(mut old) = slot.replace(engine) {
                        old.detach(&mut self.hub);
                        self.discard(Garbage::Engine(old));
                    }
                    self.active[usize::from(track.0)] = false;
                }
                Message::Seq(e) => {
                    if !self.sequencer.push(e) {
                        self.shared.count_dropped();
                    }
                }
                Message::SeqSilence { at } => {
                    let mut sink = Sink { engines: &mut self.engines, shared: &self.shared };
                    self.sequencer.silence(at, &mut sink);
                }
            }
        }
    }

    fn apply(&mut self, cmd: EngineCommand) {
        match cmd.kind {
            CommandKind::NoteOn { track, .. }
            | CommandKind::NoteOff { track, .. }
            | CommandKind::Sustain { track, .. }
            | CommandKind::SetParam { track, .. }
            | CommandKind::LoadPatch { track, .. }
            | CommandKind::SetTrackGain { track, .. }
            | CommandKind::AllNotesOff { track: Some(track) } => self.schedule(track, cmd),
            CommandKind::AllNotesOff { track: None } | CommandKind::SetTempo { .. } => {
                for t in 0..MAX_TRACKS {
                    // Neither variant carries a box, so this clone does not allocate.
                    self.schedule(TrackSlot(t as u8), cmd.clone());
                }
            }
            CommandKind::AddTrack { track, params } => {
                let t = usize::from(track.0);
                if self.engines.get(t).is_some_and(Option::is_some) {
                    self.active[t] = true;
                    self.schedule(
                        track,
                        EngineCommand { at: cmd.at, kind: CommandKind::LoadPatch { track, params } },
                    );
                } else {
                    self.discard(Garbage::Patch(params));
                }
            }
            CommandKind::RemoveTrack { track } => {
                let t = usize::from(track.0);
                if let Some(mut old) = self.engines.get_mut(t).and_then(Option::take) {
                    old.detach(&mut self.hub);
                    self.discard(Garbage::Engine(old));
                }
                if let Some(a) = self.active.get_mut(t) {
                    *a = false;
                }
            }
            CommandKind::SetMasterGain { gain } => {
                self.master.set_volume_db(gain_to_db(gain));
            }
            // The sequencer runs from `Message::Seq` events made by `SequencerFeed` on the control
            // side; transport state lives there.
            CommandKind::Transport(_) => {}
        }
    }

    /// Queues `cmd` on a track's engine, or drops it (keeping any box for the UI thread).
    fn schedule(&mut self, track: TrackSlot, cmd: EngineCommand) {
        match self.engines.get_mut(usize::from(track.0)).and_then(Option::as_mut) {
            Some(engine) if engine.pending_commands() < QUEUE_CAPACITY => engine.schedule(cmd),
            Some(_) => {
                self.shared.count_dropped();
                self.discard_command(cmd);
            }
            None => self.discard_command(cmd),
        }
    }

    fn discard_command(&mut self, cmd: EngineCommand) {
        if let CommandKind::LoadPatch { params, .. } | CommandKind::AddTrack { params, .. } = cmd.kind {
            self.discard(Garbage::Patch(params));
        }
    }

    /// Sends `g` to the UI thread, or parks it until the garbage queue has room.
    fn discard(&mut self, g: Garbage) {
        if let Err(rtrb::PushError::Full(g)) = self.garbage.push(g) {
            if self.parked.len() < self.parked.capacity() {
                self.parked.push(g);
            } else {
                // Last resort when the UI has stopped collecting: frees on this thread.
                drop(g);
            }
        }
    }

    fn collect_garbage(&mut self) {
        while let Some(g) = self.parked.pop() {
            if let Err(rtrb::PushError::Full(g)) = self.garbage.push(g) {
                self.parked.push(g);
                break;
            }
        }
        for t in 0..MAX_TRACKS {
            let Some(engine) = self.engines[t].as_mut() else { continue };
            for p in engine.take_retired() {
                if let Err(rtrb::PushError::Full(g)) = self.garbage.push(Garbage::Patch(p))
                    && self.parked.len() < self.parked.capacity()
                {
                    self.parked.push(g);
                }
            }
        }
    }

    fn render_block(&mut self, n: usize) {
        let start = SampleTime(self.frame);
        let (bus_l, bus_r) = (&mut self.bus_l[..n], &mut self.bus_r[..n]);
        bus_l.fill(0.0);
        bus_r.fill(0.0);
        let mut sink = Sink { engines: &mut self.engines, shared: &self.shared };
        self.sequencer.process(start, bus_l, bus_r, &mut sink);
        for t in 0..MAX_TRACKS {
            if !self.active[t] {
                continue;
            }
            let Some(engine) = self.engines[t].as_mut() else { continue };
            let (tl, tr) = (&mut self.track_l[..n], &mut self.track_r[..n]);
            engine.process_with_hub(tl, tr, start, &mut self.hub);
            for i in 0..n {
                bus_l[i] += tl[i];
                bus_r[i] += tr[i];
            }
        }
        self.hub.process_stereo(bus_l, bus_r);
        self.master.process_stereo(bus_l, bus_r, start);
        self.frame += n as u64;
        self.shared.advance(n as u64);
    }

    fn publish_view(&mut self) {
        for (t, tv) in self.view.iter_mut().enumerate() {
            if let Some(engine) = self.engines[t].as_ref().filter(|_| self.active[t]) {
                tv.active = true;
                tv.voice_count = engine.write_voice_states(&mut tv.voices);
                tv.lfo_phase = engine.lfo_phase();
            } else {
                tv.active = false;
                tv.voice_count = 0;
            }
        }
        self.shared.view.write(&self.view);
    }
}

/// A linear master gain in dB (minus infinity for 0).
fn gain_to_db(gain: f32) -> f64 {
    20.0 * f64::from(gain.max(0.0)).log10()
}

/// Routes sequencer notes to the engines at their frames.
struct Sink<'a> {
    engines: &'a mut [Option<Box<Engine>>; MAX_TRACKS],
    shared: &'a Shared,
}

impl Sink<'_> {
    fn send(&mut self, track: usize, at: SampleTime, kind: CommandKind) {
        if let Some(engine) = self.engines.get_mut(track).and_then(Option::as_mut) {
            if engine.pending_commands() < QUEUE_CAPACITY {
                engine.schedule(EngineCommand { at, kind });
            } else {
                self.shared.count_dropped();
            }
        }
    }
}

impl NoteSink for Sink<'_> {
    fn note_on(&mut self, track: usize, pitch: u8, velocity: u8, at: SampleTime) {
        self.send(track, at, CommandKind::NoteOn { track: TrackSlot(track as u8), pitch, velocity });
    }

    fn note_off(&mut self, track: usize, pitch: u8, at: SampleTime) {
        self.send(track, at, CommandKind::NoteOff { track: TrackSlot(track as u8), pitch });
    }

    fn all_notes_off(&mut self, track: usize, at: SampleTime) {
        self.send(track, at, CommandKind::AllNotesOff { track: Some(TrackSlot(track as u8)) });
    }
}
