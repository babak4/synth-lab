//! THE parameter registry: single source of truth for every control (plan R0.2, LOCKED; ports
//! `src/core/params/registry.ts`).
//!
//! Do not edit without the orchestrator. One table below defines every parameter once and generates:
//! - `enum ParamId`, one variant per parameter, whose string id (`"filter-cutoff"`) is the registry's;
//! - `static REGISTRY`, the definitions, indexed by `ParamId as usize`;
//! - `struct PatchParams`, one typed field per patch-scoped parameter, defaulting from the registry.
//!
//! An engine routes parameters with a `match` on `ParamId` with no `_` arm, so adding a parameter
//! here fails to compile until it is routed, like `ROUTES` in `audio/engine.ts`.
//!
//! PRD coverage: 3.1 to 3.7 (synth), 5.2 (keyboard controls).
//! Deviation from PRD: filter resonance minimum is 0.1 (not 0) because a Q of 0 is meaningless for a
//! biquad; the engine converts this linear Q to the filter's native units.

use std::collections::BTreeSet;

use super::enums::{
    Division, FilterType, LfoDestination, LfoShape, ParamType, ReverbSize, SubWaveform, VoiceMode, Waveform,
    WaveformOrOff,
};
use super::types::{
    ParamDef, ParamKind, ParamScope, ParamValue, Scale, SectionDef, SectionId, Stage, Unit, flag, num, one_of,
};

use ParamScope::Patch as PatchScope;
use Scale::{Exp, Log};
use SectionId::{
    AmpEnv, Delay, Distortion, Filter, FilterEnv, Keyboard, Lfo, Master, Mixer, Oscillators, Reverb, Voicing,
};
use Unit::{Cents, Db, Hz, Octaves, Percent, Q, Seconds, Semitones, Velocity, Voices};

macro_rules! define_params {
    (
        patch { $($pv:ident, $pf:ident: $pt:ty = $pdef:expr;)+ }
        global { $($gv:ident = $gdef:expr;)+ }
    ) => {
        /// Every parameter, patch-scoped first, in registry order.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ParamId {
            $($pv,)+
            $($gv,)+
        }

        /// Every parameter definition, indexed by `ParamId as usize`.
        pub static REGISTRY: &[ParamDef] = &[$($pdef,)+ $($gdef,)+];

        impl ParamId {
            pub const ALL: &'static [ParamId] = &[$(ParamId::$pv,)+ $(ParamId::$gv,)+];
            /// Parameters that are part of a track's sound (saved in presets and projects).
            pub const PATCH: &'static [ParamId] = &[$(ParamId::$pv,)+];
            /// App-wide settings, never in a patch.
            pub const GLOBAL: &'static [ParamId] = &[$(ParamId::$gv,)+];
        }

        /// The value of every patch-scoped parameter, typed. Missing values in JSON mean the default.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct PatchParams {
            $(pub $pf: $pt,)+
        }

        impl Default for PatchParams {
            fn default() -> Self {
                Self {
                    $($pf: <$pt as ParamType>::from_value(ParamId::$pv.def().default_value())
                        .expect("registry default has the field's type"),)+
                }
            }
        }

        impl PatchParams {
            /// The value of a patch parameter, or `None` for a global one.
            pub fn get(&self, id: ParamId) -> Option<ParamValue> {
                match id {
                    $(ParamId::$pv => Some(self.$pf.to_value()),)+
                    $(ParamId::$gv => None,)+
                }
            }

            /// Stores a value already checked by `set`; false if its type is wrong or the id is global.
            fn assign(&mut self, id: ParamId, value: ParamValue) -> bool {
                match id {
                    $(ParamId::$pv => match <$pt as ParamType>::from_value(value) {
                        Some(v) => {
                            self.$pf = v;
                            true
                        }
                        None => false,
                    },)+
                    $(ParamId::$gv => false,)+
                }
            }
        }
    };
}

