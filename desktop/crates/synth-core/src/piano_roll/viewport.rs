//! Piano roll viewport maths (ports `src/core/piano-roll/viewport.ts`, plan T5.3a). Ticks and pitches
//! on one side, logical pixels of the grid area on the other. The viewport is two scroll offsets and two
//! zoom factors; nothing here knows about the GUI.
//!
//! Horizontal position is kept in ticks (zoom independent), vertical in pixels from the top of the
//! 128-row pitch strip. Row 0 is the highest pitch (127), as on a piano drawn upright.
//!
//! Tick positions here are `f64`, because scrolling and zooming land between ticks. Snapping
//! (`super::snap`) turns them back into whole ticks.

use crate::contracts::project::{Note, PPQ, TimeSignature};

pub const PITCH_MIN: u8 = 0;
pub const PITCH_MAX: u8 = 127;
pub const PITCH_COUNT: u32 = PITCH_MAX as u32 - PITCH_MIN as u32 + 1;

/// A quarter note is 480 px.
pub const PX_PER_TICK_MAX: f64 = 0.5;
/// Never smaller, whatever the song length.
pub const PX_PER_TICK_FLOOR: f64 = 0.004;
pub const ROW_HEIGHT_MIN: f64 = 6.0;
pub const ROW_HEIGHT_MAX: f64 = 32.0;
/// A 4/4 bar is 384 px.
pub const DEFAULT_PX_PER_TICK: f64 = 0.1;
pub const DEFAULT_ROW_HEIGHT: f64 = 16.0;
pub const DEFAULT_CENTRE_PITCH: f64 = 60.0;
/// One button press or key press scales by this much.
pub const ZOOM_STEP: f64 = 1.25;
/// Room `reveal_cell` leaves around the keyboard cursor in the app.
pub const REVEAL_MARGIN_PX: f64 = 24.0;

const PITCH_MAX_F: f64 = PITCH_MAX as f64;
const PITCH_COUNT_F: f64 = PITCH_COUNT as f64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Tick at the left edge of the grid.
    pub scroll_tick: f64,
    /// Pixels scrolled down from the top of pitch 127's row.
    pub scroll_y: f64,
    pub px_per_tick: f64,
    /// Pixels per semitone.
    pub row_height: f64,
}

/// The grid area in logical pixels (excluding the key column and ruler).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Size { width, height }
    }
}

/// The part of the timeline and keyboard on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleRange {
    pub tick_from: f64,
    pub tick_to: f64,
    /// Lowest pitch with any part on screen, clamped to 0 to 127.
    pub pitch_lo: u8,
    /// Highest pitch with any part on screen, clamped to 0 to 127.
    pub pitch_hi: u8,
}

/// Which way a zoom scales: time (`X`) or pitch (`Y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
}

