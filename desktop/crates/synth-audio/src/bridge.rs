//! The UI-side half (plan 3.3): [`Controller`] owns the producer ends of the current graph's
//! queues and a mirror of everything sent so far, so after a device change (new graph, maybe a new
//! sample rate) the tracks, patches, gains, tempo and master level are replayed into the new graph.
//! [`RealEngine`] and [`RealTrackMixer`] implement the contracts by sending commands through it.
//!
//! Locking happens only here, on the UI side; the audio thread never sees a lock.

use std::sync::{Arc, Mutex, MutexGuard};

use synth_core::contracts::{
    AnalyserLike, CommandKind, EngineCommand, MAX_TRACKS, Patch, SampleTime, Seconds, SynthEngine,
    TrackMixer, TrackSlot, VoiceState,
};
use synth_core::mixing::{ChannelState, resolve_gains};
use synth_core::params::{ParamError, ParamId, ParamValue, PatchParams};
use synth_dsp::analysis::{Analyser, DEFAULT_FFT_SIZE, DEFAULT_SMOOTHING};
use synth_dsp::master::{DEFAULT_MASTER_DB, db_to_gain};
use synth_dsp::sequencer::SeqEvent;

use crate::graph::{AudioGraph, EngineView, GraphLink, TrackView};
use crate::message::Message;
use crate::shared::{CallbackStats, Shared};

/// Sample rate reported before a device is open (as `AudioHost::sample_rate` asks).
pub const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;

#[derive(Debug, Clone, Copy)]
struct TrackMirror {
    params: PatchParams,
    gain: f32,
}

#[derive(Debug)]
struct Inner {
    link: Option<GraphLink>,
    /// The newest view read from the audio thread.
    view: Box<EngineView>,
    tracks: [Option<TrackMirror>; MAX_TRACKS],
    tempo: f64,
    master_gain: f32,
}

/// Shared by the host, every [`RealEngine`] and the mixer. See the module docs.
#[derive(Debug)]
pub struct Controller {
    inner: Mutex<Inner>,
    scope: ScopeAnalyser,
}

