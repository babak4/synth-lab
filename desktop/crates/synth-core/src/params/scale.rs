//! Value to normalised position (0 to 1) mapping, quantisation and display formatting
//! (ports `src/core/params/scale.ts`). Pure functions; used by every control and by the engine
//! for scale-aware smoothing.
//!
//! Formatting matches the TypeScript output character for character, including JavaScript's
//! rounding rules (`Math.round`, `Number.prototype.toFixed`), so help text and tests carry over.

use super::types::{Continuous, ParamDef, ParamKind, ParamValue, Scale, Unit};

/// Exponent for `Scale::Exp`: emphasises the low end of the range (e.g. glide times).
pub const EXP_POWER: f64 = 2.0;

fn clamp01(n: f64) -> f64 {
    n.clamp(0.0, 1.0)
}

pub fn clamp(def: &Continuous, value: f64) -> f64 {
    value.max(def.min).min(def.max)
}

/// Snap to the def's `step` (anchored at `min`) and clamp. Step 0 only clamps.
pub fn quantise(def: &Continuous, value: f64) -> f64 {
    let v = clamp(def, value);
    if def.step <= 0.0 {
        return v;
    }
    let snapped = def.min + js_round((v - def.min) / def.step) * def.step;
    // Trim float noise (e.g. 0.30000000000000004) to the precision of the step.
    let decimals = (-def.step.log10().floor()).max(0.0) as usize;
    clamp(def, to_fixed(snapped, decimals).parse().unwrap_or(snapped))
}

/// Value to 0 to 1 control position.
pub fn value_to_norm(def: &Continuous, value: f64) -> f64 {
    let v = clamp(def, value);
    match def.scale {
        Scale::Linear => (v - def.min) / (def.max - def.min),
        Scale::Log => (v / def.min).ln() / (def.max / def.min).ln(),
        Scale::Exp => clamp01((v - def.min) / (def.max - def.min)).powf(1.0 / EXP_POWER),
    }
}

/// 0 to 1 control position to value (quantised to the def's step).
pub fn norm_to_value(def: &Continuous, norm: f64) -> f64 {
    let n = clamp01(norm);
    let v = match def.scale {
        Scale::Linear => def.min + n * (def.max - def.min),
        Scale::Log => def.min * (def.max / def.min).powf(n),
        Scale::Exp => def.min + n.powf(EXP_POWER) * (def.max - def.min),
    };
    quantise(def, v)
}

/// Number of discrete positions of a stepped control, or `None` if continuous.
pub fn step_count(def: &Continuous) -> Option<u32> {
    (def.step > 0.0).then(|| js_round((def.max - def.min) / def.step) as u32 + 1)
}

// ─── display ─────────────────────────────────────────────────────────────────────────────