define_params! {
    patch {
        // 3.1 Oscillators
        OscAWaveform, osc_a_waveform: Waveform =
            one_of("osc-a-waveform", Oscillators, "Waveform A", Waveform::OPTIONS, Waveform::Sawtooth.id()).smoothing(10.0).short("Waveform");
        OscAOctave, osc_a_octave: f64 =
            num("osc-a-octave", Oscillators, "Octave A", -2.0, 2.0, 0.0).step(1.0).unit(Octaves).short("Octave");
        OscASemitone, osc_a_semitone: f64 =
            num("osc-a-semitone", Oscillators, "Semitone A", -12.0, 12.0, 0.0).step(1.0).unit(Semitones).short("Semitone");
        OscAFine, osc_a_fine: f64 =
            num("osc-a-fine", Oscillators, "Fine tune A", -50.0, 50.0, 0.0).unit(Cents).short("Fine");
        OscAPulseWidth, osc_a_pulse_width: f64 =
            num("osc-a-pulse-width", Oscillators, "Pulse width A", 0.05, 0.95, 0.5).unit(Percent).short("Pulse");
        OscBWaveform, osc_b_waveform: WaveformOrOff =
            one_of("osc-b-waveform", Oscillators, "Waveform B", WaveformOrOff::OPTIONS, WaveformOrOff::Off.id()).smoothing(10.0).short("Waveform");
        OscBOctave, osc_b_octave: f64 =
            num("osc-b-octave", Oscillators, "Octave B", -2.0, 2.0, 0.0).step(1.0).unit(Octaves).short("Octave");
        OscBSemitone, osc_b_semitone: f64 =
            num("osc-b-semitone", Oscillators, "Semitone B", -12.0, 12.0, 0.0).step(1.0).unit(Semitones).short("Semitone");
        OscBFine, osc_b_fine: f64 =
            num("osc-b-fine", Oscillators, "Fine tune B", -50.0, 50.0, 0.0).unit(Cents).short("Fine");
        OscBPulseWidth, osc_b_pulse_width: f64 =
            num("osc-b-pulse-width", Oscillators, "Pulse width B", 0.05, 0.95, 0.5).unit(Percent).short("Pulse");
        SubWaveform, sub_waveform: SubWaveform =
            one_of("sub-waveform", Oscillators, "Sub oscillator", SubWaveform::OPTIONS, SubWaveform::Off.id()).smoothing(10.0).short("Waveform");
        SubOctave, sub_octave: f64 =
            num("sub-octave", Oscillators, "Sub octave", -2.0, -1.0, -1.0).step(1.0).unit(Octaves).short("Octave");

        // 3.1 Mixer
        MixOscA, mix_osc_a: f64 = num("mix-osc-a", Mixer, "Oscillator A level", 0.0, 1.0, 0.8).unit(Percent).short("Osc A");
        MixOscB, mix_osc_b: f64 = num("mix-osc-b", Mixer, "Oscillator B level", 0.0, 1.0, 0.0).unit(Percent).short("Osc B");
        MixSub, mix_sub: f64 = num("mix-sub", Mixer, "Sub level", 0.0, 1.0, 0.0).unit(Percent).short("Sub");
        MixNoise, mix_noise: f64 = num("mix-noise", Mixer, "Noise level", 0.0, 1.0, 0.0).unit(Percent).short("Noise");

        // 3.2 Filter
        FilterType, filter_type: FilterType =
            one_of("filter-type", Filter, "Type", FilterType::OPTIONS, FilterType::Lowpass.id()).smoothing(10.0);
        FilterCutoff, filter_cutoff: f64 = num("filter-cutoff", Filter, "Cutoff", 20.0, 20000.0, 8000.0).scale(Log).unit(Hz);
        FilterResonance, filter_resonance: f64 = num("filter-resonance", Filter, "Resonance", 0.1, 20.0, 1.0).unit(Q);
        FilterEnvAmount, filter_env_amount: f64 =
            num("filter-env-amount", Filter, "Envelope amount", -1.0, 1.0, 0.0).unit(Percent).short("Env amt");
        FilterKeyTracking, filter_key_tracking: f64 =
            num("filter-key-tracking", Filter, "Key tracking", 0.0, 1.0, 0.0).step(0.5).unit(Percent);

        // 3.3 Envelopes
        AmpEnvAttack, amp_env_attack: f64 =
            num("amp-env-attack", AmpEnv, "Amp attack", 0.001, 5.0, 0.005).scale(Log).unit(Seconds).smoothing(0.0).short("Attack");
        AmpEnvDecay, amp_env_decay: f64 =
            num("amp-env-decay", AmpEnv, "Amp decay", 0.001, 5.0, 0.2).scale(Log).unit(Seconds).smoothing(0.0).short("Decay");
        AmpEnvSustain, amp_env_sustain: f64 =
            num("amp-env-sustain", AmpEnv, "Amp sustain", 0.0, 1.0, 0.8).unit(Percent).short("Sustain");
        AmpEnvRelease, amp_env_release: f64 =
            num("amp-env-release", AmpEnv, "Amp release", 0.001, 10.0, 0.3).scale(Log).unit(Seconds).smoothing(0.0).short("Release");
        AmpEnvVelocity, amp_env_velocity: f64 =
            num("amp-env-velocity", AmpEnv, "Amp velocity sensitivity", 0.0, 1.0, 0.5).unit(Percent).short("Velocity");
        FilterEnvAttack, filter_env_attack: f64 =
            num("filter-env-attack", FilterEnv, "Filter attack", 0.001, 5.0, 0.005).scale(Log).unit(Seconds).smoothing(0.0).short("Attack");
        FilterEnvDecay, filter_env_decay: f64 =
            num("filter-env-decay", FilterEnv, "Filter decay", 0.001, 5.0, 0.3).scale(Log).unit(Seconds).smoothing(0.0).short("Decay");
        FilterEnvSustain, filter_env_sustain: f64 =
            num("filter-env-sustain", FilterEnv, "Filter sustain", 0.0, 1.0, 0.3).unit(Percent).short("Sustain");
        FilterEnvRelease, filter_env_release: f64 =
            num("filter-env-release", FilterEnv, "Filter release", 0.001, 10.0, 0.3).scale(Log).unit(Seconds).smoothing(0.0).short("Release");
        FilterEnvVelocity, filter_env_velocity: f64 =
            num("filter-env-velocity", FilterEnv, "Filter velocity sensitivity", 0.0, 1.0, 0.0).unit(Percent).short("Velocity");

        // 3.4 LFO
        LfoShape, lfo_shape: LfoShape =
            one_of("lfo-shape", Lfo, "Shape", LfoShape::OPTIONS, LfoShape::Sine.id()).smoothing(10.0);
        LfoSync, lfo_sync: bool = flag("lfo-sync", Lfo, "LFO tempo sync", false);
        LfoRate, lfo_rate: f64 = num("lfo-rate", Lfo, "Rate", 0.05, 20.0, 4.0).scale(Log).unit(Hz);
        LfoDivision, lfo_division: Division =
            one_of("lfo-division", Lfo, "LFO division", Division::OPTIONS, Division::Quarter.id()).short("Division");
        LfoDepth, lfo_depth: f64 = num("lfo-depth", Lfo, "Depth", 0.0, 1.0, 0.0).unit(Percent);
        LfoDestination, lfo_destination: LfoDestination =
            one_of("lfo-destination", Lfo, "Destination", LfoDestination::OPTIONS, LfoDestination::Cutoff.id()).smoothing(10.0);
        LfoRetrigger, lfo_retrigger: bool = flag("lfo-retrigger", Lfo, "Retrigger", false);

        // 3.5 Voicing
        VoiceMode, voice_mode: VoiceMode = one_of("voice-mode", Voicing, "Mode", VoiceMode::OPTIONS, VoiceMode::Poly.id());
        VoiceCount, voice_count: f64 =
            num("voice-count", Voicing, "Voices", 1.0, 8.0, 8.0).step(1.0).unit(Voices).smoothing(0.0);
        VoiceGlide, voice_glide: f64 =
            num("voice-glide", Voicing, "Glide", 0.0, 2.0, 0.0).scale(Exp).unit(Seconds).smoothing(0.0);
        MasterTune, master_tune: f64 =
            num("master-tune", Voicing, "Master tune (A4)", 430.0, 450.0, 440.0).step(1.0).unit(Hz).short("Tune A4");

        // 3.6 Effects (fixed order: distortion, delay, reverb)
        DistOn, dist_on: bool = flag("dist-on", Distortion, "Distortion on", false).stage(Stage::Fx);
        DistDrive, dist_drive: f64 = num("dist-drive", Distortion, "Drive", 0.0, 36.0, 12.0).unit(Db).stage(Stage::Fx);
        DistTone, dist_tone: f64 =
            num("dist-tone", Distortion, "Tone", 200.0, 20000.0, 8000.0).scale(Log).unit(Hz).stage(Stage::Fx);
        DistMix, dist_mix: f64 =
            num("dist-mix", Distortion, "Distortion mix", 0.0, 1.0, 0.5).unit(Percent).stage(Stage::Fx).short("Mix");

        DelayOn, delay_on: bool = flag("delay-on", Delay, "Delay on", false).stage(Stage::Fx);
        DelaySync, delay_sync: bool = flag("delay-sync", Delay, "Delay tempo sync", false).stage(Stage::Fx);
        DelayTime, delay_time: f64 =
            num("delay-time", Delay, "Time", 0.01, 2.0, 0.3).scale(Log).unit(Seconds).stage(Stage::Fx);
        DelayDivision, delay_division: Division =
            one_of("delay-division", Delay, "Delay division", Division::OPTIONS, Division::Eighth.id()).stage(Stage::Fx).short("Division");
        DelayFeedback, delay_feedback: f64 =
            num("delay-feedback", Delay, "Feedback", 0.0, 0.9, 0.4).unit(Percent).stage(Stage::Fx);
        DelayPingpong, delay_pingpong: bool = flag("delay-pingpong", Delay, "Ping-pong", false).stage(Stage::Fx);
        DelayMix, delay_mix: f64 =
            num("delay-mix", Delay, "Delay mix", 0.0, 1.0, 0.3).unit(Percent).stage(Stage::Fx).short("Mix");

        ReverbOn, reverb_on: bool = flag("reverb-on", Reverb, "Reverb on", false).stage(Stage::Fx);
        ReverbSize, reverb_size: ReverbSize =
            one_of("reverb-size", Reverb, "Size", ReverbSize::OPTIONS, ReverbSize::Room.id()).smoothing(50.0).stage(Stage::Fx);
        ReverbMix, reverb_mix: f64 =
            num("reverb-mix", Reverb, "Reverb mix", 0.0, 1.0, 0.25).unit(Percent).stage(Stage::Fx).short("Mix");
    }
    global {
        // 3.7 Master. Starts at -12 dB (hearing safety, PRD 7.4). The limiter is not a parameter: it cannot be disabled.
        MasterVolume = num("master-volume", Master, "Master volume", -60.0, 0.0, -12.0).unit(Db).stage(Stage::Master).global();
        // 5.2 Keyboard. Octave offset 0 = lower manual starts at C3. [-3, 2] keeps both manuals inside C0 to C8.
        KbdOctave = num("kbd-octave", Keyboard, "Octave", -3.0, 2.0, 0.0).step(1.0).unit(Octaves).smoothing(0.0).stage(Stage::Ui).global();
        KbdVelocity = num("kbd-velocity", Keyboard, "Velocity", 1.0, 127.0, 96.0).step(1.0).unit(Velocity).smoothing(0.0).stage(Stage::Ui).global();
    }
}

