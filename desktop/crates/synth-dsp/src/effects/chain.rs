//! Effects chain (`chain.ts`): distortion → delay → track fader → post-fader reverb send, fixed
//! order (PRD 3.6). Routes registry parameters to the right effect.
//!
//! The reverb wet signal returns at the [`ReverbHub`], not at the chain's output: a project has one
//! hub whose `process_stereo` adds every size's wet signal into the master bus. [`ChainWithHub`]
//! pairs a chain with a private hub that returns into the chain's own output (a lone engine, tests).

use synth_core::contracts::SampleTime;
use synth_core::params::{ParamId, ParamValue, PatchParams};

use super::delay::Delay;
use super::distortion::{Distortion, DistortionSettings};
use super::reverb::ReverbSend;
use super::reverb_hub::ReverbHub;
use super::{Glide, MAX_BLOCK, RAMP_TC, synced_seconds};
use crate::process::ProcessStereo;

/// The parameters the chain owns.
pub const FX_PARAM_IDS: [ParamId; 14] = [
    ParamId::DistOn,
    ParamId::DistDrive,
    ParamId::DistTone,
    ParamId::DistMix,
    ParamId::DelayOn,
    ParamId::DelaySync,
    ParamId::DelayTime,
    ParamId::DelayDivision,
    ParamId::DelayFeedback,
    ParamId::DelayPingpong,
    ParamId::DelayMix,
    ParamId::ReverbOn,
    ParamId::ReverbSize,
    ParamId::ReverbMix,
];

pub fn is_fx_param(id: ParamId) -> bool {
    FX_PARAM_IDS.contains(&id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Distortion,
    Delay,
    Reverb,
}

fn group(id: ParamId) -> Option<Group> {
    match id {
        ParamId::DistOn | ParamId::DistDrive | ParamId::DistTone | ParamId::DistMix => {
            Some(Group::Distortion)
        }
        ParamId::DelayOn
        | ParamId::DelaySync
        | ParamId::DelayTime
        | ParamId::DelayDivision
        | ParamId::DelayFeedback
        | ParamId::DelayPingpong
        | ParamId::DelayMix => Some(Group::Delay),
        ParamId::ReverbOn | ParamId::ReverbSize | ParamId::ReverbMix => Some(Group::Reverb),
        _ => None,
    }
}

/// One track's effects; see the module docs.
#[derive(Debug)]
pub struct EffectsChain {
    sample_rate: f64,
    distortion: Distortion,
    delay: Delay,
    reverb: ReverbSend,
    /// Track fader, BEFORE the reverb send: the send is post-fader, as on a DAW.
    track_gain: Glide,
    bpm: f64,
    state: PatchParams,
}

impl EffectsChain {
    /// Builds the chain and applies `initial` outright. Attaches to `hub` if reverb is on.
    pub fn new(sample_rate: f64, initial: &PatchParams, hub: &mut ReverbHub) -> Self {
        let mut c = Self {
            sample_rate,
            distortion: Distortion::new(sample_rate),
            delay: Delay::new(sample_rate, MAX_BLOCK),
            reverb: ReverbSend::new(sample_rate, initial.reverb_size),
            track_gain: Glide::new(1.0),
            bpm: 120.0,
            state: *initial,
        };
        for g in [Group::Distortion, Group::Delay, Group::Reverb] {
            c.apply(g, hub, true);
        }
        c
    }

    pub fn distortion(&self) -> &Distortion {
        &self.distortion
    }

    pub fn delay_mut(&mut self) -> &mut Delay {
        &mut self.delay
    }

    /// True while the reverb send holds a convolver.
    pub fn reverb_active(&self) -> bool {
        self.reverb.is_active()
    }

    pub fn tempo(&self) -> f64 {
        self.bpm
    }

    /// Tempo in BPM; moves a synced delay.
    pub fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm;
        if self.state.delay_sync {
            self.delay.set_time(self.delay_seconds());
        }
    }

    /// Track fader (linear gain), glided over ~15 ms unless `immediate`.
    pub fn set_track_gain(&mut self, gain: f64, immediate: bool) {
        self.track_gain.set(gain, RAMP_TC, self.sample_rate, immediate);
    }

    /// Set an effects parameter. Returns false (and changes nothing) for a non-effects id or a
    /// value the registry rejects.
    pub fn set_param(
        &mut self,
        id: ParamId,
        value: ParamValue,
        hub: &mut ReverbHub,
        immediate: bool,
    ) -> bool {
        let Some(g) = group(id) else { return false };
        if self.state.set(id, value).is_err() {
            return false;
        }
        self.apply(g, hub, immediate);
        true
    }

    fn delay_seconds(&self) -> f64 {
        let s = &self.state;
        if s.delay_sync { synced_seconds(self.bpm, s.delay_division) } else { s.delay_time }
    }

    fn apply(&mut self, g: Group, hub: &mut ReverbHub, immediate: bool) {
        let s = self.state;
        match g {
            Group::Distortion => self.distortion.set(
                DistortionSettings {
                    on: s.dist_on,
                    drive_db: s.dist_drive,
                    tone_hz: s.dist_tone,
                    mix: s.dist_mix,
                },
                immediate,
            ),
            Group::Delay => {
                self.delay.set_time(self.delay_seconds());
                self.delay.set_feedback(s.delay_feedback);
                self.delay.set_pingpong(s.delay_pingpong);
                self.delay.set_on(s.delay_on, immediate);
                self.delay.set_mix(s.delay_mix, immediate);
            }
            Group::Reverb => self.reverb.set(hub, s.reverb_on, s.reverb_size, s.reverb_mix, immediate),
        }
    }

    /// Detach from the hub (the chain's `dispose`).
    pub fn detach(&mut self, hub: &mut ReverbHub) {
        self.reverb.detach_all(hub);
    }

    /// Process one block in place and add its post-fader send to `hub`. The reverb's wet signal
    /// comes out of `hub.process_stereo`. `left.len() <= MAX_BLOCK`.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], hub: &mut ReverbHub) {
        self.distortion.process_stereo(left, right);
        self.delay.process_stereo(left, right);
        if !self.track_gain.settled_at(1.0) {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let g = self.track_gain.next() as f32;
                *l *= g;
                *r *= g;
            }
        }
        self.reverb.process(hub, left, right);
    }
}

/// A chain with its own private hub whose wet signal returns into the chain's output.
#[derive(Debug)]
pub struct ChainWithHub {
    pub chain: EffectsChain,
    pub hub: ReverbHub,
}

impl ChainWithHub {
    pub fn new(sample_rate: f64, initial: &PatchParams) -> Self {
        let mut hub = ReverbHub::new(sample_rate);
        let chain = EffectsChain::new(sample_rate, initial, &mut hub);
        Self { chain, hub }
    }

    pub fn set_param(&mut self, id: ParamId, value: ParamValue, immediate: bool) -> bool {
        self.chain.set_param(id, value, &mut self.hub, immediate)
    }
}

impl ProcessStereo for ChainWithHub {
    fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], _start: SampleTime) {
        for (l, r) in left.chunks_mut(MAX_BLOCK).zip(right.chunks_mut(MAX_BLOCK)) {
            self.chain.process(l, r, &mut self.hub);
            self.hub.process_stereo(l, r);
        }
    }
}
