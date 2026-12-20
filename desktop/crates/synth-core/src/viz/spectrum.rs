//! Spectrum analyser geometry (ports `src/core/viz/spectrum.ts`): log frequency axis, dB scale,
//! musical gridlines.

use crate::pitch::{mtof, note_name};

pub const SPECTRUM_MIN_HZ: f64 = 20.0;
pub const SPECTRUM_MAX_HZ: f64 = 20000.0;
/// dB at the bottom and top of the plot.
pub const SPECTRUM_MIN_DB: f64 = -100.0;
pub const SPECTRUM_MAX_DB: f64 = -20.0;

/// Frequency to a 0 to 1 position on a log axis spanning `min_hz..max_hz`.
pub fn freq_to_x(hz: f64, min_hz: f64, max_hz: f64) -> f64 {
    (hz.clamp(min_hz, max_hz) / min_hz).ln() / (max_hz / min_hz).ln()
}

/// Inverse of [`freq_to_x`], with `x` clamped to 0 to 1.
pub fn x_to_freq(x: f64, min_hz: f64, max_hz: f64) -> f64 {
    min_hz * (max_hz / min_hz).powf(x.clamp(0.0, 1.0))
}

/// [`freq_to_x`] over the default 20 Hz to 20 kHz axis.
pub fn freq_x(hz: f64) -> f64 {
    freq_to_x(hz, SPECTRUM_MIN_HZ, SPECTRUM_MAX_HZ)
}

/// dB to 0 (bottom) to 1 (top); non-finite values sit on the floor.
pub fn db_to_y(db: f64, min_db: f64, max_db: f64) -> f64 {
    if db.is_finite() { ((db - min_db) / (max_db - min_db)).clamp(0.0, 1.0) } else { 0.0 }
}