impl ParamId {
    pub fn def(self) -> &'static ParamDef {
        &REGISTRY[self as usize]
    }

    /// The registry id, also the JSON key in a patch (`"filter-cutoff"`).
    pub fn id(self) -> &'static str {
        self.def().id
    }

    pub fn from_id(id: &str) -> Option<ParamId> {
        ParamId::ALL.iter().copied().find(|p| p.id() == id)
    }

    pub fn is_patch(self) -> bool {
        self.def().scope == PatchScope
    }
}

impl std::fmt::Display for ParamId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// Why a value was refused by [`PatchParams::set`] or while loading a patch.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ParamError {
    #[error("unknown parameter \"{0}\"")]
    Unknown(String),
    #[error("{0} is a global setting, not part of a patch")]
    NotInPatch(ParamId),
    #[error("{id}: expected {expected}")]
    WrongType { id: ParamId, expected: &'static str },
    #[error("{id}: must be at least {min}")]
    TooSmall { id: ParamId, min: f64 },
    #[error("{id}: must be at most {max}")]
    TooBig { id: ParamId, max: f64 },
    #[error("{id}: must be a finite number")]
    NotFinite { id: ParamId },
    #[error("{id}: \"{value}\" is not one of {options}")]
    UnknownOption { id: ParamId, value: String, options: String },
}

