//! The piano column and pitch lanes of the piano roll (ports `src/core/piano-roll/keys.ts`,
//! plan T5.3a).

use super::viewport::{PITCH_MAX, Size, Viewport, visible_range};
use crate::pitch::{is_black_key, note_name};

#[derive(Debug, Clone, PartialEq)]
pub struct KeyRow {
    pub pitch: u8,
    /// Grid-area pixels.
    pub y: f64,
    pub h: f64,
    pub black: bool,
    /// Text for the key ("C4"), or `None` where the row is too thin or the key is not worth labelling.
    pub label: Option<String>,
}

/// At or above this row height every white key is labelled; below it only the Cs are.
pub const LABEL_ALL_WHITE_AT: f64 = 18.0;
/// Below this nothing is labelled at all.
pub const LABEL_MIN_ROW: f64 = 9.0;

pub fn pitch_label(pitch: u8, row_height: f64) -> Option<String> {
    let p = f64::from(pitch);
    if row_height < LABEL_MIN_ROW {
        None
    } else if pitch.is_multiple_of(12) || (row_height >= LABEL_ALL_WHITE_AT && !is_black_key(p)) {
        Some(note_name(p))
    } else {
        None
    }
}

/// Rows that are at least partly on screen, highest pitch first.
pub fn key_rows(vp: &Viewport, size: Size) -> Vec<KeyRow> {
    let range = visible_range(vp, size);
    (range.pitch_lo..=range.pitch_hi)
        .rev()
        .map(|pitch| KeyRow {
            pitch,
            y: f64::from(PITCH_MAX - pitch) * vp.row_height - vp.scroll_y,
            h: vp.row_height,
            black: is_black_key(f64::from(pitch)),
            label: pitch_label(pitch, vp.row_height),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The top row is pitch 67.
    const VP: Viewport =
        Viewport { scroll_tick: 0.0, scroll_y: 16.0 * 60.0, px_per_tick: 0.1, row_height: 16.0 };
    const SIZE: Size = Size::new(800.0, 100.0);

    #[test]
    fn always_labels_the_cs_when_there_is_room_with_c4_as_middle_c() {
        assert_eq!(pitch_label(60, 12.0).as_deref(), Some("C4"));
        assert_eq!(pitch_label(72, 10.0).as_deref(), Some("C5"));
        assert_eq!(pitch_label(0, 12.0).as_deref(), Some("C-1"));
    }

    #[test]
    fn labels_every_white_key_only_on_tall_rows_never_black_keys() {
        assert_eq!(pitch_label(62, LABEL_ALL_WHITE_AT - 1.0), None);
        assert_eq!(pitch_label(62, LABEL_ALL_WHITE_AT).as_deref(), Some("D4"));
        assert_eq!(pitch_label(61, 32.0), None);
    }

    #[test]
    fn labels_nothing_on_very_thin_rows() {
        assert_eq!(pitch_label(60, LABEL_MIN_ROW - 1.0), None);
    }

    #[test]
    fn lists_the_rows_on_screen_highest_first_with_their_positions() {
        let rows = key_rows(&VP, SIZE);
        assert_eq!((rows[0].pitch, rows[0].y, rows[0].h), (67, 0.0, 16.0));
        assert_eq!((rows[1].pitch, rows[1].y), (66, 16.0));
        let last = rows.last().unwrap();
        assert!(last.y < SIZE.height);
        assert!(last.y + last.h >= SIZE.height - 16.0);
    }

    #[test]
    fn flags_black_keys_correctly() {
        for r in key_rows(&VP, SIZE) {
            assert_eq!(r.black, [1, 3, 6, 8, 10].contains(&(r.pitch % 12)));
        }
    }

    #[test]
    fn rows_are_contiguous() {
        let rows = key_rows(&Viewport { scroll_y: 123.5, ..VP }, SIZE);
        for w in rows.windows(2) {
            assert!((w[1].y - (w[0].y + w[0].h)).abs() < 1e-9);
        }
        assert!(rows[0].y <= 0.0);
    }

    #[test]
    fn covers_0_to_127_exactly_when_everything_fits() {
        let rows =
            key_rows(&Viewport { scroll_y: 0.0, row_height: 8.0, ..VP }, Size::new(100.0, 128.0 * 8.0));
        assert_eq!(rows.len(), 128);
        assert_eq!(rows[0].pitch, 127);
        assert_eq!(rows.last().unwrap().pitch, 0);
    }

    #[test]
    fn includes_the_middle_c_label_where_visible() {
        let rows = key_rows(&VP, Size::new(100.0, 200.0));
        let c4 = rows.iter().find(|r| r.pitch == 60).unwrap();
        assert_eq!(c4.label.as_deref(), Some("C4"));
    }
}
