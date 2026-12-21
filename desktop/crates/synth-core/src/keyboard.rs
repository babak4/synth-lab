//! Laptop-keyboard player mapping and on-screen keyboard geometry (plan R5.5 and R5.6; ports
//! `src/core/keyboard.ts` and `src/core/keyboard-layout.ts`, PRD §5).
//!
//! Keys are identified by physical position, written as DOM `KeyboardEvent.code` strings
//! (`"KeyA"`, `"Semicolon"`, `"Digit2"`), so the mapping works unchanged on QWERTY, AZERTY and
//! QWERTZ. The UI turns egui's `physical_key` into one of these codes.
//!
//! Two manuals, like a two-tier organ: the lower one (Z row + S row) starts at C3, the upper one
//! (Q row + number row) at C4, so they overlap by an octave.

use std::collections::BTreeMap;

use crate::pitch::is_black_key;

/// Note keys and their semitones above C3 (MIDI 48) at the default octave.
const OFFSETS: [(&str, u8); 37] = [
    // Lower manual, white keys: C3 … E4
    ("KeyZ", 0),
    ("KeyX", 2),
    ("KeyC", 4),
    ("KeyV", 5),
    ("KeyB", 7),
    ("KeyN", 9),
    ("KeyM", 11),
    ("Comma", 12),
    ("Period", 14),
    ("Slash", 16),
    // Lower manual, black keys (they sit between the whites above them)
    ("KeyS", 1),
    ("KeyD", 3),
    ("KeyG", 6),
    ("KeyH", 8),
    ("KeyJ", 10),
    ("KeyL", 13),
    ("Semicolon", 15),
    // Upper manual, white keys: C4 … G5
    ("KeyQ", 12),
    ("KeyW", 14),
    ("KeyE", 16),
    ("KeyR", 17),
    ("KeyT", 19),
    ("KeyY", 21),
    ("KeyU", 23),
    ("KeyI", 24),
    ("KeyO", 26),
    ("KeyP", 28),
    ("BracketLeft", 29),
    ("BracketRight", 31),
    // Upper manual, black keys
    ("Digit2", 13),
    ("Digit3", 15),
    ("Digit5", 18),
    ("Digit6", 20),
    ("Digit7", 22),
    ("Digit9", 25),
    ("Digit0", 27),
    ("Equal", 30),
];

/// C3: the lowest key of the lower manual at octave 0.
pub const BASE_PITCH: u8 = 48;
pub const MIN_OCTAVE: i32 = -3;
pub const MAX_OCTAVE: i32 = 2;
pub const VELOCITY_STEP: i32 = 16;

/// Every note key's code, lower manual first.
pub fn note_codes() -> impl Iterator<Item = &'static str> {
    OFFSETS.iter().map(|&(code, _)| code)
}

/// Rounds (like `Math.round`) and clamps an octave offset to `MIN_OCTAVE..=MAX_OCTAVE`.
pub fn clamp_octave(octave: f64) -> i32 {
    ((octave + 0.5).floor() as i32).clamp(MIN_OCTAVE, MAX_OCTAVE)
}

/// MIDI pitch for a key code at an octave offset, or `None` if the key is not a note or the pitch
/// is off the keyboard.
pub fn pitch_for_code(code: &str, octave: i32) -> Option<u8> {
    let &(_, off) = OFFSETS.iter().find(|&&(c, _)| c == code)?;
    let p = i32::from(BASE_PITCH) + i32::from(off) + 12 * octave.clamp(MIN_OCTAVE, MAX_OCTAVE);
    u8::try_from(p).ok().filter(|&p| p <= 127)
}

/// Up or down a velocity step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
}

/// Velocity ±16, clamped to 1–127.
pub fn step_velocity(velocity: f64, dir: Step) -> u8 {
    let v = (velocity + 0.5).floor() as i32;
    let d = match dir {
        Step::Up => VELOCITY_STEP,
        Step::Down => -VELOCITY_STEP,
    };
    (v + d).clamp(1, 127) as u8
}

