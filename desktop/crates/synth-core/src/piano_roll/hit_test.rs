//! Hit testing for the piano roll (ports `src/core/piano-roll/hit-test.ts`, plan T5.3b): which note is
//! under the pointer, and is the pointer on its body (move) or its right-edge handle (resize)? Works on
//! grid-area pixels.
//!
//! The row is matched exactly (including the 1 px gap between rows, so notes are easy to hit), and the
//! x range is the drawn rectangle widened by [`HIT_TOLERANCE_PX`], so a note a few pixels wide is still
//! grabbable and the resize handle can be caught just outside the edge.

use super::notes::{NoteIndex, note_rect};
use super::viewport::{Viewport, x_to_tick, y_to_pitch};
use crate::contracts::project::Note;

/// Width of the resize handle at the right edge of a wide note.
pub const RESIZE_HANDLE_PX: f64 = 8.0;
/// Narrowest the handle gets on a narrow note, so a body remains to grab.
pub const RESIZE_HANDLE_MIN_PX: f64 = 3.0;
/// How far outside a note's rectangle still counts as on it.
pub const HIT_TOLERANCE_PX: f64 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitZone {
    Body,
    Resize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteHit<'a> {
    pub note: &'a Note,
    pub zone: HitZone,
}

/// Pixel width of the resize handle for a note drawn `w` px wide: a third of it, between 3 and 8 px.
pub fn handle_width(w: f64) -> f64 {
    RESIZE_HANDLE_PX.min(RESIZE_HANDLE_MIN_PX.max(w / 3.0))
}

/// The note under `(x, y)`, if any, and which part of it.
pub fn hit_test<'a>(index: &'a NoteIndex, vp: &Viewport, x: f64, y: f64) -> Option<NoteHit<'a>> {
    if x.is_nan() || y.is_nan() || x < 0.0 || y < 0.0 {
        return None;
    }
    let pitch = y_to_pitch(vp, y);
    let tick = x_to_tick(vp, x);
    let tol = HIT_TOLERANCE_PX / vp.px_per_tick;
    // (note, distance, rect x, rect width)
    let mut best: Option<(&Note, f64, f64, f64)> = None;
    for n in index.query(tick - tol, tick + tol, pitch, pitch) {
        let r = note_rect(n, vp);
        let dist = if x < r.x {
            r.x - x
        } else if x > r.x + r.w {
            x - (r.x + r.w)
        } else {
            0.0
        };
        if dist > HIT_TOLERANCE_PX {
            continue;
        }
        // Closest rectangle wins; between equals, the later note (the one drawn on top).
        let better = best.is_none_or(|(b, bd, _, _)| dist < bd || (dist == bd && n.start >= b.start));
        if better {
            best = Some((n, dist, r.x, r.w));
        }
    }
    let (note, _, rx, rw) = best?;
    let zone = if x >= rx + rw - handle_width(rw) { HitZone::Resize } else { HitZone::Body };
    Some(NoteHit { note, zone })
}

#[cfg(test)]
mod tests {
    use super::super::overlap::test_util::n;
    use super::super::viewport::{pitch_to_y, tick_to_x};
    use super::*;

    const VP: Viewport = Viewport { scroll_tick: 0.0, scroll_y: 0.0, px_per_tick: 0.1, row_height: 16.0 };

    fn row_mid(pitch: u8) -> f64 {
        pitch_to_y(&VP, f64::from(pitch)) + VP.row_height / 2.0
    }

    /// a: x 96 to 192.
    fn index() -> NoteIndex {
        NoteIndex::new(&[n("a", 60, 960, 960), n("b", 62, 960, 960)])
    }

    fn hit(index: &NoteIndex, vp: &Viewport, x: f64, y: f64) -> Option<(String, HitZone)> {
        hit_test(index, vp, x, y).map(|h| (h.note.id.clone(), h.zone))
    }

    #[allow(clippy::unnecessary_wraps)]
    fn at(id: &str, zone: HitZone) -> Option<(String, HitZone)> {
        Some((id.to_owned(), zone))
    }

