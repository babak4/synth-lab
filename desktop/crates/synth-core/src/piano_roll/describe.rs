//! Plain-language descriptions of notes and positions for the piano roll's live status line (ports
//! `src/core/piano-roll/describe.ts`, plan T5.3b), so screen readers hear the same wording the tests
//! check.

use super::grid::beat_ticks;
use super::snap::describe_length;
use crate::contracts::project::{Note, TimeSignature};
use crate::contracts::time::Ticks;
use crate::pitch::note_name;

/// "bar 2, beat 3", with "plus 120 ticks" when off the beat. Bars and beats count from 1.
pub fn describe_position(tick: Ticks, sig: TimeSignature) -> String {
    let t = tick.0;
    let bar = sig.ticks_per_bar().0;
    let beat = beat_ticks(sig);
    let in_bar = t % bar;
    let rest = in_bar % beat;
    let text = format!("bar {}, beat {}", t / bar + 1, in_bar / beat + 1);
    match rest {
        0 => text,
        1 => format!("{text} plus 1 tick"),
        _ => format!("{text} plus {rest} ticks"),
    }
}

/// "C4 quarter note at bar 1, beat 1".
pub fn describe_note(n: &Note, sig: TimeSignature) -> String {
    format!(
        "{} {} at {}",
        note_name(f64::from(n.pitch)),
        describe_length(n.duration.0),
        describe_position(n.start, sig)
    )
}

/// "1 note", "3 notes" for any noun with a plain plural.
pub fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// "1 note" / "3 notes".
pub fn count_notes(n: usize) -> String {
    plural(n, "note")
}

#[cfg(test)]
mod tests {
    use super::super::overlap::test_util::n;
    use super::*;

    const FOUR: TimeSignature = TimeSignature::FOUR_FOUR;
    const SIX8: TimeSignature = TimeSignature::SIX_EIGHT;

    fn pos(t: u64, sig: TimeSignature) -> String {
        describe_position(Ticks(t), sig)
    }

    #[test]
    fn counts_bars_and_beats_from_one() {
        assert_eq!(pos(0, FOUR), "bar 1, beat 1");
        assert_eq!(pos(960, FOUR), "bar 1, beat 2");
        assert_eq!(pos(3840 + 2 * 960, FOUR), "bar 2, beat 3");
    }

    #[test]
    fn says_how_far_off_the_beat_it_is() {
        assert_eq!(pos(1200, FOUR), "bar 1, beat 2 plus 240 ticks");
        assert_eq!(pos(1, FOUR), "bar 1, beat 1 plus 1 tick");
    }

    #[test]
    fn six_eight_has_two_dotted_quarter_beats_per_bar() {
        assert_eq!(pos(1440, SIX8), "bar 1, beat 2");
        assert_eq!(pos(2880, SIX8), "bar 2, beat 1");
    }

    #[test]
    fn names_pitch_length_and_place() {
        assert_eq!(describe_note(&n("a", 60, 0, 960), FOUR), "C4 quarter note at bar 1, beat 1");
        assert_eq!(describe_note(&n("a", 61, 3840, 1440), FOUR), "C#4 dotted quarter note at bar 2, beat 1");
    }

    #[test]
    fn pluralises() {
        assert_eq!(count_notes(1), "1 note");
        assert_eq!(count_notes(3), "3 notes");
        assert_eq!(plural(0, "track"), "0 tracks");
    }
}