fn finite(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

/// `clamp` that never panics: `hi` wins when the range is empty, as in `Math.min(hi, Math.max(lo, v))`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}

/// Clamp a fractional row index into a pitch.
fn row_to_pitch(rows: f64) -> u8 {
    clamp(PITCH_MAX_F - rows.floor(), 0.0, PITCH_MAX_F) as u8
}

// Coordinate conversion (grid-area pixels)

pub fn tick_to_x(vp: &Viewport, tick: f64) -> f64 {
    (tick - vp.scroll_tick) * vp.px_per_tick
}

pub fn x_to_tick(vp: &Viewport, x: f64) -> f64 {
    vp.scroll_tick + x / vp.px_per_tick
}

/// Top edge of a pitch's row.
pub fn pitch_to_y(vp: &Viewport, pitch: f64) -> f64 {
    (PITCH_MAX_F - pitch) * vp.row_height - vp.scroll_y
}

/// The pitch whose row contains `y`, clamped to the keyboard.
pub fn y_to_pitch(vp: &Viewport, y: f64) -> u8 {
    row_to_pitch((y + vp.scroll_y) / vp.row_height)
}

// Bounds

/// Length of the scrollable timeline: the song, or further if a note runs past it (rounded up to a bar).
pub fn content_ticks_for(length_bars: u32, sig: TimeSignature, farthest_note_end: u64) -> f64 {
    let bar = sig.ticks_per_bar().0;
    let song = u64::from(length_bars.max(1)) * bar;
    song.max(farthest_note_end.div_ceil(bar) * bar) as f64
}

/// Smallest horizontal zoom: the whole content just fits the width.
pub fn min_px_per_tick(size: Size, content_ticks: f64) -> f64 {
    PX_PER_TICK_MAX.min(PX_PER_TICK_FLOOR.max(size.width / content_ticks.max(1.0)))
}

/// Smallest row height: all 128 rows just fit the height (never below a readable minimum).
pub fn min_row_height(size: Size) -> f64 {
    ROW_HEIGHT_MAX.min(ROW_HEIGHT_MIN.max(size.height / PITCH_COUNT_F))
}

/// Pull zoom and scroll into their legal ranges. Non-finite values fall back to defaults.
pub fn clamp_viewport(vp: Viewport, size: Size, content_ticks: f64) -> Viewport {
    let px_per_tick = clamp(
        finite(vp.px_per_tick, DEFAULT_PX_PER_TICK),
        min_px_per_tick(size, content_ticks),
        PX_PER_TICK_MAX,
    );
    let row_height = clamp(finite(vp.row_height, DEFAULT_ROW_HEIGHT), min_row_height(size), ROW_HEIGHT_MAX);
    let max_scroll_tick = (content_ticks - size.width / px_per_tick).max(0.0);
    let max_scroll_y = (PITCH_COUNT_F * row_height - size.height).max(0.0);
    Viewport {
        scroll_tick: clamp(finite(vp.scroll_tick, 0.0), 0.0, max_scroll_tick),
        scroll_y: clamp(finite(vp.scroll_y, 0.0), 0.0, max_scroll_y),
        px_per_tick,
        row_height,
    }
}

pub fn visible_range(vp: &Viewport, size: Size) -> VisibleRange {
    VisibleRange {
        tick_from: vp.scroll_tick,
        tick_to: vp.scroll_tick + size.width / vp.px_per_tick,
        pitch_hi: row_to_pitch(vp.scroll_y / vp.row_height),
        pitch_lo: row_to_pitch((vp.scroll_y + (size.height - 1e-6).max(0.0)) / vp.row_height),
    }
}

// Scroll and zoom

/// Scroll by pixels (positive `dx` moves later in time, positive `dy` moves to lower pitches).
pub fn scroll_by(vp: Viewport, dx: f64, dy: f64, size: Size, content_ticks: f64) -> Viewport {
    clamp_viewport(
        Viewport { scroll_tick: vp.scroll_tick + dx / vp.px_per_tick, scroll_y: vp.scroll_y + dy, ..vp },
        size,
        content_ticks,
    )
}

/// Scroll so that `pitch` is vertically centred.
pub fn centre_on_pitch(vp: Viewport, pitch: f64, size: Size, content_ticks: f64) -> Viewport {
    let scroll_y = (PITCH_MAX_F - pitch + 0.5) * vp.row_height - size.height / 2.0;
    clamp_viewport(Viewport { scroll_y, ..vp }, size, content_ticks)
}

/// Scale one axis by `factor`, keeping whatever is under `anchor` (grid-area pixels, `(x, y)`) where
/// it is. Without an anchor the centre of the grid is used (the toolbar buttons and keyboard).
/// A factor that is not a positive finite number leaves the view alone.
pub fn zoom_axis(
    vp: Viewport,
    axis: Axis,
    factor: f64,
    size: Size,
    content_ticks: f64,
    anchor: Option<(f64, f64)>,
) -> Viewport {
    if !(factor > 0.0 && factor.is_finite()) {
        return vp;
    }
    let (ax, ay) = anchor.unwrap_or((size.width / 2.0, size.height / 2.0));
    match axis {
        Axis::X => {
            let anchor_tick = x_to_tick(&vp, ax);
            let scaled =
                clamp_viewport(Viewport { px_per_tick: vp.px_per_tick * factor, ..vp }, size, content_ticks);
            let scroll_tick = anchor_tick - ax / scaled.px_per_tick;
            clamp_viewport(Viewport { scroll_tick, ..scaled }, size, content_ticks)
        }
        Axis::Y => {
            let anchor_rows = (ay + vp.scroll_y) / vp.row_height;
            let scaled =
                clamp_viewport(Viewport { row_height: vp.row_height * factor, ..vp }, size, content_ticks);
            let scroll_y = anchor_rows * scaled.row_height - ay;
            clamp_viewport(Viewport { scroll_y, ..scaled }, size, content_ticks)
        }
    }
}

/// The view a fresh piano roll opens with: the start of the song, middle C in the middle.
pub fn default_viewport(size: Size, content_ticks: f64) -> Viewport {
    let base = Viewport {
        scroll_tick: 0.0,
        scroll_y: 0.0,
        px_per_tick: DEFAULT_PX_PER_TICK,
        row_height: DEFAULT_ROW_HEIGHT,
    };
    centre_on_pitch(clamp_viewport(base, size, content_ticks), DEFAULT_CENTRE_PITCH, size, content_ticks)
}

/// Zoom and scroll so every note is visible with a little room around them. With no notes this is the
/// default view. Zoom limits still apply, so a single very short note cannot zoom past the maximum.
pub fn fit_to_notes(notes: &[Note], size: Size, content_ticks: f64) -> Viewport {
    if notes.is_empty() {
        return default_viewport(size, content_ticks);
    }
    let first = notes.iter().map(|n| n.start.0).min().unwrap_or(0) as f64;
    let last = notes.iter().map(|n| n.start.0 + n.duration.0).max().unwrap_or(0) as f64;
    let lo = f64::from(notes.iter().map(|n| n.pitch).min().unwrap_or(PITCH_MIN));
    let hi = f64::from(notes.iter().map(|n| n.pitch).max().unwrap_or(PITCH_MAX));
    let pad_ticks = (f64::from(PPQ) / 4.0).max((last - first) * 0.04);
    let from = (first - pad_ticks).max(0.0);
    let to = last + pad_ticks;
    // One empty row above and below.
    let rows = hi - lo + 1.0 + 2.0;
    let fitted = clamp_viewport(
        Viewport {
            scroll_tick: from,
            scroll_y: 0.0,
            px_per_tick: size.width / (to - from).max(1.0),
            row_height: size.height / rows,
        },
        size,
        content_ticks,
    );
    // Centre the notes when the zoom limits left spare room.
    let spare_ticks = size.width / fitted.px_per_tick - (to - from);
    let centred = Viewport { scroll_tick: from - spare_ticks.max(0.0) / 2.0, ..fitted };
    centre_on_pitch(clamp_viewport(centred, size, content_ticks), f64::midpoint(lo, hi), size, content_ticks)
}

/// Scroll the least amount that brings (`tick`, `pitch`) into view, leaving `margin_px` of room around
/// it (`REVEAL_MARGIN_PX` in the app). Used by the keyboard cursor so it never walks off screen. Returns `vp` unchanged
/// when the cell is already visible.
pub fn reveal_cell(
    vp: Viewport,
    tick: f64,
    pitch: f64,
    size: Size,
    content_ticks: f64,
    margin_px: f64,
) -> Viewport {
    let mut scroll_tick = vp.scroll_tick;
    let mut scroll_y = vp.scroll_y;
    let x = tick_to_x(&vp, tick);
    let mx = margin_px.min(size.width / 4.0);
    if x < mx {
        scroll_tick = tick - mx / vp.px_per_tick;
    } else if x > size.width - mx {
        scroll_tick = tick - (size.width - mx) / vp.px_per_tick;
    }
    let top = pitch_to_y(&vp, pitch);
    let my = margin_px.min(size.height / 4.0);
    if top < my {
        scroll_y += top - my;
    } else if top + vp.row_height > size.height - my {
        scroll_y += top + vp.row_height - (size.height - my);
    }
    if scroll_tick == vp.scroll_tick && scroll_y == vp.scroll_y {
        return vp;
    }
    clamp_viewport(Viewport { scroll_tick, scroll_y, ..vp }, size, content_ticks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::time::Ticks;

    const SIZE: Size = Size::new(800.0, 400.0);
    const FOUR_FOUR: TimeSignature = TimeSignature::FOUR_FOUR;
    /// 8 bars of 4/4: 30720 ticks.
    const CONTENT: f64 = 8.0 * 3840.0;

    fn vp() -> Viewport {
        Viewport { scroll_tick: 0.0, scroll_y: 0.0, px_per_tick: 0.1, row_height: 16.0 }
    }

    fn note(pitch: u8, start: u64, duration: u64) -> Note {
        Note {
            id: format!("{pitch}-{start}"),
            pitch,
            start: Ticks(start),
            duration: Ticks(duration),
            velocity: 100,
        }
    }

    fn close(a: f64, b: f64, digits: i32) -> bool {
        (a - b).abs() < 10f64.powi(-digits) / 2.0
    }

    fn assert_legal(v: Viewport, size: Size, content: f64) {
        assert_eq!(clamp_viewport(v, size, content), v);
    }

    // coordinate conversion

    #[test]
    fn maps_ticks_to_x_and_back() {
        let v = Viewport { scroll_tick: 960.0, px_per_tick: 0.25, ..vp() };
        assert_eq!(tick_to_x(&v, 960.0), 0.0);
        assert_eq!(tick_to_x(&v, 1920.0), 240.0);
        assert_eq!(x_to_tick(&v, 240.0), 1920.0);
        for t in [0.0, 1.0, 479.0, 960.0, 12345.0] {
            assert!(close(x_to_tick(&v, tick_to_x(&v, t)), t, 9));
        }
    }

    #[test]
    fn puts_higher_pitches_higher_up() {
        let v = vp();
        assert_eq!(pitch_to_y(&v, 127.0), 0.0);
        assert_eq!(pitch_to_y(&v, 126.0), 16.0);
        assert_eq!(pitch_to_y(&v, 0.0), 127.0 * 16.0);
        assert!(pitch_to_y(&v, 60.0) < pitch_to_y(&v, 59.0));
    }

    #[test]
    fn maps_y_to_the_pitch_of_its_row_and_back() {
        let v = Viewport { scroll_y: 100.0, ..vp() };
        for p in 0..=127u8 {
            let top = pitch_to_y(&v, f64::from(p));
            assert_eq!(y_to_pitch(&v, top), p);
            assert_eq!(y_to_pitch(&v, top + v.row_height - 0.01), p);
        }
    }

    #[test]
    fn clamps_y_outside_the_keyboard_to_the_end_pitches() {
        let v = vp();
        assert_eq!(y_to_pitch(&v, -50.0), 127);
        assert_eq!(y_to_pitch(&v, 99999.0), 0);
    }

    // content_ticks_for

    #[test]
    fn content_is_the_song_length_when_notes_stay_inside_it() {
        assert_eq!(content_ticks_for(8, FOUR_FOUR, 0), 8.0 * 3840.0);
        assert_eq!(content_ticks_for(8, FOUR_FOUR, 5 * 3840), 8.0 * 3840.0);
    }

    #[test]
    fn content_extends_to_the_next_whole_bar_when_a_note_runs_past_the_end() {
        assert_eq!(content_ticks_for(2, FOUR_FOUR, 3 * 3840 + 1), 4.0 * 3840.0);
    }

    #[test]
    fn content_uses_the_bar_length_of_the_time_signature() {
        assert_eq!(content_ticks_for(4, TimeSignature::THREE_FOUR, 0), 4.0 * 2880.0);
        assert_eq!(content_ticks_for(4, TimeSignature::SIX_EIGHT, 0), 4.0 * 2880.0);
    }

    // clamp_viewport

    #[test]
    fn clamp_leaves_a_legal_view_unchanged() {
        assert_legal(Viewport { scroll_tick: 100.0, scroll_y: 300.0, ..vp() }, SIZE, CONTENT);
    }

    #[test]
    fn cannot_scroll_before_the_start_or_past_the_end() {
        assert_eq!(clamp_viewport(Viewport { scroll_tick: -500.0, ..vp() }, SIZE, CONTENT).scroll_tick, 0.0);
        let end = clamp_viewport(Viewport { scroll_tick: 1e9, ..vp() }, SIZE, CONTENT);
        assert!(close(end.scroll_tick, CONTENT - SIZE.width / 0.1, 9));
        // The right edge of the view is exactly the end of the content.
        assert!(close(tick_to_x(&end, CONTENT), SIZE.width, 6));
    }

    #[test]
    fn cannot_scroll_above_pitch_127_or_below_pitch_0() {
        assert_eq!(clamp_viewport(Viewport { scroll_y: -10.0, ..vp() }, SIZE, CONTENT).scroll_y, 0.0);
        let bottom = clamp_viewport(Viewport { scroll_y: 1e9, ..vp() }, SIZE, CONTENT);
        assert_eq!(bottom.scroll_y, f64::from(PITCH_COUNT) * 16.0 - SIZE.height);
        assert_eq!(pitch_to_y(&bottom, 0.0) + 16.0, SIZE.height);
    }

    #[test]
    fn limits_zoom_between_the_maximum_and_the_whole_song_fitting() {
        assert_eq!(
            clamp_viewport(Viewport { px_per_tick: 10.0, ..vp() }, SIZE, CONTENT).px_per_tick,
            PX_PER_TICK_MAX
        );
        let out = clamp_viewport(Viewport { px_per_tick: 1e-6, ..vp() }, SIZE, CONTENT);
        assert!(close(out.px_per_tick, SIZE.width / CONTENT, 12));
        assert_eq!(
            clamp_viewport(Viewport { row_height: 500.0, ..vp() }, SIZE, CONTENT).row_height,
            ROW_HEIGHT_MAX
        );
        assert_eq!(
            clamp_viewport(Viewport { row_height: 1.0, ..vp() }, SIZE, CONTENT).row_height,
            ROW_HEIGHT_MIN
        );
    }

    #[test]
    fn never_zooms_out_further_than_the_floor() {
        let huge = 64.0 * 3840.0 * 100.0;
        assert_eq!(min_px_per_tick(SIZE, huge), PX_PER_TICK_FLOOR);
    }

    #[test]
    fn a_tall_view_shows_all_128_rows_without_empty_space_below() {
        let tall = Size::new(800.0, 1500.0);
        assert!(close(min_row_height(tall), 1500.0 / 128.0, 9));
        let clamped = clamp_viewport(Viewport { row_height: 8.0, scroll_y: 50.0, ..vp() }, tall, CONTENT);
        assert!(close(clamped.row_height, 1500.0 / 128.0, 9));
        assert!(close(clamped.scroll_y, 0.0, 6));
    }

    #[test]
    fn content_shorter_than_the_view_does_not_scroll() {
        let short =
            clamp_viewport(Viewport { scroll_tick: 5000.0, ..vp() }, Size::new(2000.0, 400.0), 3840.0);
        assert_eq!(short.scroll_tick, 0.0);
    }

    #[test]
    fn replaces_nan_and_infinity_with_sane_values() {
        let bad = clamp_viewport(
            Viewport {
                scroll_tick: f64::NAN,
                scroll_y: f64::INFINITY,
                px_per_tick: f64::NAN,
                row_height: f64::NAN,
            },
            SIZE,
            CONTENT,
        );
        for v in [bad.scroll_tick, bad.scroll_y, bad.px_per_tick, bad.row_height] {
            assert!(v.is_finite());
        }
        assert_eq!(bad.px_per_tick, DEFAULT_PX_PER_TICK);
    }

    #[test]
    fn copes_with_a_zero_sized_view() {
        let v = clamp_viewport(vp(), Size::new(0.0, 0.0), CONTENT);
        assert!(v.scroll_tick.is_finite() && v.scroll_y.is_finite());
    }

    // visible_range

    #[test]
    fn reports_the_tick_window_and_the_pitches_on_screen() {
        // The top row is pitch 117.
        let r = visible_range(&Viewport { scroll_tick: 1000.0, scroll_y: 160.0, ..vp() }, SIZE);
        assert_eq!(r.tick_from, 1000.0);
        assert_eq!(r.tick_to, 1000.0 + 8000.0);
        assert_eq!(r.pitch_hi, 117);
        // 400 / 16 = 25 rows: 117 down to 93.
        assert_eq!(r.pitch_lo, 117 - 24);
    }

    #[test]
    fn counts_a_partly_visible_bottom_row() {
        let r = visible_range(&Viewport { scroll_y: 8.0, ..vp() }, Size::new(100.0, 40.0));
        assert_eq!(r.pitch_hi, 127);
        // Rows 0, 1 and the top half of 2.
        assert_eq!(r.pitch_lo, 125);
    }

    #[test]
    fn visible_pitches_are_clamped_to_the_keyboard() {
        let r = visible_range(&vp(), Size::new(100.0, 100_000.0));
        assert_eq!((r.pitch_lo, r.pitch_hi), (0, 127));
    }

    // scroll_by

    #[test]
    fn scrolls_by_pixels_later_and_lower_for_positive_deltas() {
        let v = scroll_by(Viewport { scroll_y: 100.0, ..vp() }, 50.0, 20.0, SIZE, CONTENT);
        assert_eq!(v.scroll_tick, 500.0);
        assert_eq!(v.scroll_y, 120.0);
    }

    #[test]
    fn scrolling_clamps_at_both_ends() {
        assert_eq!(scroll_by(vp(), -100.0, -100.0, SIZE, CONTENT), vp());
        let far = scroll_by(vp(), 1e9, 1e9, SIZE, CONTENT);
        assert!(close(far.scroll_tick, CONTENT - 8000.0, 6));
        assert_eq!(far.scroll_y, f64::from(PITCH_COUNT) * 16.0 - 400.0);
    }

    // zoom_axis

    #[test]
    fn keeps_the_tick_under_the_anchor_fixed_when_zooming_time() {
        let v = Viewport { scroll_tick: 4000.0, ..vp() };
        let anchor = Some((300.0, 0.0));
        let before = x_to_tick(&v, 300.0);
        let z = zoom_axis(v, Axis::X, 2.0, SIZE, CONTENT, anchor);
        assert!(close(z.px_per_tick, 0.2, 12));
        assert!(close(x_to_tick(&z, 300.0), before, 6));
        let out = zoom_axis(z, Axis::X, 0.5, SIZE, CONTENT, anchor);
        assert!(close(out.px_per_tick, 0.1, 12));
        assert!(close(x_to_tick(&out, 300.0), before, 6));
    }

    #[test]
    fn keeps_the_row_under_the_anchor_fixed_when_zooming_pitch() {
        let v = Viewport { scroll_y: 500.0, ..vp() };
        let pitch_before = y_to_pitch(&v, 120.0);
        let content_y = (120.0 + v.scroll_y) / v.row_height;
        let z = zoom_axis(v, Axis::Y, 1.5, SIZE, CONTENT, Some((0.0, 120.0)));
        assert_eq!(z.row_height, 24.0);
        assert!(close((120.0 + z.scroll_y) / z.row_height, content_y, 9));
        assert_eq!(y_to_pitch(&z, 120.0), pitch_before);
    }

    #[test]
    fn zooms_about_the_centre_by_default() {
        let v = Viewport { scroll_tick: 4000.0, ..vp() };
        let centre_tick = x_to_tick(&v, SIZE.width / 2.0);
        let z = zoom_axis(v, Axis::X, 1.25, SIZE, CONTENT, None);
        assert!(close(x_to_tick(&z, SIZE.width / 2.0), centre_tick, 6));
    }

    #[test]
    fn stops_at_the_zoom_limits_instead_of_drifting() {
        let mut v = Viewport { scroll_tick: 3000.0, ..vp() };
        for _ in 0..40 {
            v = zoom_axis(v, Axis::X, 1.25, SIZE, CONTENT, None);
        }
        assert_eq!(v.px_per_tick, PX_PER_TICK_MAX);
        for _ in 0..80 {
            v = zoom_axis(v, Axis::X, 0.8, SIZE, CONTENT, None);
        }
        assert!(close(v.px_per_tick, SIZE.width / CONTENT, 12));
        // Fully zoomed out shows everything from the start.
        assert_eq!(v.scroll_tick, 0.0);
        let mut w = vp();
        for _ in 0..40 {
            w = zoom_axis(w, Axis::Y, 1.25, SIZE, CONTENT, None);
        }
        assert_eq!(w.row_height, ROW_HEIGHT_MAX);
        for _ in 0..40 {
            w = zoom_axis(w, Axis::Y, 0.8, SIZE, CONTENT, None);
        }
        assert!(close(w.row_height, min_row_height(SIZE), 9));
    }

    #[test]
    fn ignores_a_nonsense_factor() {
        let v = vp();
        assert_eq!(zoom_axis(v, Axis::X, 0.0, SIZE, CONTENT, None), v);
        assert_eq!(zoom_axis(v, Axis::X, -2.0, SIZE, CONTENT, None), v);
        assert_eq!(zoom_axis(v, Axis::Y, f64::NAN, SIZE, CONTENT, None), v);
        assert_eq!(zoom_axis(v, Axis::Y, f64::INFINITY, SIZE, CONTENT, None), v);
    }

    #[test]
    fn keeps_the_view_legal_after_every_step_of_a_zoom_sweep() {
        let mut v = Viewport { scroll_tick: 12345.0, scroll_y: 777.0, ..vp() };
        for i in 0..30u32 {
            let axis = if i % 2 == 1 { Axis::X } else { Axis::Y };
            let factor = if i < 15 { 1.3 } else { 0.7 };
            let anchor = Some((f64::from((i * 53) % 800), f64::from((i * 31) % 400)));
            v = zoom_axis(v, axis, factor, SIZE, CONTENT, anchor);
            assert_legal(v, SIZE, CONTENT);
        }
    }

    // default_viewport and centre_on_pitch

    #[test]
    fn default_view_starts_at_bar_1_with_middle_c_in_the_middle() {
        let v = default_viewport(SIZE, CONTENT);
        assert_eq!(v.scroll_tick, 0.0);
        assert_eq!(v.px_per_tick, DEFAULT_PX_PER_TICK);
        assert!(close(pitch_to_y(&v, 60.0) + v.row_height / 2.0, SIZE.height / 2.0, 6));
    }

    #[test]
    fn default_view_is_legal_in_a_small_view() {
        let small = Size::new(300.0, 120.0);
        assert_legal(default_viewport(small, CONTENT), small, CONTENT);
    }

    #[test]
    fn centres_any_pitch_away_from_the_ends() {
        for p in [20.0, 60.0, 100.0] {
            let v = centre_on_pitch(vp(), p, SIZE, CONTENT);
            assert!(close(pitch_to_y(&v, p) + v.row_height / 2.0, SIZE.height / 2.0, 6));
        }
    }

    #[test]
    fn centring_stops_at_the_end_of_the_keyboard() {
        assert_eq!(centre_on_pitch(vp(), 127.0, SIZE, CONTENT).scroll_y, 0.0);
    }

    // fit_to_notes

    fn assert_shows(v: &Viewport, size: Size, n: &Note) {
        let r = visible_range(v, size);
        assert!(n.start.0 as f64 >= r.tick_from);
        assert!((n.start.0 + n.duration.0) as f64 <= r.tick_to);
        assert!((r.pitch_lo..=r.pitch_hi).contains(&n.pitch));
    }

    #[test]
    fn fit_with_no_notes_is_the_default_view() {
        assert_eq!(fit_to_notes(&[], SIZE, CONTENT), default_viewport(SIZE, CONTENT));
    }

    #[test]
    fn fit_shows_every_note() {
        let notes = [note(55, 3840, 960), note(72, 7680, 480), note(64, 5000, 2000)];
        let v = fit_to_notes(&notes, SIZE, CONTENT);
        for n in &notes {
            assert_shows(&v, SIZE, n);
        }
        assert_legal(v, SIZE, CONTENT);
    }

    #[test]
    fn fit_zooms_in_on_a_small_cluster() {
        let v = fit_to_notes(&[note(60, 3840, 960), note(62, 4800, 960)], SIZE, CONTENT);
        assert!(v.px_per_tick > DEFAULT_PX_PER_TICK);
    }

    #[test]
    fn fit_respects_the_zoom_limits_for_a_single_tiny_note() {
        let n = note(60, 1920, 10);
        let v = fit_to_notes(std::slice::from_ref(&n), SIZE, CONTENT);
        assert_eq!(v.px_per_tick, PX_PER_TICK_MAX);
        assert_eq!(v.row_height, ROW_HEIGHT_MAX);
        let r = visible_range(&v, SIZE);
        assert!(1920.0 >= r.tick_from && 1920.0 < r.tick_to);
        assert!((r.pitch_lo..=r.pitch_hi).contains(&60));
    }

    #[test]
    fn fit_handles_notes_at_the_start_and_the_keyboard_edges() {
        let ppq = u64::from(PPQ);
        let notes = [note(0, 0, ppq), note(127, ppq, ppq)];
        // All 128 rows need at least 6 px each.
        let tall = Size::new(800.0, 1000.0);
        let v = fit_to_notes(&notes, tall, CONTENT);
        let r = visible_range(&v, tall);
        assert_eq!(v.scroll_tick, 0.0);
        assert_eq!((r.pitch_lo, r.pitch_hi), (0, 127));
        assert_legal(v, tall, CONTENT);
    }

    #[test]
    fn fit_reaches_notes_past_the_song_end_when_the_content_is_extended() {
        let notes = [note(60, 9 * 3840, 3840)];
        let content = content_ticks_for(8, FOUR_FOUR, 10 * 3840);
        let v = fit_to_notes(&notes, SIZE, content);
        assert_shows(&v, SIZE, &notes[0]);
    }

    // reveal_cell

    #[test]
    fn reveal_leaves_a_visible_cell_alone_and_scrolls_to_a_hidden_one() {
        let v = Viewport { scroll_y: 16.0 * 50.0, ..vp() };
        assert_eq!(reveal_cell(v, 1000.0, 70.0, SIZE, CONTENT, REVEAL_MARGIN_PX), v);
        let later = reveal_cell(v, 20_000.0, 70.0, SIZE, CONTENT, REVEAL_MARGIN_PX);
        assert!(close(tick_to_x(&later, 20_000.0), SIZE.width - REVEAL_MARGIN_PX, 6));
        let higher = reveal_cell(v, 1000.0, 100.0, SIZE, CONTENT, REVEAL_MARGIN_PX);
        assert!(close(pitch_to_y(&higher, 100.0), REVEAL_MARGIN_PX, 6));
    }
}