    fn ax() -> f64 {
        tick_to_x(&VP, 960.0)
    }

    #[test]
    fn the_middle_of_a_note_is_its_body() {
        assert_eq!(hit(&index(), &VP, ax() + 40.0, row_mid(60)), at("a", HitZone::Body));
    }

    #[test]
    fn the_last_pixels_of_the_right_edge_are_the_resize_handle() {
        // Drawn width is duration * px - 1.
        let right = ax() + 96.0 - 1.0;
        assert_eq!(hit(&index(), &VP, right - 2.0, row_mid(60)), at("a", HitZone::Resize));
        assert_eq!(hit(&index(), &VP, right - RESIZE_HANDLE_PX - 2.0, row_mid(60)), at("a", HitZone::Body));
    }

    #[test]
    fn just_outside_the_right_edge_grabs_the_handle_further_out_misses() {
        let right = ax() + 96.0 - 1.0;
        assert_eq!(hit(&index(), &VP, right + HIT_TOLERANCE_PX - 0.5, row_mid(60)), at("a", HitZone::Resize));
        assert_eq!(hit(&index(), &VP, right + HIT_TOLERANCE_PX + 2.0, row_mid(60)), None);
        assert_eq!(hit(&index(), &VP, ax() - HIT_TOLERANCE_PX - 2.0, row_mid(60)), None);
    }

    #[test]
    fn matches_the_row_exactly_including_the_gap() {
        let top = pitch_to_y(&VP, 60.0);
        assert_eq!(hit(&index(), &VP, ax() + 40.0, top + 0.2).unwrap().0, "a");
        assert_eq!(hit(&index(), &VP, ax() + 40.0, top + VP.row_height - 0.2).unwrap().0, "a");
        assert_eq!(hit(&index(), &VP, ax() + 40.0, row_mid(61)), None);
    }

    #[test]
    fn picks_the_right_note_when_several_share_a_time() {
        assert_eq!(hit(&index(), &VP, ax() + 40.0, row_mid(62)).unwrap().0, "b");
    }

    #[test]
    fn a_narrow_note_keeps_a_body() {
        assert_eq!(handle_width(100.0), RESIZE_HANDLE_PX);
        assert_eq!(handle_width(12.0), 4.0);
        assert_eq!(handle_width(2.0), 3.0);
        // 20 px wide: the handle is about 6.3 px.
        let thin = NoteIndex::new(&[n("t", 60, 0, 200)]);
        assert_eq!(hit(&thin, &VP, 2.0, row_mid(60)), at("t", HitZone::Body));
        assert_eq!(hit(&thin, &VP, 18.0, row_mid(60)), at("t", HitZone::Resize));
    }

    #[test]
    fn adjacent_notes_of_one_pitch_the_nearer_wins_at_the_seam() {
        let seam = NoteIndex::new(&[n("x", 60, 0, 960), n("y", 60, 960, 960)]);
        let edge = tick_to_x(&VP, 960.0);
        assert_eq!(hit(&seam, &VP, edge - 1.4, row_mid(60)), at("x", HitZone::Resize));
        assert_eq!(hit(&seam, &VP, edge + 1.4, row_mid(60)), at("y", HitZone::Body));
    }

    #[test]
    fn works_when_scrolled_and_zoomed() {
        let moved = Viewport { scroll_tick: 480.0, scroll_y: 100.0, px_per_tick: 0.25, row_height: 20.0 };
        let x = tick_to_x(&moved, 1000.0);
        let y = pitch_to_y(&moved, 60.0) + 10.0;
        assert_eq!(hit(&index(), &moved, x, y).unwrap().0, "a");
    }

    #[test]
    fn nothing_at_negative_coordinates_or_on_an_empty_roll() {
        assert_eq!(hit(&index(), &VP, -5.0, row_mid(60)), None);
        assert_eq!(hit(&index(), &VP, 100.0, -1.0), None);
        assert_eq!(hit(&NoteIndex::new(&[]), &VP, 100.0, 100.0), None);
        assert_eq!(hit(&index(), &VP, f64::NAN, 100.0), None);
    }
}