/// The key cap printed on a US keyboard for a code (`KeyZ` is `Z`, `Comma` is `,`).
pub fn default_label(code: &str) -> String {
    let us = match code {
        "Comma" => Some(","),
        "Period" => Some("."),
        "Slash" => Some("/"),
        "Semicolon" => Some(";"),
        "BracketLeft" => Some("["),
        "BracketRight" => Some("]"),
        "Equal" => Some("="),
        _ => None,
    };
    if let Some(l) = us {
        return l.to_owned();
    }
    code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).unwrap_or(code).to_owned()
}

/// Pitch to laptop key label for the keys reachable at `octave`. Where two keys give one pitch
/// (the overlap) the lower manual wins.
pub fn labels_for_octave(octave: i32, label: impl Fn(&str) -> String) -> BTreeMap<u8, String> {
    let mut out = BTreeMap::new();
    for code in note_codes() {
        if let Some(p) = pitch_for_code(code, octave) {
            out.entry(p).or_insert_with(|| label(code));
        }
    }
    out
}

/// True for the key that produces a question mark (the logical key, not the physical one). `?`
/// is reserved for "help for the focused control" and never plays a note, whichever physical key
/// produces it on the user's layout.
pub fn is_help_key(key: &str) -> bool {
    key == "?"
}

// ---------------------------------------------------------------------------------------------
// On-screen keyboard geometry (`keyboard-layout.ts`). Pure; the widget only draws what this returns.

/// One key's rectangle, in layout units (points at scale 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyRect {
    pub pitch: u8,
    pub black: bool,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl KeyRect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A run of piano keys, sorted by pitch.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardLayout {
    pub keys: Vec<KeyRect>,
    pub width: f32,
    pub height: f32,
}

impl KeyboardLayout {
    /// The left edge of a key, for scrolling a pitch into view (0 when it is not on the keyboard).
    pub fn x_of(&self, pitch: u8) -> f32 {
        self.keys.iter().find(|k| k.pitch == pitch).map_or(0.0, |k| k.x)
    }
}

/// A0 … C8, the 88 keys of a piano.
pub const FULL_RANGE: (u8, u8) = (21, 108);
/// C2 … C7.
pub const SIXTY_ONE: (u8, u8) = (36, 96);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dimensions {
    pub white_w: f32,
    pub white_h: f32,
    pub black_w: f32,
    pub black_h: f32,
}

pub const DEFAULT_DIMENSIONS: Dimensions =
    Dimensions { white_w: 24.0, white_h: 104.0, black_w: 15.0, black_h: 64.0 };

/// Whites are laid edge to edge; each black key straddles the join between its two white
/// neighbours.
pub fn layout_keys(lo: u8, hi: u8, dim: Dimensions) -> KeyboardLayout {
    let mut keys = Vec::new();
    let mut whites = 0u16;
    let mut last_white_x: Option<f32> = None;
    for pitch in lo..=hi {
        if is_black_key(f64::from(pitch)) {
            // The white key just below sits to its left; the join is at its right edge. A black
            // key at the bottom of the range sits at the left edge.
            let join = last_white_x.map_or(0.0, |x| x + dim.white_w);
            keys.push(KeyRect {
                pitch,
                black: true,
                x: join - dim.black_w / 2.0,
                y: 0.0,
                w: dim.black_w,
                h: dim.black_h,
            });
        } else {
            let x = f32::from(whites) * dim.white_w;
            keys.push(KeyRect { pitch, black: false, x, y: 0.0, w: dim.white_w, h: dim.white_h });
            last_white_x = Some(x);
            whites += 1;
        }
    }
    KeyboardLayout { keys, width: f32::from(whites) * dim.white_w, height: dim.white_h }
}

