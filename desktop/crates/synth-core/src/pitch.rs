//! Pitch helpers shared by the engine, keyboard and visualisers (ports `src/core/pitch.ts`).
//! MIDI C4 = 60, A4 = 69.

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// MIDI note number to Hz, with A4 at `a4` Hz (440 in the app).
pub fn mtof(pitch: f64, a4: f64) -> f64 {
    a4 * 2f64.powf((pitch - 69.0) / 12.0)
}

/// Hz to a fractional MIDI note number.
pub fn ftom(hz: f64, a4: f64) -> f64 {
    69.0 + 12.0 * (hz / a4).log2()
}

/// Pitch class (0 = C) of a possibly fractional or negative pitch, rounded like `Math.round`.
fn pitch_class(pitch: f64) -> usize {
    (js_round(pitch) as i64).rem_euclid(12) as usize
}

/// JavaScript's `Math.round`: halves round towards positive infinity.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// 60 is "C4", 61 is "C#4".
pub fn note_name(pitch: f64) -> String {
    let p = js_round(pitch) as i64;
    format!("{}{}", NAMES[pitch_class(pitch)], p.div_euclid(12) - 1)
}

pub fn is_black_key(pitch: f64) -> bool {
    matches!(pitch_class(pitch), 1 | 3 | 6 | 8 | 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_between_pitch_and_frequency() {
        assert!((mtof(69.0, 440.0) - 440.0).abs() < 1e-9);
        assert!((mtof(81.0, 440.0) - 880.0).abs() < 1e-9);
        assert!((ftom(261.625_565_3, 440.0) - 60.0).abs() < 1e-6);
    }

    #[test]
    fn names_notes_and_black_keys() {
        assert_eq!(note_name(60.0), "C4");
        assert_eq!(note_name(61.0), "C#4");
        assert_eq!(note_name(0.0), "C-1");
        assert_eq!(note_name(-1.0), "B-2");
        assert_eq!(note_name(127.0), "G9");
        assert!(is_black_key(61.0));
        assert!(!is_black_key(60.0));
        assert!(is_black_key(-2.0));
    }
}
