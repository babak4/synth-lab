//! Parameter definition types (ports `src/core/params/types.ts`). Locked with the registry (plan R0.2).
//!
//! Value conventions (important for every consumer):
//! - Units are SI-ish: seconds for time, Hz for frequency, dB for gain-in-dB, cents, semitones.
//! - `Unit::Percent` means the stored value is a FRACTION (0 to 1, or -1 to 1) and the display layer
//!   multiplies by 100. The engine therefore never divides by 100.

use std::fmt;

/// How a continuous control maps its 0 to 1 position onto its range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scale {
    Linear,
    Log,
    /// Emphasises the low end of the range (glide times); see [`super::scale::EXP_POWER`].
    Exp,
}

impl Scale {
    pub const fn id(self) -> &'static str {
        match self {
            Scale::Linear => "linear",
            Scale::Log => "log",
            Scale::Exp => "exp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    None,
    Hz,
    Seconds,
    Cents,
    Semitones,
    Octaves,
    /// Stored as a fraction, displayed as a percentage.
    Percent,
    Db,
    Q,
    Voices,
    Velocity,
}

impl Unit {
    /// The unit string used by the TypeScript registry.
    pub const fn id(self) -> &'static str {
        match self {
            Unit::None => "",
            Unit::Hz => "Hz",
            Unit::Seconds => "s",
            Unit::Cents => "cents",
            Unit::Semitones => "semitones",
            Unit::Octaves => "octaves",
            Unit::Percent => "%",
            Unit::Db => "dB",
            Unit::Q => "Q",
            Unit::Voices => "voices",
            Unit::Velocity => "velocity",
        }
    }
}

/// Where the engine applies a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Voice,
    Fx,
    Master,
    Ui,
}

impl Stage {
    pub const fn id(self) -> &'static str {
        match self {
            Stage::Voice => "voice",
            Stage::Fx => "fx",
            Stage::Master => "master",
            Stage::Ui => "ui",
        }
    }
}

/// `Patch`: part of a track's sound, saved in presets and projects.
/// `Global`: app-wide setting (master volume, keyboard player), never in a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamScope {
    Patch,
    Global,
}