/// The key under (x, y). Black keys are on top, so they win where they overlap a white key.
pub fn pitch_at(layout: &KeyboardLayout, x: f32, y: f32) -> Option<u8> {
    let hit =
        |black: bool| layout.keys.iter().find(|k| k.black == black && k.contains(x, y)).map(|k| k.pitch);
    hit(true).or_else(|| hit(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pitch::note_name;

    fn names(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| note_name(f64::from(pitch_for_code(c, 0).unwrap()))).collect()
    }

    #[test]
    fn lower_manual_whites_are_c3_to_e4() {
        let codes = ["KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM", "Comma", "Period", "Slash"];
        assert_eq!(names(&codes), ["C3", "D3", "E3", "F3", "G3", "A3", "B3", "C4", "D4", "E4"]);
    }

    #[test]
    fn lower_manual_blacks() {
        let codes = ["KeyS", "KeyD", "KeyG", "KeyH", "KeyJ", "KeyL", "Semicolon"];
        assert_eq!(names(&codes), ["C#3", "D#3", "F#3", "G#3", "A#3", "C#4", "D#4"]);
    }

    #[test]
    fn upper_manual_whites_are_c4_to_g5() {
        let codes = [
            "KeyQ",
            "KeyW",
            "KeyE",
            "KeyR",
            "KeyT",
            "KeyY",
            "KeyU",
            "KeyI",
            "KeyO",
            "KeyP",
            "BracketLeft",
            "BracketRight",
        ];
        let want = ["C4", "D4", "E4", "F4", "G4", "A4", "B4", "C5", "D5", "E5", "F5", "G5"];
        assert_eq!(names(&codes), want);
    }

    #[test]
    fn upper_manual_blacks() {
        let codes = ["Digit2", "Digit3", "Digit5", "Digit6", "Digit7", "Digit9", "Digit0", "Equal"];
        assert_eq!(names(&codes), ["C#4", "D#4", "F#4", "G#4", "A#4", "C#5", "D#5", "F#5"]);
    }

    #[test]
    fn has_37_note_keys() {
        assert_eq!(note_codes().count(), 37);
    }

    #[test]
    fn the_manuals_overlap_by_an_octave() {
        assert_eq!(pitch_for_code("Comma", 0), pitch_for_code("KeyQ", 0));
        assert_eq!(pitch_for_code("Slash", 0), pitch_for_code("KeyE", 0));
        assert_eq!(pitch_for_code("Semicolon", 0), pitch_for_code("Digit3", 0));
    }

    #[test]
    fn maps_by_physical_position() {
        assert_eq!(pitch_for_code("KeyQ", 0), Some(60));
        assert_eq!(pitch_for_code("KeyZ", 0), Some(48));
    }

    #[test]
    fn ignores_keys_that_are_not_notes() {
        for c in [
            "Space", "Enter", "Tab", "ArrowUp", "Digit1", "Digit4", "Digit8", "Minus", "KeyA", "KeyF",
            "KeyK", "Quote",
        ] {
            assert_eq!(pitch_for_code(c, 0), None, "{c}");
        }
    }

    #[test]
    fn octaves_move_both_manuals_by_12() {
        assert_eq!(pitch_for_code("KeyZ", 1), Some(60));
        assert_eq!(pitch_for_code("KeyZ", -1), Some(36));
        assert_eq!(pitch_for_code("KeyQ", 2), Some(84));
    }

    #[test]
    fn clamps_the_octave_so_the_player_stays_inside_c0_to_c8() {
        assert_eq!(clamp_octave(9.0), MAX_OCTAVE);
        assert_eq!(clamp_octave(-9.0), MIN_OCTAVE);
        assert_eq!(clamp_octave(0.6), 1);
        for o in [MIN_OCTAVE, MAX_OCTAVE] {
            let ps: Vec<u8> = note_codes().map(|c| pitch_for_code(c, o).unwrap()).collect();
            assert!(*ps.iter().min().unwrap() >= 12);
            assert!(*ps.iter().max().unwrap() <= 108);
        }
        assert_eq!(pitch_for_code("KeyZ", MIN_OCTAVE), Some(12));
    }

    #[test]
    fn velocity_steps_by_16_within_1_to_127() {
        assert_eq!(step_velocity(96.0, Step::Up), 112);
        assert_eq!(step_velocity(96.0, Step::Down), 80);
        assert_eq!(step_velocity(120.0, Step::Up), 127);
        assert_eq!(step_velocity(10.0, Step::Down), 1);
        assert_eq!(step_velocity(1.0, Step::Down), 1);
    }

    #[test]
    fn labels_keys_as_printed_on_a_us_keyboard() {
        let got: Vec<String> = ["KeyZ", "Digit2", "Comma", "Slash", "BracketLeft", "Equal", "Semicolon"]
            .map(default_label)
            .into();
        assert_eq!(got, ["Z", "2", ",", "/", "[", "=", ";"]);
    }

    #[test]
    fn labels_the_reachable_keys_with_the_lower_manual_winning_the_overlap() {
        let l = labels_for_octave(0, default_label);
        assert_eq!(l[&48], "Z");
        assert_eq!(l[&60], ",");
        assert_eq!(l[&79], "]");
        // C3 … G5 is 32 consecutive semitones; 37 keys less the 5 overlapping pitches.
        assert_eq!(l.len(), 32);
        assert_eq!(l.keys().copied().collect::<Vec<_>>(), (48..80).collect::<Vec<u8>>());
    }

    #[test]
    fn treats_question_mark_as_the_help_key() {
        assert!(is_help_key("?"));
        assert!(!is_help_key("/"));
        assert!(!is_help_key("q"));
    }

    // keyboard-layout.test.ts

    const D: Dimensions = DEFAULT_DIMENSIONS;

    #[test]
    fn a_61_key_keyboard_has_36_whites_and_25_blacks() {
        let l = layout_keys(SIXTY_ONE.0, SIXTY_ONE.1, D);
        assert_eq!(l.keys.len(), 61);
        assert_eq!(l.keys.iter().filter(|k| !k.black).count(), 36);
        assert_eq!(l.keys.iter().filter(|k| k.black).count(), 25);
        assert_eq!(l.width, 36.0 * D.white_w);
    }

    #[test]
    fn the_full_piano_has_88_keys() {
        let l = layout_keys(FULL_RANGE.0, FULL_RANGE.1, D);
        assert_eq!(l.keys.len(), 88);
        assert_eq!(l.keys.iter().filter(|k| !k.black).count(), 52);
        assert_eq!(l.keys.iter().filter(|k| k.black).count(), 36);
    }

    #[test]
    fn whites_tile_edge_to_edge_in_pitch_order() {
        let l = layout_keys(36, 96, D);
        for (i, k) in l.keys.iter().filter(|k| !k.black).enumerate() {
            assert_eq!(k.x, i as f32 * D.white_w);
        }
        assert!(l.keys.windows(2).all(|w| w[0].pitch < w[1].pitch));
    }

    #[test]
    fn each_black_key_straddles_the_join_of_its_neighbours() {
        let l = layout_keys(36, 96, D);
        let by = |p: u8| l.keys.iter().find(|k| k.pitch == p).unwrap();
        for k in l.keys.iter().filter(|k| k.black) {
            let (left, right) = (by(k.pitch - 1), by(k.pitch + 1));
            assert!((k.x + k.w / 2.0 - (left.x + left.w)).abs() < 1e-6, "pitch {}", k.pitch);
            assert!((k.x + k.w / 2.0 - right.x).abs() < 1e-6);
            assert!(k.h < left.h);
        }
    }

    #[test]
    fn puts_c4_14_whites_in_from_c2() {
        assert_eq!(layout_keys(36, 96, D).x_of(60), 14.0 * D.white_w);
    }

    #[test]
    fn pitch_at_finds_whites_and_blacks_win_their_area() {
        let l = layout_keys(36, 96, D);
        assert_eq!(pitch_at(&l, 2.0, 90.0), Some(36));
        assert_eq!(pitch_at(&l, D.white_w + 3.0, 100.0), Some(38));
        let cs = *l.keys.iter().find(|k| k.pitch == 37).unwrap();
        assert_eq!(pitch_at(&l, cs.x + cs.w / 2.0, 10.0), Some(37));
        assert_eq!(pitch_at(&l, cs.x + 2.0, D.black_h + 8.0), Some(36));
        assert_eq!(pitch_at(&l, cs.x + cs.w - 2.0, D.black_h + 8.0), Some(38));
    }

    #[test]
    fn pitch_at_is_none_outside_the_keyboard() {
        let l = layout_keys(36, 96, D);
        assert_eq!(pitch_at(&l, -1.0, 10.0), None);
        assert_eq!(pitch_at(&l, l.width + 1.0, 10.0), None);
        assert_eq!(pitch_at(&l, 10.0, D.white_h + 1.0), None);
    }

    #[test]
    fn every_key_is_hittable_at_its_own_centre() {
        let l = layout_keys(36, 96, D);
        for k in &l.keys {
            let y = if k.black { k.h / 2.0 } else { k.h - 4.0 };
            assert_eq!(pitch_at(&l, k.x + k.w / 2.0, y), Some(k.pitch), "pitch {}", k.pitch);
        }
    }
}
