//! Note layout and culling for the piano roll (ports `src/core/piano-roll/notes.ts`, plan T5.3a).
//! Only notes that intersect the visible window become rectangles, found by binary search, so 5,000+
//! notes cost the same per frame as the handful on screen.
//!
//! The TS `indexFor` cache (a `WeakMap` keyed by array identity) has no Rust equivalent: the caller
//! keeps a [`NoteIndex`] and rebuilds it when the track's notes change.

use super::viewport::{Size, Viewport, pitch_to_y, tick_to_x, visible_range};
use crate::contracts::project::Note;

/// A note's rectangle in grid-area pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRect {
    pub id: String,
    pub pitch: u8,
    pub velocity: u8,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Narrowest a note is drawn, so a very short note stays visible when zoomed out.
pub const MIN_NOTE_WIDTH: f64 = 2.0;
/// Gap left between vertically adjacent notes, in pixels.
pub const NOTE_GAP: f64 = 1.0;

/// Notes sorted by start with a running maximum of their ends, which makes range queries O(log n + k).
#[derive(Debug, Clone, Default)]
pub struct NoteIndex {
    sorted: Vec<Note>,
    /// `max_end[i]` is the largest end tick among `sorted[..=i]`; non-decreasing.
    max_end: Vec<u64>,
    farthest_end: u64,
}

impl NoteIndex {
    pub fn new(notes: &[Note]) -> Self {
        let mut sorted = notes.to_vec();
        sorted.sort_by_key(|n| (n.start, n.pitch));
        let mut run = 0;
        let max_end = sorted
            .iter()
            .map(|n| {
                run = run.max(n.start.0 + n.duration.0);
                run
            })
            .collect();
        NoteIndex { sorted, max_end, farthest_end: run }
    }

    /// The notes by start, then pitch.
    pub fn sorted(&self) -> &[Note] {
        &self.sorted
    }

    /// The running maximum of note ends.
    pub fn max_end(&self) -> &[u64] {
        &self.max_end
    }

    /// Largest end tick of any note (0 when empty).
    pub fn farthest_end(&self) -> u64 {
        self.farthest_end
    }

    /// Notes overlapping `[tick_from, tick_to)` in time and within `[pitch_lo, pitch_hi]`, by start
    /// then pitch.
    pub fn query(&self, tick_from: f64, tick_to: f64, pitch_lo: u8, pitch_hi: u8) -> Vec<&Note> {
        // First position whose running max end passes tick_from: nothing before it can still sound there.
        let first = self.max_end.partition_point(|&end| end as f64 <= tick_from);
        self.sorted[first..]
            .iter()
            .take_while(|n| (n.start.0 as f64) < tick_to)
            .filter(|n| {
                (n.start.0 + n.duration.0) as f64 > tick_from && (pitch_lo..=pitch_hi).contains(&n.pitch)
            })
            .collect()
    }
}

pub fn note_rect(n: &Note, vp: &Viewport) -> NoteRect {
    NoteRect {
        id: n.id.clone(),
        pitch: n.pitch,
        velocity: n.velocity,
        x: tick_to_x(vp, n.start.0 as f64),
        y: pitch_to_y(vp, f64::from(n.pitch)) + NOTE_GAP / 2.0,
        w: MIN_NOTE_WIDTH.max(n.duration.0 as f64 * vp.px_per_tick - NOTE_GAP),
        h: (vp.row_height - NOTE_GAP).max(2.0),
    }
}

/// Rectangles for the notes that are on screen.
pub fn layout_visible_notes(index: &NoteIndex, vp: &Viewport, size: Size) -> Vec<NoteRect> {
    let r = visible_range(vp, size);
    index
        .query(r.tick_from, r.tick_to, r.pitch_lo, r.pitch_hi)
        .into_iter()
        .map(|n| note_rect(n, vp))
        .collect()
}

/// Opacity for a note's fill: soft notes pale, hard notes solid, never invisible. 1 is 0.3, 127 is 1.
pub fn velocity_opacity(velocity: u8) -> f64 {
    let v = f64::from(velocity.clamp(1, 127));
    0.3 + 0.7 * ((v - 1.0) / 126.0)
}