/// Collapse FFT bins (in dB) into `columns` log-spaced columns, keeping the loudest bin in each
/// so narrow harmonics stay visible at high frequencies. Columns narrower than one bin are
/// interpolated between the two nearest bins so the low end is continuous.
pub fn bins_to_columns(db: &[f32], sample_rate: f64, columns: usize, min_hz: f64, max_hz: f64) -> Vec<f32> {
    let len = db.len();
    let bin_hz = sample_rate / 2.0 / len as f64;
    (0..columns)
        .map(|c| {
            let b0 = x_to_freq(c as f64 / columns as f64, min_hz, max_hz) / bin_hz;
            let b1 = x_to_freq((c + 1) as f64 / columns as f64, min_hz, max_hz) / bin_hz;
            if b1 - b0 < 1.0 {
                let pos = b0.midpoint(b1);
                let i = (pos.floor().max(0.0) as usize).min(len.saturating_sub(2));
                let f = (pos - i as f64) as f32;
                let (a, b) = (db[i], db[i + 1]);
                if a.is_finite() && b.is_finite() { a + (b - a) * f } else { a.max(b) }
            } else {
                let lo = b0.floor().max(0.0) as usize;
                let hi = (b1.ceil() as usize).min(len - 1);
                db.get(lo..=hi).unwrap_or_default().iter().copied().fold(f32::NEG_INFINITY, f32::max)
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridLine {
    pub x: f64,
    pub label: String,
    /// Decade marks get stronger lines than the octave Cs.
    pub strong: bool,
}

/// Octave Cs that fit the axis, labelled with note names, plus decade marks in Hz, sorted by x.
pub fn spectrum_grid(a4: f64) -> Vec<GridLine> {
    let notes = (24..=120).step_by(12).filter_map(|pitch| {
        let hz = mtof(f64::from(pitch), a4);
        (SPECTRUM_MIN_HZ..=SPECTRUM_MAX_HZ).contains(&hz).then(|| GridLine {
            x: freq_x(hz),
            label: note_name(f64::from(pitch)),
            strong: false,
        })
    });
    let decades = [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")].map(|(hz, label)| GridLine {
        x: freq_x(hz),
        label: label.to_owned(),
        strong: true,
    });
    let mut lines: Vec<GridLine> = notes.chain(decades).collect();
    lines.sort_by(|p, q| p.x.total_cmp(&q.x));
    lines
}

/// Width in pixels a gridline label is assumed to take.
pub fn label_width(label: &str, min_px: f64) -> f64 {
    min_px.max(label.chars().count() as f64 * 6.5)
}

/// Indices (in grid order) of the gridline labels that fit in `width_px`. Decade marks take
/// priority over note names; a label is dropped if it would overlap one already placed.
/// `label_px` is the minimum width of a label, `gap_px` the space required between two.
pub fn visible_labels(grid: &[GridLine], width_px: f64, label_px: f64, gap_px: f64) -> Vec<usize> {
    let mut placed: Vec<(f64, f64)> = Vec::new();
    let mut keep = Vec::new();
    for strong in [true, false] {
        for (i, g) in grid.iter().enumerate().filter(|(_, g)| g.strong == strong) {
            let from = g.x * width_px;
            let to = from + label_width(&g.label, label_px);
            if placed.iter().all(|&(pf, pt)| to + gap_px <= pf || from >= pt + gap_px) {
                placed.push((from, to));
                keep.push(i);
            }
        }
    }
    keep.sort_unstable();
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    const LO: f64 = SPECTRUM_MIN_HZ;
    const HI: f64 = SPECTRUM_MAX_HZ;

    #[test]
    fn log_axis_maps_ends_and_decades_evenly() {
        assert_eq!(freq_x(20.0), 0.0);
        assert_eq!(freq_x(20000.0), 1.0);
        let d1 = freq_x(200.0) - freq_x(20.0);
        let d2 = freq_x(2000.0) - freq_x(200.0);
        let d3 = freq_x(20000.0) - freq_x(2000.0);
        assert!((d1 - d2).abs() < 1e-10 && (d2 - d3).abs() < 1e-10);
        assert!(((freq_x(880.0) - freq_x(440.0)) - (freq_x(440.0) - freq_x(220.0))).abs() < 1e-10);
    }

    #[test]
    fn log_axis_round_trips_and_clamps() {
        for hz in [20.0, 55.0, 440.0, 5000.0, 20000.0] {
            assert!((x_to_freq(freq_x(hz), LO, HI) - hz).abs() < 1e-6);
        }
        assert_eq!(freq_x(5.0), 0.0);
        assert_eq!(freq_x(1e6), 1.0);
    }

    #[test]
    fn db_to_y_scales_and_floors_minus_infinity() {
        let y = |db| db_to_y(db, SPECTRUM_MIN_DB, SPECTRUM_MAX_DB);
        assert_eq!(y(-100.0), 0.0);
        assert_eq!(y(-20.0), 1.0);
        assert!((y(-60.0) - 0.5).abs() < 1e-10);
        assert_eq!(y(f64::NEG_INFINITY), 0.0);
        assert_eq!(y(10.0), 1.0);
    }

    const SR: f64 = 48000.0;
    const N: usize = 1024;

    fn spectrum(peak_hz: f64) -> Vec<f32> {
        let mut db = vec![-100.0; N];
        db[(peak_hz / (SR / 2.0 / N as f64)).round() as usize] = -10.0;
        db
    }

    fn argmax(v: &[f32]) -> usize {
        let m = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        v.iter().position(|&x| x == m).unwrap()
    }

    #[test]
    fn puts_a_harmonic_at_its_column() {
        for hz in [100.0, 440.0, 3000.0, 12000.0] {
            let cols = bins_to_columns(&spectrum(hz), SR, 400, LO, HI);
            assert!((argmax(&cols) as f64 / 400.0 - freq_x(hz)).abs() < 0.02, "{hz} Hz");
        }
    }

    #[test]
    fn keeps_narrow_high_peaks() {
        let cols = bins_to_columns(&spectrum(15000.0), SR, 100, LO, HI);
        assert!((cols[argmax(&cols)] + 10.0).abs() < 1e-5);
    }

    #[test]
    fn is_continuous_at_low_frequencies() {
        let cols = bins_to_columns(&[-50.0; N], SR, 300, LO, HI);
        assert!(cols[..40].iter().all(|&c| (c + 50.0).abs() < 1e-5));
    }

    #[test]
    fn silence_gives_minus_infinity_not_nan() {
        let cols = bins_to_columns(&[f32::NEG_INFINITY; N], SR, 50, LO, HI);
        assert!(cols.iter().all(|&c| c == f32::NEG_INFINITY));
    }

    #[test]
    fn grid_has_octave_cs_and_decades_sorted() {
        let g = spectrum_grid(440.0);
        for l in ["C2", "C7", "100", "1k", "10k"] {
            assert!(g.iter().any(|x| x.label == l), "{l}");
        }
        assert!(g.windows(2).all(|w| w[0].x <= w[1].x));
        assert!(g.iter().all(|l| (0.0..=1.0).contains(&l.x)));
    }

    fn overlaps(grid: &[GridLine], kept: &[usize], w: f64) -> bool {
        let mut spans: Vec<(f64, f64)> = kept
            .iter()
            .map(|&i| (grid[i].x * w, grid[i].x * w + label_width(&grid[i].label, 24.0)))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        spans.windows(2).any(|s| s[1].0 < s[0].1)
    }

    #[test]
    fn labels_never_overlap() {
        let grid = spectrum_grid(440.0);
        for w in [200.0, 300.0, 440.0, 800.0] {
            assert!(!overlaps(&grid, &visible_labels(&grid, w, 24.0, 6.0), w), "width {w}");
        }
    }

    #[test]
    fn decades_win_when_space_is_tight_and_more_room_shows_more() {
        let grid = spectrum_grid(440.0);
        let kept = visible_labels(&grid, 300.0, 24.0, 6.0);
        for l in ["100", "1k", "10k"] {
            assert!(kept.iter().any(|&i| grid[i].label == l), "{l}");
        }
        assert!(kept.len() < grid.len());
        assert!(visible_labels(&grid, 900.0, 24.0, 6.0).len() > kept.len());
    }
}
