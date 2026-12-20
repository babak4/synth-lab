//! Typed values for numeric readouts (ports `src/core/params/parse.ts`, plan T2.6): the inverse of
//! [`format_value`](super::scale::format_value).
//!
//! Accepts what the readout shows ("8.00 kHz", "300 ms", "−12.0 dB", "Q 1.0", "+3 st") and plain
//! shorthand ("2.5k", "2500", "0.3 s", "50%"). The result is clamped to the control's range and
//! snapped to its step, exactly as dragging the knob would.
//!
//! A bare number is read in the control's display unit, with two conveniences:
//!  - for time controls (stored in seconds) a bare number larger than the control's maximum is read
//!    as milliseconds, so "300" means 300 ms while "0.3" and "2" mean seconds;
//!  - for dB controls "-inf" / "−∞" means the minimum (silence).

use super::scale::quantise;
use super::types::{Continuous, Unit};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Parsed {
    pub value: f64,
    /// True when the typed value was outside the range and was clamped.
    pub clamped: bool,
}

/// The typed text is not a value for this control; the message says what to type.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ParseError(pub String);

fn suffixes(unit: Unit) -> &'static [&'static str] {
    match unit {
        Unit::None | Unit::Q | Unit::Velocity => &[""],
        Unit::Percent => &["", "%"],
        Unit::Seconds => &["", "s", "sec", "secs", "ms"],
        Unit::Hz => &["", "hz", "khz", "k"],
        Unit::Cents => &["", "c", "cent", "cents"],
        Unit::Semitones => &["", "st", "semitone", "semitones"],
        Unit::Octaves => &["", "oct", "octave", "octaves"],
        Unit::Db => &["", "db"],
        Unit::Voices => &["", "voice", "voices"],
    }
}

fn example(unit: Unit) -> &'static str {
    match unit {
        Unit::None => "a number",
        Unit::Percent => "a percentage such as 50 or 50%",
        Unit::Seconds => "a time such as 300 ms or 0.3 s",
        Unit::Hz => "a frequency such as 440, 2.5k or 8 kHz",
        Unit::Cents => "cents such as -12",
        Unit::Semitones => "semitones such as +7",
        Unit::Octaves => "octaves such as -1",
        Unit::Db => "decibels such as -12 or -6 dB",
        Unit::Q => "a number such as 4",
        Unit::Voices => "a number of voices such as 4",
        Unit::Velocity => "a number from 1 to 127",
    }
}

/// `-inf`, `- infinity`, `-∞ db` and so on.
fn is_minus_infinity(t: &str) -> bool {
    let Some(rest) = t.strip_prefix('-') else { return false };
    let rest = rest.trim_start();
    let rest = ["infinity", "inf", "∞"].iter().find_map(|w| rest.strip_prefix(w));
    rest.is_some_and(|r| r.is_empty() || r.trim_start() == "db")
}

/// Splits `[+-]?(digits[.digits] | .digits)(e[+-]?digits)?`, spaces, then `[a-z%]*`.
fn split_number(t: &str) -> Option<(&str, &str)> {
    let b = t.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let int = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let frac = digits(&mut i);
        if !int && !frac {
            return None;
        }
    } else if !int {
        return None;
    }
    if i < b.len() && b[i] == b'e' {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if digits(&mut j) {
            i = j;
        }
    }
    let (number, rest) = t.split_at(i);
    let suffix = rest.trim_start();
    suffix.bytes().all(|c| c.is_ascii_lowercase() || c == b'%').then_some((number, suffix))
}

pub fn parse_value(def: &Continuous, text: &str) -> Result<Parsed, ParseError> {
    let bad = || ParseError(format!("Enter {}.", example(def.unit)));
    let lowered: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter(|&c| c != ',')
        .map(|c| if "−–—".contains(c) { '-' } else { c })
        .collect();
    let mut t = lowered.as_str();
    if t.is_empty() {
        return Err(bad());
    }

    if def.unit == Unit::Db && is_minus_infinity(t) {
        return Ok(Parsed { value: def.min, clamped: false });
    }
    if def.unit == Unit::Q
        && let Some(rest) = t.strip_prefix('q')
    {
        t = rest.trim_start();
    }

    let (number, suffix) = split_number(t).ok_or_else(bad)?;
    let n: f64 = number.parse().map_err(|_| bad())?;
    if !n.is_finite() || !suffixes(def.unit).contains(&suffix) {
        return Err(bad());
    }

    let v = match def.unit {
        Unit::Percent => n / 100.0,
        Unit::Seconds if suffix == "ms" || (suffix.is_empty() && n > def.max) => n / 1000.0,
        Unit::Hz if suffix == "khz" || suffix == "k" => n * 1000.0,
        _ => n,
    };

    Ok(Parsed { value: quantise(def, v), clamped: v < def.min || v > def.max })
}
