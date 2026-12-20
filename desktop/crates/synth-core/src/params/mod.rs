//! The parameter registry and the maths around it (plan R0.2, LOCKED; ports `src/core/params/`).

pub mod enums;
pub mod parse;
pub mod registry;
pub mod scale;
pub mod types;

pub use enums::{
    Division, FilterType, LfoDestination, LfoShape, ParamType, ReverbSize, SubWaveform, VoiceMode, Waveform,
    WaveformOrOff,
};
pub use registry::{
    EXTRA_SECTION_HELP_IDS, ParamError, ParamId, PatchParams, REGISTRY, SECTIONS, control_help_ids,
    params_in_section, section_help_ids, validate,
};
pub use types::{
    Continuous, EnumOption, ParamDef, ParamKind, ParamScope, ParamValue, Scale, SectionDef, SectionId, Stage,
    Unit,
};