impl ParamScope {
    pub const fn id(self) -> &'static str {
        match self {
            ParamScope::Patch => "patch",
            ParamScope::Global => "global",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SectionId {
    Oscillators,
    Mixer,
    Filter,
    AmpEnv,
    FilterEnv,
    Lfo,
    Voicing,
    Distortion,
    Delay,
    Reverb,
    Master,
    Keyboard,
}

impl SectionId {
    pub const fn id(self) -> &'static str {
        match self {
            SectionId::Oscillators => "oscillators",
            SectionId::Mixer => "mixer",
            SectionId::Filter => "filter",
            SectionId::AmpEnv => "ampEnv",
            SectionId::FilterEnv => "filterEnv",
            SectionId::Lfo => "lfo",
            SectionId::Voicing => "voicing",
            SectionId::Distortion => "distortion",
            SectionId::Delay => "delay",
            SectionId::Reverb => "reverb",
            SectionId::Master => "master",
            SectionId::Keyboard => "keyboard",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnumOption {
    pub value: &'static str,
    pub label: &'static str,
}

/// The range, scale and unit of a continuous control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Continuous {
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub scale: Scale,
    pub unit: Unit,
    /// Quantisation step; 0 = continuous. A step of 1 on an integer range gives a stepped control.
    pub step: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    Continuous(Continuous),
    Enum { options: &'static [EnumOption], default: &'static str },
    Bool { default: bool },
}

/// One registry entry. Build them with [`num`], [`one_of`] and [`flag`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct ParamDef {
    pub id: &'static str,
    pub section: SectionId,
    pub label: &'static str,
    /// Compact text for crowded panels; the full `label` is still the accessible name.
    pub short_label: Option<&'static str>,
    /// Key of the control's help entry in `content/help/controls/`.
    pub help_id: &'static str,
    pub scope: ParamScope,
    pub stage: Stage,
    /// Parameter smoothing time applied by the engine; 0 = apply immediately.
    pub smoothing_ms: f64,
    pub kind: ParamKind,
}

impl ParamDef {
    /// The continuous range, or `None` for enum and bool parameters.
    pub const fn continuous(&self) -> Option<&Continuous> {
        match &self.kind {
            ParamKind::Continuous(c) => Some(c),
            _ => None,
        }
    }

    pub fn default_value(&self) -> ParamValue {
        match self.kind {
            ParamKind::Continuous(c) => ParamValue::Number(c.default),
            ParamKind::Enum { default, .. } => ParamValue::Enum(default),
            ParamKind::Bool { default } => ParamValue::Bool(default),
        }
    }

    /// The option with this value, for enum parameters.
    pub fn option(&self, value: &str) -> Option<&'static EnumOption> {
        match self.kind {
            ParamKind::Enum { options, .. } => options.iter().find(|o| o.value == value),
            _ => None,
        }
    }

    // Builder methods, so the registry table reads like the TypeScript one.

    pub const fn short(mut self, short: &'static str) -> Self {
        self.short_label = Some(short);
        self
    }

    pub const fn smoothing(mut self, ms: f64) -> Self {
        self.smoothing_ms = ms;
        self
    }

    pub const fn stage(mut self, stage: Stage) -> Self {
        self.stage = stage;
        self
    }

    pub const fn global(mut self) -> Self {
        self.scope = ParamScope::Global;
        self
    }

    pub const fn scale(mut self, scale: Scale) -> Self {
        if let ParamKind::Continuous(c) = &mut self.kind {
            c.scale = scale;
        }
        self
    }

    pub const fn unit(mut self, unit: Unit) -> Self {
        if let ParamKind::Continuous(c) = &mut self.kind {
            c.unit = unit;
        }
        self
    }

    pub const fn step(mut self, step: f64) -> Self {
        if let ParamKind::Continuous(c) = &mut self.kind {
            c.step = step;
        }
        self
    }
}

/// A continuous parameter: linear, unitless, continuous, smoothed 10 ms, voice stage.
pub const fn num(
    id: &'static str,
    section: SectionId,
    label: &'static str,
    min: f64,
    max: f64,
    default: f64,
) -> ParamDef {
    ParamDef {
        id,
        section,
        label,
        short_label: None,
        help_id: id,
        scope: ParamScope::Patch,
        stage: Stage::Voice,
        smoothing_ms: 10.0,
        kind: ParamKind::Continuous(Continuous {
            min,
            max,
            default,
            scale: Scale::Linear,
            unit: Unit::None,
            step: 0.0,
        }),
    }
}

/// An enum parameter, applied immediately unless `.smoothing()` says otherwise.
pub const fn one_of(
    id: &'static str,
    section: SectionId,
    label: &'static str,
    options: &'static [EnumOption],
    default: &'static str,
) -> ParamDef {
    ParamDef {
        id,
        section,
        label,
        short_label: None,
        help_id: id,
        scope: ParamScope::Patch,
        stage: Stage::Voice,
        smoothing_ms: 0.0,
        kind: ParamKind::Enum { options, default },
    }
}

/// An on/off parameter.
pub const fn flag(id: &'static str, section: SectionId, label: &'static str, default: bool) -> ParamDef {
    ParamDef {
        id,
        section,
        label,
        short_label: None,
        help_id: id,
        scope: ParamScope::Patch,
        stage: Stage::Voice,
        smoothing_ms: 0.0,
        kind: ParamKind::Bool { default },
    }
}

/// A parameter value without its static type: what the UI, events and the engine queue carry.
/// Enum values are the option id (`"sawtooth"`), always one of the registry's `'static` strings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamValue {
    Number(f64),
    Enum(&'static str),
    Bool(bool),
}

impl fmt::Display for ParamValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamValue::Number(n) => write!(f, "{n}"),
            ParamValue::Enum(s) => f.write_str(s),
            ParamValue::Bool(b) => write!(f, "{b}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SectionDef {
    pub id: SectionId,
    pub title: &'static str,
    /// Key of the section's long help entry in `content/help/sections/`.
    pub help_id: &'static str,
    /// Signal-flow order, used by the panel layout and the help index.
    pub order: u32,
}