/// Checks a value against its definition: type, finite, inside the range, a known option.
/// Values outside the range are refused, not clamped (a control clamps with `scale::quantise` first).
pub fn validate(id: ParamId, value: ParamValue) -> Result<(), ParamError> {
    match (id.def().kind, value) {
        (ParamKind::Continuous(c), ParamValue::Number(n)) => {
            if !n.is_finite() {
                Err(ParamError::NotFinite { id })
            } else if n < c.min {
                Err(ParamError::TooSmall { id, min: c.min })
            } else if n > c.max {
                Err(ParamError::TooBig { id, max: c.max })
            } else {
                Ok(())
            }
        }
        (ParamKind::Enum { options, .. }, ParamValue::Enum(v)) => {
            if options.iter().any(|o| o.value == v) {
                Ok(())
            } else {
                Err(unknown_option(id, v))
            }
        }
        (ParamKind::Bool { .. }, ParamValue::Bool(_)) => Ok(()),
        (kind, _) => Err(ParamError::WrongType { id, expected: kind_name(kind) }),
    }
}

pub(crate) fn unknown_option(id: ParamId, value: &str) -> ParamError {
    let options = match id.def().kind {
        ParamKind::Enum { options, .. } => options.iter().map(|o| o.value).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    };
    ParamError::UnknownOption { id, value: value.to_owned(), options }
}