impl Controller {
    pub fn new() -> Arc<Controller> {
        Arc::new(Controller {
            inner: Mutex::new(Inner {
                link: None,
                view: Box::new([TrackView::default(); MAX_TRACKS]),
                tracks: [None; MAX_TRACKS],
                tempo: 120.0,
                master_gain: db_to_gain(DEFAULT_MASTER_DB) as f32,
            }),
            scope: ScopeAnalyser::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves plain data behind; keep going with it.
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Builds a graph for a device running at `sample_rate`, replays the mirrored state into it and
    /// makes it the target of every later command. The previous graph's queues are dropped.
    pub fn connect(&self, sample_rate: f64) -> AudioGraph {
        let (mut graph, mut link) = AudioGraph::new(sample_rate);
        let mut inner = self.lock();
        graph.start_at_master_gain(inner.master_gain);
        let at = SampleTime(0);
        let push = |link: &mut GraphLink, m: Message| {
            // A new queue holds far more than one replay (3 messages per track plus 2).
            link.commands.push(m).expect("a fresh queue has room for the replay");
        };
        push(&mut link, cmd(at, CommandKind::SetMasterGain { gain: inner.master_gain }));
        push(&mut link, cmd(at, CommandKind::SetTempo { bpm: inner.tempo }));
        for (t, track) in inner.tracks.iter().enumerate() {
            let Some(track) = track else { continue };
            let slot = TrackSlot(t as u8);
            let engine = AudioGraph::new_engine(sample_rate);
            push(&mut link, Message::InstallEngine { track: slot, engine });
            push(&mut link, cmd(at, CommandKind::AddTrack { track: slot, params: Box::new(track.params) }));
            push(&mut link, cmd(at, CommandKind::SetTrackGain { track: slot, gain: track.gain }));
        }
        self.scope.reset(Some(link.scope_take()));
        *inner.view = [TrackView::default(); MAX_TRACKS];
        inner.link = Some(link);
        graph
    }

    /// Forgets the current graph (device closed or lost). Commands keep updating the mirror.
    pub fn disconnect(&self) {
        self.lock().link = None;
        self.scope.reset(None);
    }

    pub fn is_connected(&self) -> bool {
        self.lock().link.is_some()
    }

    /// The current graph's shared state, if a device is open.
    pub fn shared(&self) -> Option<Arc<Shared>> {
        self.lock().link.as_ref().map(|l| Arc::clone(&l.shared))
    }

    pub fn sample_rate(&self) -> f64 {
        self.shared().map_or(DEFAULT_SAMPLE_RATE, |s| s.sample_rate())
    }

    /// The audio clock (0 while no device is open).
    pub fn now(&self) -> Seconds {
        self.shared().map_or(Seconds(0.0), |s| SampleTime(s.frames()).to_seconds(s.sample_rate()))
    }

    /// `None` means "as soon as possible": a frame already passed applies at the next block.
    pub fn frame_at(&self, at: Option<Seconds>) -> SampleTime {
        at.map_or(SampleTime(0), |t| t.to_samples(self.sample_rate()))
    }

    pub fn callback_stats(&self) -> Option<CallbackStats> {
        self.shared().map(|s| s.callback_stats())
    }

    /// Records `command` in the mirror and sends it to the audio thread if a device is open.
    /// Returns `false` when the queue was full and the command was dropped.
    pub fn send(&self, command: EngineCommand) -> bool {
        let mut inner = self.lock();
        mirror(&mut inner, &command.kind);
        Self::push(&mut inner, Message::Command(command))
    }

    fn push(inner: &mut Inner, message: Message) -> bool {
        let Some(link) = inner.link.as_mut() else { return true };
        // Drop what the audio thread has finished with, here on the UI thread.
        while link.garbage.pop().is_ok() {}
        if let Ok(()) = link.commands.push(message) {
            true
        } else {
            link.shared.count_dropped();
            false
        }
    }

    /// Claims a free track slot, installs a fresh engine there and loads `params`.
    pub fn add_track(&self, params: &PatchParams) -> Option<TrackSlot> {
        let mut inner = self.lock();
        let t = inner.tracks.iter().position(Option::is_none)?;
        let slot = TrackSlot(t as u8);
        inner.tracks[t] = Some(TrackMirror { params: *params, gain: 1.0 });
        if let Some(link) = inner.link.as_ref() {
            let engine = AudioGraph::new_engine(link.shared.sample_rate());
            Self::push(&mut inner, Message::InstallEngine { track: slot, engine });
            let at = SampleTime(0);
            Self::push(&mut inner, cmd(at, CommandKind::AddTrack { track: slot, params: Box::new(*params) }));
        }
        Some(slot)
    }

    /// Sends a sequencer event (from `SequencerFeed::pump`) to the audio-side sequencer.
    pub fn send_seq(&self, event: SeqEvent) -> bool {
        Self::push(&mut self.lock(), Message::Seq(event))
    }

    /// Drops pending sequencer events and releases the notes the sequencer started, at `at`.
    pub fn silence_seq(&self, at: SampleTime) -> bool {
        Self::push(&mut self.lock(), Message::SeqSilence { at })
    }

    /// The newest view the audio thread published (the previous one if a read kept overlapping).
    fn view(&self) -> MutexGuard<'_, Inner> {
        let mut guard = self.lock();
        let inner = &mut *guard;
        if let Some(link) = inner.link.as_ref() {
            link.shared.view.read(&mut inner.view);
        }
        guard
    }

    /// The voices of a track as of the latest callback.
    pub fn voice_states(&self, track: TrackSlot) -> Vec<VoiceState> {
        let inner = self.view();
        inner.view.get(usize::from(track.0)).map_or_else(Vec::new, |tv| tv.voices[..tv.voice_count].to_vec())
    }

    pub fn lfo_phase(&self, track: TrackSlot) -> f64 {
        self.view().view.get(usize::from(track.0)).map_or(0.0, |tv| tv.lfo_phase)
    }

    /// The master output analyser (scope and spectrum).
    pub fn analyser(&self) -> &ScopeAnalyser {
        &self.scope
    }
}

fn cmd(at: SampleTime, kind: CommandKind) -> Message {
    Message::Command(EngineCommand { at, kind })
}

fn track(inner: &mut Inner, t: TrackSlot) -> Option<&mut TrackMirror> {
    inner.tracks.get_mut(usize::from(t.0)).and_then(Option::as_mut)
}

fn mirror(inner: &mut Inner, kind: &CommandKind) {
    match kind {
        CommandKind::SetParam { track: t, id, value } => {
            if let Some(m) = track(inner, *t) {
                let _ = m.params.set(*id, *value);
            }
        }
        CommandKind::LoadPatch { track: t, params } => {
            if let Some(m) = track(inner, *t) {
                m.params = **params;
            }
        }
        CommandKind::SetTrackGain { track: t, gain } => {
            if let Some(m) = track(inner, *t) {
                m.gain = *gain;
            }
        }
        CommandKind::AddTrack { track: t, params } => {
            if let Some(slot) = inner.tracks.get_mut(usize::from(t.0)) {
                *slot = Some(TrackMirror { params: **params, gain: 1.0 });
            }
        }
        CommandKind::RemoveTrack { track: t } => {
            if let Some(slot) = inner.tracks.get_mut(usize::from(t.0)) {
                *slot = None;
            }
        }
        CommandKind::SetTempo { bpm } => inner.tempo = *bpm,
        CommandKind::SetMasterGain { gain } => inner.master_gain = *gain,
        CommandKind::NoteOn { .. }
        | CommandKind::NoteOff { .. }
        | CommandKind::Sustain { .. }
        | CommandKind::AllNotesOff { .. }
        | CommandKind::Transport(_) => {}
    }
}

impl GraphLink {
    /// Moves the scope consumer out, so the analyser can own it.
    fn scope_take(&mut self) -> rtrb::Consumer<f32> {
        let (_, empty) = rtrb::RingBuffer::new(0);
        std::mem::replace(&mut self.scope, empty)
    }
}

// ─── analyser ────────────────────────────────────────────────────────────────────────────────

#[derive(Debug)]
struct ScopeInner {
    samples: Option<rtrb::Consumer<f32>>,
    analyser: Analyser,
    scratch: Vec<f32>,
}

/// The master output as an `AnalyserNode`-like view: reads drain the scope samples the audio
/// thread wrote since the last read into an [`Analyser`] (Blackman window, smoothing 0.8).
#[derive(Debug)]
pub struct ScopeAnalyser {
    inner: Mutex<ScopeInner>,
}

impl Default for ScopeAnalyser {
    fn default() -> Self {
        ScopeAnalyser {
            inner: Mutex::new(ScopeInner {
                samples: None,
                analyser: Analyser::new(DEFAULT_FFT_SIZE, DEFAULT_SMOOTHING),
                scratch: Vec::with_capacity(crate::graph::SCOPE_CAPACITY),
            }),
        }
    }
}

impl ScopeAnalyser {
    fn lock(&self) -> MutexGuard<'_, ScopeInner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn reset(&self, samples: Option<rtrb::Consumer<f32>>) {
        let mut s = self.lock();
        s.samples = samples;
        s.analyser.clear();
    }

    fn drained(&self) -> MutexGuard<'_, ScopeInner> {
        let mut guard = self.lock();
        let s = &mut *guard;
        if let Some(rx) = s.samples.as_mut() {
            s.scratch.clear();
            while let Ok(x) = rx.pop() {
                s.scratch.push(x);
            }
            s.analyser.push(&s.scratch);
        }
        guard
    }
}

