//! Piano roll grid lines (ports `src/core/piano-roll/grid.ts`, plan T5.3a). One function turns the
//! time signature, the visible tick range and the zoom into bar, beat and sub-beat lines; the finer the
//! zoom, the finer the lines, but never closer together than `MIN_LINE_PX`, so the grid reads as a grid
//! at every zoom level.

use crate::contracts::project::{LoopRegion, PPQ, TimeSignature};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GridLineKind {
    Bar,
    Beat,
    Sub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridLine {
    pub tick: u64,
    pub kind: GridLineKind,
    /// Zero-based bar the line belongs to (a bar line starts that bar).
    pub bar: u64,
}

/// A tick span, end exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickSpan {
    pub start_tick: u64,
    pub end_tick: u64,
}

/// Finest spacing worth drawing.
pub const MIN_LINE_PX: f64 = 10.0;
/// Bar numbers never sit closer than this.
pub const MIN_LABEL_PX: f64 = 36.0;

const PPQ_U: u64 = PPQ as u64;

/// The pulse: a quarter note in x/4, a dotted quarter (two per bar) in 6/8.
pub fn beat_ticks(sig: TimeSignature) -> u64 {
    if sig.denominator == 8 { PPQ_U * 3 / 2 } else { PPQ_U }
}

/// Candidate line spacings from the beat down to a 32nd note. Each divides the one before it and the bar.
pub fn subdivision_chain(sig: TimeSignature) -> [u64; 4] {
    if sig.denominator == 8 { [1440, 480, 240, 120] } else { [960, 480, 240, 120] }
}

/// Lines with `from_tick <= tick <= to_tick`, in order. The spacing is the finest subdivision that
/// still leaves at least `MIN_LINE_PX` between lines; when even beats would be closer than that, only
/// bar lines remain.
pub fn grid_lines(sig: TimeSignature, from_tick: f64, to_tick: f64, px_per_tick: f64) -> Vec<GridLine> {
    let bar = sig.ticks_per_bar().0;
    let beat = beat_ticks(sig);
    let step =
        subdivision_chain(sig).into_iter().rfind(|&t| t as f64 * px_per_tick >= MIN_LINE_PX).unwrap_or(bar);
    if !(to_tick >= 0.0 && to_tick.is_finite()) {
        return Vec::new();
    }
    let first = ((from_tick / step as f64).ceil() * step as f64).max(0.0) as u64;
    let last = to_tick as u64;
    (first..=last)
        .step_by(step as usize)
        .map(|tick| {
            let kind = if tick % bar == 0 {
                GridLineKind::Bar
            } else if tick % beat == 0 {
                GridLineKind::Beat
            } else {
                GridLineKind::Sub
            };
            GridLine { tick, kind, bar: tick / bar }
        })
        .collect()
}

/// Show a bar number every n bars, n a power of two, so labels stay readable when zoomed out.
pub fn bar_label_step(sig: TimeSignature, px_per_tick: f64) -> u32 {
    let bar_px = sig.ticks_per_bar().0 as f64 * px_per_tick;
    let mut n = 1;
    while f64::from(n) * bar_px < MIN_LABEL_PX && n < 64 {
        n *= 2;
    }
    n
}

