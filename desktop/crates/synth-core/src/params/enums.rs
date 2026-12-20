//! The value types of enum parameters. Each Rust enum is the single source of its options: the
//! registry takes `OPTIONS` from here, and serde uses the same ids (`"sawtooth"`, `"1/8"`).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::types::{EnumOption, ParamValue};

/// Converts between a typed patch field and the untyped [`ParamValue`].
pub trait ParamType: Copy {
    fn to_value(self) -> ParamValue;
    fn from_value(value: ParamValue) -> Option<Self>;
}

impl ParamType for f64 {
    fn to_value(self) -> ParamValue {
        ParamValue::Number(self)
    }
    fn from_value(value: ParamValue) -> Option<Self> {
        match value {
            ParamValue::Number(n) => Some(n),
            _ => None,
        }
    }
}

impl ParamType for bool {
    fn to_value(self) -> ParamValue {
        ParamValue::Bool(self)
    }
    fn from_value(value: ParamValue) -> Option<Self> {
        match value {
            ParamValue::Bool(b) => Some(b),
            _ => None,
        }
    }
}

macro_rules! param_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $id:literal, $label:literal;)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant,)+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];
            pub const OPTIONS: &'static [EnumOption] = &[$(EnumOption { value: $id, label: $label },)+];

            pub const fn id(self) -> &'static str {
                match self {
                    $($name::$variant => $id,)+
                }
            }

            pub const fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label,)+
                }
            }

            pub fn from_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl ParamType for $name {
            fn to_value(self) -> ParamValue {
                ParamValue::Enum(self.id())
            }
            fn from_value(value: ParamValue) -> Option<Self> {
                match value {
                    ParamValue::Enum(id) => Self::from_id(id),
                    _ => None,
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.id())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let id = String::deserialize(d)?;
                Self::from_id(&id).ok_or_else(|| {
                    serde::de::Error::custom(format!("unknown {} \"{id}\"", stringify!($name)))
                })
            }
        }
    };
}

param_enum! {
    /// Oscillator A's waveform.
    Waveform {
        Sine = "sine", "Sine";
        Triangle = "triangle", "Triangle";
        Sawtooth = "sawtooth", "Sawtooth";
        Square = "square", "Square";
        Pulse = "pulse", "Pulse";
    }
}

param_enum! {
    /// Oscillator B's waveform: the same shapes as A, plus off.
    WaveformOrOff {
        Off = "off", "Off";
        Sine = "sine", "Sine";
        Triangle = "triangle", "Triangle";
        Sawtooth = "sawtooth", "Sawtooth";
        Square = "square", "Square";
        Pulse = "pulse", "Pulse";
    }
}

param_enum! {
    SubWaveform {
        Off = "off", "Off";
        Sine = "sine", "Sine";
        Square = "square", "Square";
    }
}

param_enum! {
    /// Note division for tempo-synced LFO and delay.
    Division {
        Whole = "1/1", "1/1";
        Half = "1/2", "1/2";
        Quarter = "1/4", "1/4";
        Eighth = "1/8", "1/8";
        Sixteenth = "1/16", "1/16";
        ThirtySecond = "1/32", "1/32";
    }
}

param_enum! {
    FilterType {
        Lowpass = "lowpass", "Low-pass";
        Highpass = "highpass", "High-pass";
        Bandpass = "bandpass", "Band-pass";
        Notch = "notch", "Notch";
    }
}

param_enum! {
    LfoShape {
        Sine = "sine", "Sine";
        Triangle = "triangle", "Triangle";
        Sawtooth = "sawtooth", "Sawtooth";
        Square = "square", "Square";
        SampleHold = "sample-hold", "Sample & hold";
    }
}

param_enum! {
    LfoDestination {
        Pitch = "pitch", "Pitch";
        Cutoff = "cutoff", "Cutoff";
        Amp = "amp", "Amp";
        PulseWidth = "pulse-width", "Pulse width";
    }
}

param_enum! {
    VoiceMode {
        Poly = "poly", "Poly";
        Mono = "mono", "Mono";
        Legato = "legato", "Legato";
    }
}

param_enum! {
    ReverbSize {
        Short = "short", "Short";
        Room = "room", "Room";
        Hall = "hall", "Hall";
    }
}
