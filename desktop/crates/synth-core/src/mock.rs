//! `MockEngine` and `MockAudioHost` (plan R0.3; ports `src/core/mock/mock-engine.ts`): the engine
//! contracts with no audio. UI and state lanes build against these until the real engine lands;
//! swapping needs no UI change.

use std::collections::{BTreeMap, BTreeSet};

use crate::contracts::{
    AnalyserLike, AudioHost, AudioHostState, EnvPosition, EnvStage, HostError, ListenerId, MeterReading,
    Patch, Seconds, StateListener, SynthEngine, VoiceState,
};
use crate::params::{ParamError, ParamId, ParamValue};

/// An analyser that always reads silence.
#[derive(Debug, Clone, Copy, Default)]
pub struct SilentAnalyser;

impl AnalyserLike for SilentAnalyser {
    fn fft_size(&self) -> usize {
        2048
    }
    fn min_decibels(&self) -> f32 {
        -100.0
    }
    fn max_decibels(&self) -> f32 {
        -30.0
    }
    fn float_time_domain_data(&self, out: &mut [f32]) {
        out.fill(0.0);
    }
    fn float_frequency_data(&self, out: &mut [f32]) {
        out.fill(f32::NEG_INFINITY);
    }
}

/// One recorded [`SynthEngine`] call.
#[derive(Debug, Clone, PartialEq)]
pub enum MockCall {
    NoteOn { pitch: u8, velocity: u8, at: Option<Seconds> },
    NoteOff { pitch: u8, at: Option<Seconds> },
    SetSustain { down: bool, at: Option<Seconds> },
    AllNotesOff,
    SetParam { id: ParamId, value: ParamValue, at: Option<Seconds> },
    LoadPatch { name: String },
    SetTempo { bpm: f64 },
    Dispose,
}

const fn idle_env(stage: EnvStage) -> EnvPosition {
    EnvPosition { stage, elapsed: 0.0, level: 0.0 }
}

#[derive(Debug)]
pub struct MockEngine {
    /// Every call, in order; assert on this in tests.
    pub calls: Vec<MockCall>,
    pub tempo: f64,
    pub disposed: bool,
    patch: Patch,
    voices: BTreeMap<u8, VoiceState>,
    sustained: BTreeSet<u8>,
    sustain: bool,
    next_voice_id: u32,
    analyser: SilentAnalyser,
}

impl Default for MockEngine {
    fn default() -> Self {
        Self::new(Patch::default())
    }
}

impl MockEngine {
    pub fn new(patch: Patch) -> Self {
        MockEngine {
            calls: Vec::new(),
            tempo: 120.0,
            disposed: false,
            patch,
            voices: BTreeMap::new(),
            sustained: BTreeSet::new(),
            sustain: false,
            next_voice_id: 1,
            analyser: SilentAnalyser,
        }
    }

    /// Pitches currently sounding (held or sustained), lowest first.
    pub fn sounding_pitches(&self) -> Vec<u8> {
        self.voices.keys().copied().collect()
    }
}

impl SynthEngine for MockEngine {
    fn note_on(&mut self, pitch: u8, velocity: u8, at: Option<Seconds>) {
        self.calls.push(MockCall::NoteOn { pitch, velocity, at });
        self.sustained.remove(&pitch);
        let id = self.next_voice_id;
        self.next_voice_id += 1;
        self.voices.insert(
            pitch,
            VoiceState {
                id,
                pitch,
                velocity,
                held: true,
                amp: idle_env(EnvStage::Attack),
                filter: idle_env(EnvStage::Attack),
                lfo_phase: 0.0,
            },
        );
    }

    fn note_off(&mut self, pitch: u8, at: Option<Seconds>) {
        self.calls.push(MockCall::NoteOff { pitch, at });
        if self.sustain {
            self.sustained.insert(pitch);
            if let Some(v) = self.voices.get_mut(&pitch) {
                v.held = false;
            }
            return;
        }
        self.voices.remove(&pitch);
    }