#[cfg(test)]
pub(crate) mod test_rng {
    /// Deterministic pseudo-random numbers in [0, 1), the same sequence as the TS tests.
    pub fn rng(seed: u32) -> impl FnMut() -> f64 {
        let mut s = seed;
        move || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(s) / 2f64.powi(32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::overlap::test_util::{ids, nv};
    use super::super::viewport::VisibleRange;
    use super::test_rng::rng;
    use super::*;

    const VP: Viewport = Viewport { scroll_tick: 0.0, scroll_y: 0.0, px_per_tick: 0.1, row_height: 16.0 };
    const SIZE: Size = Size::new(800.0, 400.0);

    fn note(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
        nv(id, pitch, start, duration, 100)
    }

    fn random_notes(count: usize, seed: u32) -> Vec<Note> {
        let mut r = rng(seed);
        (0..count)
            .map(|i| {
                let pitch = (r() * 128.0) as u8;
                let start = (r() * 64.0 * 3840.0) as u64;
                let scale = r();
                let long = if r() < 0.05 { 20000.0 } else { 1920.0 };
                let velocity = 1 + (r() * 127.0) as u8;
                nv(&format!("n{i}"), pitch, start, 1 + (scale * long) as u64, velocity)
            })
            .collect()
    }

    fn brute(notes: &[Note], from: f64, to: f64, lo: u8, hi: u8) -> Vec<String> {
        let mut out: Vec<String> = notes
            .iter()
            .filter(|n| {
                (n.start.0 as f64) < to
                    && ((n.start.0 + n.duration.0) as f64) > from
                    && n.pitch >= lo
                    && n.pitch <= hi
            })
            .map(|n| n.id.clone())
            .collect();
        out.sort();
        out
    }

    fn query_ids(idx: &NoteIndex, from: f64, to: f64, lo: u8, hi: u8) -> Vec<&str> {
        idx.query(from, to, lo, hi).into_iter().map(|n| n.id.as_str()).collect()
    }

    #[test]
    fn index_sorts_by_start_then_pitch() {
        let input = [note("c", 61, 960, 100), note("a", 62, 0, 100), note("b", 60, 960, 100)];
        assert_eq!(ids(NoteIndex::new(&input).sorted()), ["a", "b", "c"]);
    }

    #[test]
    fn index_keeps_a_running_maximum_of_ends() {
        let idx = NoteIndex::new(&[note("a", 60, 0, 5000), note("b", 60, 100, 50), note("c", 60, 200, 6000)]);
        assert_eq!(idx.max_end(), [5000, 5000, 6200]);
        assert_eq!(idx.farthest_end(), 6200);
    }

    #[test]
    fn index_copes_with_no_notes() {
        let idx = NoteIndex::new(&[]);
        assert_eq!(idx.farthest_end(), 0);
        assert_eq!(idx.query(0.0, 1e9, 0, 127), [] as [&Note; 0]);
    }

    fn three() -> NoteIndex {
        NoteIndex::new(&[note("a", 60, 0, 960), note("b", 62, 960, 960), note("c", 64, 1920, 960)])
    }

    #[test]
    fn query_includes_overlapping_notes_and_excludes_the_rest() {
        let idx = three();
        assert_eq!(query_ids(&idx, 500.0, 1000.0, 0, 127), ["a", "b"]);
        // a ends exactly at 960, c starts exactly at 1920.
        assert_eq!(query_ids(&idx, 960.0, 1920.0, 0, 127), ["b"]);
        assert_eq!(query_ids(&idx, 3000.0, 4000.0, 0, 127), [] as [&str; 0]);
    }

    #[test]
    fn query_includes_a_long_note_that_started_long_before() {
        let long =
            NoteIndex::new(&[note("long", 60, 0, 100_000), note("x", 61, 10, 5), note("y", 62, 20, 5)]);
        assert_eq!(query_ids(&long, 50000.0, 51000.0, 0, 127), ["long"]);
    }

    #[test]
    fn query_filters_by_pitch_inclusive() {
        let idx = three();
        assert_eq!(query_ids(&idx, 0.0, 5000.0, 62, 64), ["b", "c"]);
        assert_eq!(query_ids(&idx, 0.0, 5000.0, 65, 127), [] as [&str; 0]);
    }

    #[test]
    fn query_agrees_with_brute_force_on_random_data() {
        let notes = random_notes(2000, 42);
        let index = NoteIndex::new(&notes);
        let mut r = rng(7);
        for _ in 0..200 {
            let from = (r() * 64.0 * 3840.0).floor();
            let to = from + 1.0 + (r() * 30000.0).floor();
            let lo = (r() * 128.0) as u8;
            let hi = lo + (r() * f64::from(128 - lo)) as u8;
            let mut got: Vec<String> =
                index.query(from, to, lo, hi).into_iter().map(|n| n.id.clone()).collect();
            got.sort();
            assert_eq!(got, brute(&notes, from, to, lo, hi));
        }
    }

    #[test]
    fn note_rect_places_by_time_and_pitch_with_a_gap() {
        let r = note_rect(&note("a", 126, 960, 480), &VP);
        assert!((r.x - 96.0).abs() < 1e-9);
        assert!((r.w - (480.0 * 0.1 - NOTE_GAP)).abs() < 1e-9);
        assert_eq!(r.y, 16.0 + NOTE_GAP / 2.0);
        assert_eq!(r.h, 16.0 - NOTE_GAP);
    }

    #[test]
    fn note_rect_follows_scroll() {
        let r = note_rect(&note("a", 127, 960, 480), &Viewport { scroll_tick: 960.0, scroll_y: 8.0, ..VP });
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, -8.0 + NOTE_GAP / 2.0);
    }

    #[test]
    fn note_rect_has_minimum_width_and_height() {
        assert_eq!(note_rect(&note("a", 60, 0, 1), &VP).w, MIN_NOTE_WIDTH);
        assert_eq!(note_rect(&note("a", 60, 0, 100), &Viewport { row_height: 1.0, ..VP }).h, 2.0);
    }

    #[test]
    fn layout_returns_only_notes_on_screen() {
        let notes = [
            nv("in", 120, 1000, 480, 33),
            // Starts at 0 and lasts 1 tick: visible at the very left edge.
            nv("left", 120, 0, 1, 10),
            note("later", 120, 100_000, 480),
            note("low", 20, 1000, 480),
        ];
        let rects = layout_visible_notes(&NoteIndex::new(&notes), &VP, SIZE);
        let mut got: Vec<&str> = rects.iter().map(|r| r.id.as_str()).collect();
        got.sort_unstable();
        assert_eq!(got, ["in", "left"]);
        assert_eq!(rects.iter().find(|r| r.id == "in").unwrap().velocity, 33);
    }

    #[test]
    fn every_laid_out_rectangle_intersects_the_grid() {
        let index = NoteIndex::new(&random_notes(3000, 99));
        let vps = [
            VP,
            Viewport { scroll_tick: 40000.0, scroll_y: 600.0, px_per_tick: 0.25, ..VP },
            Viewport { scroll_tick: 100_000.0, scroll_y: 600.0, px_per_tick: 0.02, row_height: 8.0 },
        ];
        for vp in vps {
            for r in layout_visible_notes(&index, &vp, SIZE) {
                assert!(r.x + r.w > 0.0 && r.x < SIZE.width);
                assert!(r.y + r.h > 0.0 && r.y < SIZE.height);
            }
        }
    }

    #[test]
    fn keeps_the_visible_set_small_with_5000_notes() {
        let notes = random_notes(5000, 5);
        let index = NoteIndex::new(&notes);
        let drawn: usize = (0..200)
            .map(|i| {
                layout_visible_notes(&index, &Viewport { scroll_tick: f64::from(i) * 1000.0, ..VP }, SIZE)
                    .len()
            })
            .sum();
        assert!(drawn / 200 < notes.len() / 4);
        let VisibleRange { tick_from, tick_to, .. } = visible_range(&VP, SIZE);
        assert!((tick_to - tick_from - 8000.0).abs() < 1e-9);
    }

    #[test]
    fn velocity_opacity_is_paler_for_soft_notes_and_never_invisible() {
        assert!((velocity_opacity(1) - 0.3).abs() < 1e-9);
        assert!((velocity_opacity(127) - 1.0).abs() < 1e-9);
        assert!(velocity_opacity(40) < velocity_opacity(90));
        for v in 2..=127 {
            assert!(velocity_opacity(v) > velocity_opacity(v - 1));
        }
        assert!((velocity_opacity(0) - 0.3).abs() < 1e-9);
        assert!((velocity_opacity(255) - 1.0).abs() < 1e-9);
    }
}
