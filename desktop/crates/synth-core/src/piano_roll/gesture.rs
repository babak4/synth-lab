//! Drag maths for the piano roll (ports `src/core/piano-roll/gesture.ts`, plan T5.3b): moving,
//! resizing, drawing and box-selecting. Stateless; the edit state keeps the gesture's starting data and
//! calls these on every pointer move.
//!
//! Positions arrive as ticks and pitches already converted from pixels. `step` is the snap step in
//! ticks for this gesture, or `None` for free placement (snap off, or Alt held).

use super::edit_ops::{clamp_pitch_delta, clamp_time_delta, shifted};
use super::overlap::note_end;
use super::snap::{snap_floor, snap_round};
use super::viewport::PITCH_MAX;
use crate::contracts::project::Note;
use crate::contracts::time::Ticks;

/// Pointer travel (pixels) before a press becomes a drag.
pub const DRAG_THRESHOLD_PX: f64 = 3.0;

/// Has the pointer moved far enough to count as a drag?
pub fn dragged(dx: f64, dy: f64) -> bool {
    dx.hypot(dy) >= DRAG_THRESHOLD_PX
}

fn signed(t: u64) -> i64 {
    i64::try_from(t).unwrap_or(i64::MAX)
}

/// Where a move drag began.
#[derive(Debug, Clone)]
pub struct MoveStart {
    /// The notes being moved (all selected notes).
    pub originals: Vec<Note>,
    /// The note under the pointer: it is the one that lands on the grid.
    pub anchor: Note,
    /// Where the pointer was when the drag began.
    pub grab_tick: f64,
    pub grab_pitch: i32,
    /// Notes may not end after this.
    pub limit: Ticks,
}

/// A group shift in time and pitch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MoveDeltas {
    pub d_tick: i64,
    pub d_pitch: i32,
}

/// Shifts for a move drag. Time is snapped so the grabbed note's START lands on the grid (the others
/// keep their distance from it), then the group is clamped so nothing leaves 0 to `limit` or 0 to 127.
pub fn move_deltas(g: &MoveStart, tick: f64, pitch: i32, step: Option<u64>) -> MoveDeltas {
    let target = g.anchor.start.0 as f64 + (tick - g.grab_tick);
    let snapped = signed(snap_round(target, step));
    MoveDeltas {
        d_tick: clamp_time_delta(&g.originals, snapped - signed(g.anchor.start.0), g.limit),
        d_pitch: clamp_pitch_delta(&g.originals, pitch - g.grab_pitch),
    }
}

pub fn moved_notes(g: &MoveStart, d: MoveDeltas) -> Vec<Note> {
    shifted(&g.originals, d.d_tick, d.d_pitch)
}

/// Where a resize drag began.
#[derive(Debug, Clone)]
pub struct ResizeStart {
    pub originals: Vec<Note>,
    pub anchor: Note,
    pub grab_tick: f64,
    pub limit: Ticks,
}

/// Change in length for a resize drag. The grabbed note's END lands on the grid; every selected note
/// gets the same change. No note shrinks below one grid step (or one tick with snap off), and a note
/// already shorter than that cannot shrink further, so a resize never makes a zero-length note.
pub fn resize_delta(g: &ResizeStart, tick: f64, step: Option<u64>) -> i64 {
    let anchor_end = note_end(&g.anchor).0;
    let target = anchor_end as f64 + (tick - g.grab_tick);
    let snapped = signed(snap_round(target, step));
    let min_len = step.unwrap_or(1);
    let mut lo = i64::MIN;
    let mut hi = i64::MAX;
    for n in &g.originals {
        lo = lo.max(signed(n.duration.0.min(min_len)) - signed(n.duration.0));
        hi = hi.min(signed(g.limit.0) - signed(note_end(n).0));
    }
    (snapped - signed(anchor_end)).max(lo).min(hi.max(0))
}

pub fn resized_notes(g: &ResizeStart, delta: i64) -> Vec<Note> {
    g.originals
        .iter()
        .map(|n| Note { duration: Ticks(n.duration.0.saturating_add_signed(delta).max(1)), ..n.clone() })
        .collect()
}

/// Where a click-drag on empty grid starts: the cell the pointer went down in.
pub fn draw_start(tick: f64, step: Option<u64>) -> Ticks {
    Ticks(snap_floor(tick, step))
}

/// Length drawn by dragging to `tick`: the end snaps to the grid, and the note is never shorter than one
/// step (one tick with snap off) or longer than the room before `limit`. Dragging left of the start
/// gives the minimum.
pub fn drawn_duration(start: Ticks, tick: f64, step: Option<u64>, limit: Ticks) -> Ticks {
    let end = signed(snap_round(tick, step));
    let min_len = signed(step.unwrap_or(1));
    let len = (end - signed(start.0)).max(min_len).min(signed(limit.0) - signed(start.0));
    Ticks(len.max(1) as u64)
}

/// Length of a plain click: the current note length, trimmed to the room before `limit`.
pub fn click_duration(start: Ticks, length: Ticks, limit: Ticks) -> Ticks {
    length.min(limit - start)
}