impl AnalyserLike for ScopeAnalyser {
    fn fft_size(&self) -> usize {
        self.lock().analyser.fft_size()
    }
    fn min_decibels(&self) -> f32 {
        self.lock().analyser.min_decibels()
    }
    fn max_decibels(&self) -> f32 {
        self.lock().analyser.max_decibels()
    }
    fn float_time_domain_data(&self, out: &mut [f32]) {
        self.drained().analyser.get_float_time_domain_data(out);
    }
    fn float_frequency_data(&self, out: &mut [f32]) {
        self.drained().analyser.get_float_frequency_data(out);
    }
}

// ─── engine and mixer ────────────────────────────────────────────────────────────────────────

/// One track's engine as the UI sees it: every call becomes a command for its slot.
#[derive(Debug)]
pub struct RealEngine {
    controller: Arc<Controller>,
    slot: TrackSlot,
    patch: Patch,
    disposed: bool,
}

impl RealEngine {
    /// Claims a track slot for `patch`. `None` when all [`MAX_TRACKS`] slots are taken.
    pub fn new(controller: &Arc<Controller>, patch: Patch) -> Option<RealEngine> {
        let slot = controller.add_track(&patch.params)?;
        Some(RealEngine { controller: Arc::clone(controller), slot, patch, disposed: false })
    }

    pub fn slot(&self) -> TrackSlot {
        self.slot
    }

    fn send(&self, at: Option<Seconds>, kind: CommandKind) {
        if !self.disposed {
            self.controller.send(EngineCommand { at: self.controller.frame_at(at), kind });
        }
    }

    /// Channel-strip gain (linear, ramped on the audio thread).
    fn set_gain(&self, gain: f32) {
        self.send(None, CommandKind::SetTrackGain { track: self.slot, gain });
    }
}

impl SynthEngine for RealEngine {
    fn note_on(&mut self, pitch: u8, velocity: u8, at: Option<Seconds>) {
        self.send(at, CommandKind::NoteOn { track: self.slot, pitch, velocity });
    }