pub(crate) const fn kind_name(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Continuous(_) => "a number",
        ParamKind::Enum { .. } => "one of its options",
        ParamKind::Bool { .. } => "true or false",
    }
}

impl PatchParams {
    /// Sets one parameter after [`validate`]; global parameters are refused.
    pub fn set(&mut self, id: ParamId, value: ParamValue) -> Result<(), ParamError> {
        if !id.is_patch() {
            return Err(ParamError::NotInPatch(id));
        }
        validate(id, value)?;
        let stored = self.assign(id, value);
        debug_assert!(stored, "a validated value always has the field's type");
        Ok(())
    }

    /// Params whose values differ, with the value in `other`. Used by `load_patch` diffing and "Try this".
    pub fn diff(&self, other: &PatchParams) -> Vec<(ParamId, ParamValue)> {
        ParamId::PATCH
            .iter()
            .filter_map(|&id| {
                let b = other.get(id)?;
                (self.get(id) != Some(b)).then_some((id, b))
            })
            .collect()
    }
}

// ─── sections ────────────────────────────────────────────────────────────────────────────

pub static SECTIONS: &[SectionDef] = &[
    SectionDef { id: Oscillators, title: "Oscillators", help_id: "oscillators", order: 1 },
    SectionDef { id: Mixer, title: "Mixer", help_id: "mixer", order: 2 },
    SectionDef { id: Filter, title: "Filter", help_id: "filter", order: 3 },
    SectionDef { id: AmpEnv, title: "Amp envelope", help_id: "envelopes", order: 4 },
    SectionDef { id: FilterEnv, title: "Filter envelope", help_id: "envelopes", order: 5 },
    SectionDef { id: Lfo, title: "LFO", help_id: "lfo", order: 6 },
    SectionDef { id: Voicing, title: "Voicing", help_id: "voicing", order: 7 },
    SectionDef { id: Distortion, title: "Distortion", help_id: "effects", order: 8 },
    SectionDef { id: Delay, title: "Delay", help_id: "effects", order: 9 },
    SectionDef { id: Reverb, title: "Reverb", help_id: "effects", order: 10 },
    SectionDef { id: Master, title: "Master", help_id: "master", order: 11 },
    SectionDef { id: Keyboard, title: "Keyboard", help_id: "keyboard", order: 12 },
];

/// Section help entries that exist without owning registry controls (PRD 4.3).
pub const EXTRA_SECTION_HELP_IDS: &[&str] = &["composition"];

/// Every long (section) help entry id, in signal-flow order, without repeats.
pub fn section_help_ids() -> Vec<&'static str> {
    let mut sections: Vec<&SectionDef> = SECTIONS.iter().collect();
    sections.sort_by_key(|s| s.order);
    let mut seen = BTreeSet::new();
    sections
        .into_iter()
        .map(|s| s.help_id)
        .chain(EXTRA_SECTION_HELP_IDS.iter().copied())
        .filter(|id| seen.insert(*id))
        .collect()
}

/// Every short (control) help entry id.
pub fn control_help_ids() -> impl Iterator<Item = &'static str> {
    REGISTRY.iter().map(|d| d.help_id)
}

pub fn params_in_section(section: SectionId) -> impl Iterator<Item = ParamId> {
    ParamId::ALL.iter().copied().filter(move |p| p.def().section == section)
}