/// A selection rectangle in musical space: ticks, and pitch rows (pitch p occupies `[p, p + 1)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Box {
    pub tick0: f64,
    pub tick1: f64,
    pub pitch0: f64,
    pub pitch1: f64,
}

/// A box from two corners given as ticks and fractional pitch rows, in any order.
pub fn make_box(tick_a: f64, pitch_a: f64, tick_b: f64, pitch_b: f64) -> Box {
    Box {
        tick0: tick_a.min(tick_b),
        tick1: tick_a.max(tick_b),
        pitch0: pitch_a.min(pitch_b),
        pitch1: pitch_a.max(pitch_b),
    }
}

/// Fractional pitch row under a y coordinate: pitch p covers `[p, p + 1)`.
pub fn row_at(y: f64, scroll_y: f64, row_height: f64) -> f64 {
    f64::from(PITCH_MAX) + 1.0 - (y + scroll_y) / row_height
}

/// Notes the box touches.
pub fn notes_in_box<'a>(notes: &'a [Note], b: &Box) -> Vec<&'a Note> {
    notes
        .iter()
        .filter(|n| {
            let p = f64::from(n.pitch);
            (n.start.0 as f64) < b.tick1
                && note_end(n).0 as f64 > b.tick0
                && p < b.pitch1
                && p + 1.0 > b.pitch0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::overlap::test_util::n;
    use super::*;

    const LIMIT: Ticks = Ticks(7680);

    #[test]
    fn a_press_that_barely_moves_is_still_a_click() {
        assert!(!dragged(1.0, 1.0));
        assert!(dragged(DRAG_THRESHOLD_PX, 0.0));
        assert!(dragged(0.0, -4.0));
    }

    fn move_start() -> MoveStart {
        let a = n("a", 60, 960, 480);
        // b is off the grid.
        let b = n("b", 64, 1500, 480);
        MoveStart {
            originals: vec![a.clone(), b],
            anchor: a,
            grab_tick: 1000.0,
            grab_pitch: 60,
            limit: LIMIT,
        }
    }

    fn md(d_tick: i64, d_pitch: i32) -> MoveDeltas {
        MoveDeltas { d_tick, d_pitch }
    }

    #[test]
    fn move_lands_the_grabbed_start_on_the_grid_and_keeps_distances() {
        let g = move_start();
        let d = move_deltas(&g, 1500.0, 62, Some(240));
        assert_eq!(d, md(480, 2));
        let out = moved_notes(&g, d);
        assert_eq!(out.iter().map(|q| q.start.0).collect::<Vec<_>>(), [1440, 1980]);
        assert_eq!(out.iter().map(|q| q.pitch).collect::<Vec<_>>(), [62, 66]);
    }

    #[test]
    fn move_snaps_to_the_nearest_line() {
        let g = move_start();
        assert_eq!(move_deltas(&g, 1130.0, 60, Some(240)).d_tick, 240);
        assert_eq!(move_deltas(&g, 1110.0, 60, Some(240)).d_tick, 0);
    }

    #[test]
    fn move_with_snap_off_uses_whole_ticks() {
        assert_eq!(move_deltas(&move_start(), 1037.4, 60, None).d_tick, 37);
    }

    #[test]
    fn move_is_clamped_as_a_group_in_time() {
        let g = move_start();
        assert_eq!(move_deltas(&g, 1000.0 - 5000.0, 60, Some(240)).d_tick, -960);
        assert_eq!(move_deltas(&g, 1000.0 + 99999.0, 60, Some(240)).d_tick, 7680 - 1980);
    }

    #[test]
    fn move_is_clamped_as_a_group_in_pitch() {
        let g = move_start();
        assert_eq!(move_deltas(&g, 1000.0, 200, Some(240)).d_pitch, 127 - 64);
        assert_eq!(move_deltas(&g, 1000.0, -50, Some(240)).d_pitch, -60);
    }

    #[test]
    fn a_drag_back_to_the_start_is_no_move() {
        assert_eq!(move_deltas(&move_start(), 1000.0, 60, Some(240)), md(0, 0));
    }

    fn resize_start() -> ResizeStart {
        // Ends at 1440.
        let a = n("a", 60, 960, 480);
        ResizeStart { originals: vec![a.clone()], anchor: a, grab_tick: 1438.0, limit: LIMIT }
    }

    #[test]
    fn resize_lands_the_end_on_the_grid() {
        let g = resize_start();
        assert_eq!(resize_delta(&g, 1438.0 + 500.0, Some(240)), 480);
        assert_eq!(resized_notes(&g, 480)[0].duration, Ticks(960));
    }

    #[test]
    fn resize_shrinks_but_never_below_one_step() {
        let g = resize_start();
        assert_eq!(resize_delta(&g, 1438.0 - 250.0, Some(240)), -240);
        assert_eq!(resize_delta(&g, 0.0, Some(240)), -240);
    }

    #[test]
    fn resize_with_snap_off_floors_at_one_tick() {
        let d = resize_delta(&resize_start(), -9999.0, None);
        assert_eq!(480 + d, 1);
    }

    #[test]
    fn a_note_shorter_than_the_step_cannot_shrink_only_grow() {
        let short = n("s", 60, 0, 100);
        let gs =
            ResizeStart { originals: vec![short.clone()], anchor: short, grab_tick: 100.0, limit: LIMIT };
        assert_eq!(resize_delta(&gs, 0.0, Some(240)), 0);
        // End goes to 480.
        assert_eq!(resize_delta(&gs, 400.0, Some(240)), 380);
    }

    #[test]
    fn resize_never_grows_past_the_limit() {
        assert_eq!(resize_delta(&resize_start(), 99999.0, Some(240)), 7680 - 1440);
    }

    #[test]
    fn every_selected_note_gets_the_same_change_limited_by_the_most_restrictive() {
        let a = n("a", 60, 960, 480);
        let b = n("b", 64, 0, 300);
        let multi = ResizeStart { originals: vec![a.clone(), b], anchor: a, grab_tick: 1438.0, limit: LIMIT };
        // b (300 ticks) may only shrink to one step (240), so the group shrinks by 60.
        assert_eq!(resize_delta(&multi, 1438.0 - 240.0, Some(240)), -60);
        let lens: Vec<u64> = resized_notes(&multi, 100).iter().map(|q| q.duration.0).collect();
        assert_eq!(lens, [580, 400]);
    }

    #[test]
    fn drawing_starts_in_the_cell_pressed() {
        assert_eq!(draw_start(479.0, Some(240)), Ticks(240));
        assert_eq!(draw_start(481.0, Some(240)), Ticks(480));
        assert_eq!(draw_start(100.4, None), Ticks(100));
    }

    #[test]
    fn drawn_length_follows_the_pointer_at_least_one_step() {
        let s = Ticks(480);
        assert_eq!(drawn_duration(s, 1000.0, Some(240), LIMIT), Ticks(480));
        assert_eq!(drawn_duration(s, 500.0, Some(240), LIMIT), Ticks(240));
        // Dragged backwards.
        assert_eq!(drawn_duration(s, 100.0, Some(240), LIMIT), Ticks(240));
        assert_eq!(drawn_duration(s, 100.0, None, LIMIT), Ticks(1));
        assert_eq!(drawn_duration(s, 481.0, None, LIMIT), Ticks(1));
    }

    #[test]
    fn drawing_never_runs_past_the_end_of_the_song() {
        assert_eq!(drawn_duration(Ticks(7680 - 480), 99999.0, Some(240), LIMIT), Ticks(480));
        assert_eq!(drawn_duration(Ticks(7680 - 100), 99999.0, Some(240), LIMIT), Ticks(100));
    }

    #[test]
    fn a_click_takes_the_current_length_trimmed_to_the_room_left() {
        assert_eq!(click_duration(Ticks(0), Ticks(960), LIMIT), Ticks(960));
        assert_eq!(click_duration(Ticks(7680 - 100), Ticks(960), LIMIT), Ticks(100));
        assert_eq!(click_duration(LIMIT, Ticks(960), LIMIT), Ticks(0));
    }

    fn box_notes() -> Vec<Note> {
        vec![n("a", 60, 0, 480), n("b", 62, 480, 480), n("c", 70, 0, 480)]
    }

    fn in_box(b: &Box) -> Vec<String> {
        notes_in_box(&box_notes(), b).into_iter().map(|q| q.id.clone()).collect()
    }

    #[test]
    fn the_box_takes_corners_in_any_order() {
        assert_eq!(
            make_box(500.0, 63.0, 100.0, 59.5),
            Box { tick0: 100.0, tick1: 500.0, pitch0: 59.5, pitch1: 63.0 }
        );
    }

    #[test]
    fn selects_notes_the_box_touches() {
        assert_eq!(in_box(&make_box(100.0, 60.2, 300.0, 60.8)), ["a"]);
        assert_eq!(in_box(&make_box(0.0, 59.0, 1000.0, 64.0)), ["a", "b"]);
        assert_eq!(in_box(&make_box(500.0, 61.0, 800.0, 62.1)), ["b"]);
        assert_eq!(in_box(&make_box(2000.0, 0.0, 3000.0, 127.0)), [] as [&str; 0]);
        // a ends exactly at 480; b sits on another row.
        assert_eq!(in_box(&make_box(480.0, 60.0, 481.0, 61.0)), [] as [&str; 0]);
    }

    #[test]
    fn touching_only_an_edge_does_not_select() {
        assert_eq!(in_box(&make_box(480.0, 60.0, 600.0, 61.0)), [] as [&str; 0]);
    }

    #[test]
    fn row_at_maps_pixels_to_fractional_rows() {
        assert_eq!(row_at(0.0, 0.0, 16.0), 128.0);
        assert_eq!(row_at(16.0, 0.0, 16.0), 127.0);
        assert_eq!(row_at(8.0, 16.0, 16.0), 126.5);
    }
}