    fn note_off(&mut self, pitch: u8, at: Option<Seconds>) {
        self.send(at, CommandKind::NoteOff { track: self.slot, pitch });
    }

    fn set_sustain(&mut self, down: bool, at: Option<Seconds>) {
        self.send(at, CommandKind::Sustain { track: self.slot, down });
    }

    fn all_notes_off(&mut self) {
        self.send(None, CommandKind::AllNotesOff { track: Some(self.slot) });
    }

    fn set_param(&mut self, id: ParamId, value: ParamValue, at: Option<Seconds>) -> Result<(), ParamError> {
        if self.disposed {
            return Ok(());
        }
        self.patch.params.set(id, value)?;
        self.send(at, CommandKind::SetParam { track: self.slot, id, value });
        Ok(())
    }

    fn patch(&self) -> Patch {
        self.patch.clone()
    }

    fn load_patch(&mut self, patch: &Patch) {
        if self.disposed {
            return;
        }
        self.patch = patch.clone();
        self.send(None, CommandKind::LoadPatch { track: self.slot, params: Box::new(patch.params) });
    }

    fn set_tempo(&mut self, bpm: f64) {
        self.send(None, CommandKind::SetTempo { bpm });
    }

    fn analyser(&self) -> &dyn AnalyserLike {
        self.controller.analyser()
    }

    fn voice_states(&self) -> Vec<VoiceState> {
        if self.disposed { Vec::new() } else { self.controller.voice_states(self.slot) }
    }

    fn lfo_phase(&self) -> f64 {
        self.controller.lfo_phase(self.slot)
    }

    fn dispose(&mut self) {
        if !self.disposed {
            self.send(None, CommandKind::RemoveTrack { track: self.slot });
            self.disposed = true;
        }
    }
}

/// Channel strips for the project's tracks. Volume, mute and solo resolve to one gain per track
/// (mute beats solo, -60 dB is silence, as `synth_core::mixing`), sent as `SetTrackGain`.
#[derive(Debug, Default)]
pub struct RealTrackMixer {
    tracks: Vec<(String, RealEngine, ChannelState)>,
}

impl RealTrackMixer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every track's id and engine slot, in mixer order (what the sequencer feed maps ids with).
    pub fn slots(&self) -> Vec<(String, TrackSlot)> {
        self.tracks.iter().map(|t| (t.0.clone(), t.1.slot())).collect()
    }

    pub fn engine_mut(&mut self, track_id: &str) -> Option<&mut RealEngine> {
        self.tracks.iter_mut().find(|t| t.0 == track_id).map(|t| &mut t.1)
    }

    fn change(&mut self, track_id: &str, f: impl FnOnce(&mut ChannelState)) {
        if let Some(t) = self.tracks.iter_mut().find(|t| t.0 == track_id) {
            f(&mut t.2);
            self.apply();
        }
    }

    fn apply(&self) {
        let states: Vec<ChannelState> = self.tracks.iter().map(|t| t.2).collect();
        for ((_, engine, _), gain) in self.tracks.iter().zip(resolve_gains(&states)) {
            engine.set_gain(gain as f32);
        }
    }
}

impl TrackMixer for RealTrackMixer {
    type Source = RealEngine;

    /// Adds a track at 0 dB. The same id twice is refused (the engine is disposed).
    fn add_track(&mut self, track_id: &str, mut source: RealEngine) {
        if self.tracks.iter().any(|t| t.0 == track_id) {
            source.dispose();
            return;
        }
        let state = ChannelState { volume_db: 0.0, mute: false, solo: false };
        self.tracks.push((track_id.to_owned(), source, state));
        self.apply();
    }

    fn remove_track(&mut self, track_id: &str) -> Option<RealEngine> {
        let i = self.tracks.iter().position(|t| t.0 == track_id)?;
        let (_, engine, _) = self.tracks.remove(i);
        // Silent until it is added again; a solo that leaves releases the others.
        engine.set_gain(0.0);
        self.apply();
        Some(engine)
    }

    fn set_volume_db(&mut self, track_id: &str, db: f64) {
        self.change(track_id, |s| s.volume_db = db);
    }

    fn set_mute(&mut self, track_id: &str, muted: bool) {
        self.change(track_id, |s| s.mute = muted);
    }

    fn set_solo(&mut self, track_id: &str, solo: bool) {
        self.change(track_id, |s| s.solo = solo);
    }

    fn dispose(&mut self) {
        for (_, mut engine, _) in self.tracks.drain(..) {
            engine.dispose();
        }
    }
}