    fn set_sustain(&mut self, down: bool, at: Option<Seconds>) {
        self.calls.push(MockCall::SetSustain { down, at });
        self.sustain = down;
        if !down {
            for p in std::mem::take(&mut self.sustained) {
                self.voices.remove(&p);
            }
        }
    }

    fn all_notes_off(&mut self) {
        self.calls.push(MockCall::AllNotesOff);
        self.voices.clear();
        self.sustained.clear();
    }

    fn set_param(&mut self, id: ParamId, value: ParamValue, at: Option<Seconds>) -> Result<(), ParamError> {
        self.calls.push(MockCall::SetParam { id, value, at });
        self.patch.params.set(id, value)
    }

    fn patch(&self) -> Patch {
        self.patch.clone()
    }

    fn load_patch(&mut self, patch: &Patch) {
        self.calls.push(MockCall::LoadPatch { name: patch.name.clone() });
        self.patch = patch.clone();
    }

    fn set_tempo(&mut self, bpm: f64) {
        self.calls.push(MockCall::SetTempo { bpm });
        self.tempo = bpm;
    }

    fn analyser(&self) -> &dyn AnalyserLike {
        &self.analyser
    }

    fn voice_states(&self) -> Vec<VoiceState> {
        self.voices.values().copied().collect()
    }

    fn lfo_phase(&self) -> f64 {
        0.0
    }

    fn dispose(&mut self) {
        self.calls.push(MockCall::Dispose);
        self.disposed = true;
        self.voices.clear();
    }
}

pub struct MockAudioHost {
    pub master_db: f64,
    /// Tests advance this to simulate the audio clock.
    pub clock: Seconds,
    /// Tests set this to simulate a clipped output.
    pub clipped: bool,
    state: AudioHostState,
    listeners: Vec<(ListenerId, StateListener)>,
    next_listener: u64,
    analyser: SilentAnalyser,
}

impl std::fmt::Debug for MockAudioHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockAudioHost")
            .field("state", &self.state)
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

impl Default for MockAudioHost {
    fn default() -> Self {
        MockAudioHost {
            master_db: -12.0,
            clock: Seconds(0.0),
            clipped: false,
            state: AudioHostState::Uninitialised,
            listeners: Vec::new(),
            next_listener: 0,
            analyser: SilentAnalyser,
        }
    }
}

impl MockAudioHost {
    pub fn new() -> Self {
        Self::default()
    }

    fn set_state(&mut self, state: AudioHostState) {
        self.state = state;
        for (_, listener) in &mut self.listeners {
            listener(state);
        }
    }
}

impl AudioHost for MockAudioHost {
    fn state(&self) -> AudioHostState {
        self.state
    }
    fn current_time(&self) -> Seconds {
        if self.state == AudioHostState::Running { self.clock } else { Seconds(0.0) }
    }
    fn sample_rate(&self) -> f64 {
        48_000.0
    }
    fn start(&mut self) -> Result<(), HostError> {
        self.set_state(AudioHostState::Running);
        Ok(())
    }
    fn stop(&mut self) -> Result<(), HostError> {
        if self.state == AudioHostState::Running {
            self.set_state(AudioHostState::Suspended);
        }
        Ok(())
    }
    fn set_master_volume_db(&mut self, db: f64) {
        self.master_db = db;
    }
    fn meter(&self) -> MeterReading {
        MeterReading { peak: 0.0, rms: 0.0, clipped: self.clipped }
    }
    fn reset_clip(&mut self) {
        self.clipped = false;
    }
    fn analyser(&self) -> &dyn AnalyserLike {
        &self.analyser
    }
    fn on_state_change(&mut self, listener: StateListener) -> ListenerId {
        let id = ListenerId(self.next_listener);
        self.next_listener += 1;
        self.listeners.push((id, listener));
        id
    }
    fn remove_listener(&mut self, id: ListenerId) {
        self.listeners.retain(|(l, _)| *l != id);
    }
}