/// JavaScript's `Math.round`: halves round towards positive infinity.
pub(crate) fn js_round(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// JavaScript's `Number.prototype.toFixed`: exact ties round away from zero, `-0` prints as `0`.
pub(crate) fn to_fixed(x: f64, decimals: usize) -> String {
    if x == 0.0 {
        return format!("{:.decimals$}", 0.0);
    }
    let rust = format!("{x:.decimals$}");
    // Rust rounds exact ties to even; detect a tie in the exact expansion and round it away instead.
    let exact = format!("{:.*}", decimals + 30, x.abs());
    let tail = &exact[exact.len() - 30..];
    if tail.starts_with('5') && tail[1..].bytes().all(|b| b == b'0') {
        let step = 10f64.powi(-i32::try_from(decimals).unwrap_or(i32::MAX));
        let away = format!("{:.decimals$}", x.abs() + step / 2.0);
        return if x < 0.0 { format!("-{away}") } else { away };
    }
    rust
}

fn sig(n: f64, digits: i32) -> String {
    if n == 0.0 {
        return "0".to_owned();
    }
    let decimals = (f64::from(digits) - 1.0 - n.abs().log10().floor()).max(0.0);
    to_fixed(n, decimals.min(4.0) as usize)
}

fn signed(v: f64) -> String {
    let r = js_round(v);
    if v > 0.0 { format!("+{r}") } else { format!("{}", r + 0.0) }
}

/// Human-readable value with unit, used for labels and the accessible value text.
pub fn format_value(def: &ParamDef, value: ParamValue) -> String {
    match (def.kind, value) {
        (ParamKind::Bool { .. }, v) => {
            if matches!(v, ParamValue::Bool(true)) { "On" } else { "Off" }.to_owned()
        }
        (ParamKind::Enum { .. }, ParamValue::Enum(v)) => def.option(v).map_or(v, |o| o.label).to_owned(),
        (ParamKind::Continuous(c), ParamValue::Number(v)) => format_number(c.unit, v),
        (_, v) => v.to_string(),
    }
}

/// [`format_value`] for a continuous control.
pub fn format_number(unit: Unit, v: f64) -> String {
    match unit {
        Unit::Percent => format!("{}%", js_round(v * 100.0) + 0.0),
        Unit::Seconds => {
            if v < 1.0 {
                format!("{} ms", sig(v * 1000.0, 3))
            } else {
                format!("{} s", sig(v, 3))
            }
        }
        Unit::Hz => {
            if v >= 1000.0 {
                format!("{} kHz", sig(v / 1000.0, 3))
            } else {
                format!("{} Hz", sig(v, 3))
            }
        }
        Unit::Cents => format!("{} cents", signed(v)),
        Unit::Semitones => format!("{} st", signed(v)),
        Unit::Octaves => format!("{} oct", signed(v)),
        Unit::Db => {
            if v <= -60.0 {
                "−∞ dB".to_owned()
            } else {
                format!("{} dB", to_fixed(v, 1).replacen('-', "−", 1))
            }
        }
        Unit::Q => format!("Q {}", sig(v, 2)),
        Unit::Voices => {
            let n = js_round(v);
            format!("{n} {}", if n == 1.0 { "voice" } else { "voices" })
        }
        Unit::Velocity => format!("{}", js_round(v) + 0.0),
        Unit::None => sig(v, 3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::ParamId;

    #[test]
    fn to_fixed_matches_javascript() {
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(-2.5, 0), "-3");
        assert_eq!(to_fixed(0.125, 2), "0.13");
        assert_eq!(to_fixed(1.005, 2), "1.00"); // 1.005 is just below the tie in binary
        assert_eq!(to_fixed(-0.0, 1), "0.0");
        assert_eq!(to_fixed(0.1 + 0.2, 1), "0.3");
    }

    #[test]
    fn js_round_rounds_halves_up() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(-2.6), -3.0);
    }

    #[test]
    fn formats_like_the_readouts() {
        let f = |id: ParamId, v: f64| format_value(id.def(), ParamValue::Number(v));
        assert_eq!(f(ParamId::FilterCutoff, 8000.0), "8.00 kHz");
        assert_eq!(f(ParamId::FilterCutoff, 440.0), "440 Hz");
        assert_eq!(f(ParamId::AmpEnvAttack, 0.3), "300 ms");
        assert_eq!(f(ParamId::AmpEnvRelease, 2.0), "2.00 s");
        assert_eq!(f(ParamId::MasterVolume, -12.0), "−12.0 dB");
        assert_eq!(f(ParamId::MasterVolume, -60.0), "−∞ dB");
        assert_eq!(f(ParamId::FilterResonance, 1.0), "Q 1.0");
        assert_eq!(f(ParamId::OscASemitone, 3.0), "+3 st");
        assert_eq!(f(ParamId::OscAOctave, 0.0), "0 oct");
        assert_eq!(f(ParamId::OscAFine, -12.0), "-12 cents");
        assert_eq!(f(ParamId::MixOscA, 0.5), "50%");
        assert_eq!(f(ParamId::VoiceCount, 1.0), "1 voice");
        assert_eq!(f(ParamId::VoiceCount, 8.0), "8 voices");
        assert_eq!(format_value(ParamId::FilterType.def(), ParamValue::Enum("highpass")), "High-pass");
        assert_eq!(format_value(ParamId::LfoSync.def(), ParamValue::Bool(true)), "On");
    }

    #[test]
    fn scales_invert_each_other() {
        for &id in ParamId::ALL {
            let Some(c) = id.def().continuous() else { continue };
            for n in [0.0, 0.1, 0.25, 0.5, 0.75, 1.0] {
                let v = norm_to_value(c, n);
                assert!(v >= c.min && v <= c.max, "{id}: {v} outside range");
                if c.step == 0.0 {
                    assert!((value_to_norm(c, v) - n).abs() < 1e-9, "{id} at {n}");
                }
            }
        }
    }

    #[test]
    fn quantise_snaps_to_step_without_float_noise() {
        let c = ParamId::FilterKeyTracking.def().continuous().unwrap();
        assert_eq!(quantise(c, 0.3), 0.5);
        assert_eq!(quantise(c, 0.2), 0.0);
        let octave = ParamId::OscAOctave.def().continuous().unwrap();
        assert_eq!(quantise(octave, 5.0), 2.0);
        assert_eq!(step_count(octave), Some(5));
        assert_eq!(step_count(ParamId::FilterCutoff.def().continuous().unwrap()), None);
    }
}