/// The loop as a tick span (end exclusive).
pub fn loop_span(lp: &LoopRegion, sig: TimeSignature) -> TickSpan {
    let bar = sig.ticks_per_bar().0;
    TickSpan { start_tick: u64::from(lp.start_bar) * bar, end_tick: u64::from(lp.end_bar) * bar }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S44: TimeSignature = TimeSignature::FOUR_FOUR;
    const S34: TimeSignature = TimeSignature::THREE_FOUR;
    const S68: TimeSignature = TimeSignature::SIX_EIGHT;

    fn ticks_of(lines: &[GridLine], kind: GridLineKind) -> Vec<u64> {
        lines.iter().filter(|l| l.kind == kind).map(|l| l.tick).collect()
    }

    fn kinds(lines: &[GridLine]) -> Vec<GridLineKind> {
        let mut k: Vec<_> = lines.iter().map(|l| l.kind).collect();
        k.sort_by_key(|k| *k as u8);
        k.dedup();
        k
    }

    // beat and subdivision tables

    #[test]
    fn uses_quarter_notes_in_x4_and_dotted_quarters_in_6_8() {
        assert_eq!(beat_ticks(S44), 960);
        assert_eq!(beat_ticks(S34), 960);
        assert_eq!(beat_ticks(S68), 1440);
    }

    #[test]
    fn every_level_divides_the_previous_one_and_the_bar() {
        for sig in [S44, S34, S68] {
            let chain = subdivision_chain(sig);
            assert_eq!(chain[0], beat_ticks(sig));
            for (i, t) in chain.iter().enumerate() {
                assert_eq!(sig.ticks_per_bar().0 % t, 0);
                if i > 0 {
                    assert_eq!(chain[i - 1] % t, 0);
                }
            }
        }
    }

    // grid_lines

    #[test]
    fn draws_bars_beats_and_subdivisions_in_4_4_at_the_default_zoom() {
        // 0.1 px/tick: a 32nd note (120 ticks) is 12 px, so lines run every 32nd.
        let lines = grid_lines(S44, 0.0, 3840.0, 0.1);
        assert_eq!(ticks_of(&lines, GridLineKind::Bar), [0, 3840]);
        assert_eq!(ticks_of(&lines, GridLineKind::Beat), [960, 1920, 2880]);
        // 33 lines (every 120 ticks) minus 2 bars and 3 beats.
        assert_eq!(ticks_of(&lines, GridLineKind::Sub).len(), 28);
    }

    #[test]
    fn lines_are_ascending_each_tick_once() {
        let lines = grid_lines(S44, 0.0, 20000.0, 0.1);
        assert!(lines.windows(2).all(|w| w[1].tick > w[0].tick));
    }

    #[test]
    fn never_packs_lines_closer_than_min_line_px() {
        for sig in [S44, S34, S68] {
            for px in [0.004, 0.01, 0.03, 0.05, 0.1, 0.2, 0.5] {
                let lines = grid_lines(sig, 0.0, 40000.0, px);
                for w in lines.windows(2) {
                    let gap = (w[1].tick - w[0].tick) as f64 * px;
                    assert!(gap >= MIN_LINE_PX - 1e-9, "{}/{} @ {px}", sig.numerator, sig.denominator);
                }
            }
        }
    }

    #[test]
    fn thins_out_as_you_zoom_out_leaving_bars() {
        use GridLineKind::{Bar, Beat, Sub};
        let at = |px| kinds(&grid_lines(S44, 0.0, 8.0 * 3840.0, px));
        assert_eq!(at(0.5), [Bar, Beat, Sub]);
        // 480 ticks = 9.6 px < 10, beat = 19.2 px.
        assert_eq!(at(0.02), [Bar, Beat]);
        // Beat = 7.7 px.
        assert_eq!(at(0.008), [Bar]);
    }

    #[test]
    fn resolves_down_to_32nd_notes_only_when_zoomed_in_far_enough() {
        let per = |px| grid_lines(S44, 0.0, 960.0, px).iter().filter(|l| l.tick < 960).count();
        // 32nd = 10.8 px: every 120 ticks.
        assert_eq!(per(0.09), 8);
        // 32nd = 9.6 px, 16th = 19.2 px: every 240 ticks.
        assert_eq!(per(0.08), 4);
        // 16th = 6 px, 8th = 12 px: every 480 ticks.
        assert_eq!(per(0.025), 2);
        // 8th = 7.2 px, beat = 14.4 px: beats only.
        assert_eq!(per(0.015), 1);
    }

    #[test]
    fn marks_3_4_bars_after_three_beats() {
        let lines = grid_lines(S34, 0.0, 2880.0 * 2.0, 0.05);
        assert_eq!(ticks_of(&lines, GridLineKind::Bar), [0, 2880, 5760]);
        assert_eq!(ticks_of(&lines, GridLineKind::Beat), [960, 1920, 3840, 4800]);
    }

    #[test]
    fn puts_one_main_beat_in_the_middle_of_a_6_8_bar() {
        // Eighth = 24 px, 16th = 12 px.
        let lines = grid_lines(S68, 0.0, 2880.0, 0.05);
        assert_eq!(ticks_of(&lines, GridLineKind::Bar), [0, 2880]);
        assert_eq!(ticks_of(&lines, GridLineKind::Beat), [1440]);
        assert_eq!(lines.iter().find(|l| l.tick == 480).map(|l| l.kind), Some(GridLineKind::Sub));
    }

    #[test]
    fn only_returns_lines_inside_the_window_including_its_edges() {
        let lines = grid_lines(S44, 1000.0, 5000.0, 0.1);
        assert!(lines[0].tick >= 1000);
        assert!(lines.last().unwrap().tick <= 5000);
        let edges = grid_lines(S44, 960.0, 3840.0, 0.1);
        assert_eq!(edges[0].tick, 960);
        assert_eq!(edges.last().unwrap().tick, 3840);
    }

    #[test]
    fn never_starts_before_tick_0() {
        assert_eq!(grid_lines(S44, -5000.0, 2000.0, 0.1)[0].tick, 0);
        assert_eq!(grid_lines(S44, -5000.0, -1.0, 0.1), []);
    }

    #[test]
    fn reports_the_bar_each_line_belongs_to() {
        let lines = grid_lines(S44, 3840.0, 3840.0 * 2.0 + 960.0, 0.1);
        let at = |t| lines.iter().find(|l| l.tick == t).map(|l| (l.kind, l.bar));
        assert_eq!(at(3840), Some((GridLineKind::Bar, 1)));
        assert_eq!(at(3840 + 960), Some((GridLineKind::Beat, 1)));
        assert_eq!(at(7680), Some((GridLineKind::Bar, 2)));
    }

    #[test]
    fn a_64_bar_song_fully_zoomed_out_draws_only_a_few_hundred_lines() {
        assert_eq!(grid_lines(S44, 0.0, 64.0 * 3840.0, 0.004).len(), 65);
        assert!(grid_lines(S44, 0.0, 64.0 * 3840.0, 0.01).len() < 400);
    }

    // bar_label_step

    #[test]
    fn labels_every_bar_when_bars_are_wide() {
        // 384 px per bar.
        assert_eq!(bar_label_step(S44, 0.1), 1);
    }

    #[test]
    fn doubles_the_label_step_until_labels_have_room() {
        for px in [0.004, 0.006, 0.01, 0.02, 0.05] {
            let n = bar_label_step(S44, px);
            assert!(f64::from(n) * 3840.0 * px >= MIN_LABEL_PX);
            assert!(n.is_power_of_two());
            if n > 1 {
                assert!(f64::from(n / 2) * 3840.0 * px < MIN_LABEL_PX);
            }
        }
    }

    // loop_span

    #[test]
    fn converts_loop_bars_to_ticks_with_the_time_signature() {
        let lp = |enabled, start_bar, end_bar| LoopRegion { enabled, start_bar, end_bar };
        assert_eq!(loop_span(&lp(true, 1, 3), S44), TickSpan { start_tick: 3840, end_tick: 11520 });
        assert_eq!(loop_span(&lp(false, 0, 2), S34), TickSpan { start_tick: 0, end_tick: 5760 });
        assert_eq!(loop_span(&lp(true, 2, 4), S68), TickSpan { start_tick: 5760, end_tick: 11520 });
    }
}
