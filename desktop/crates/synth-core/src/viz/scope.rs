//! Oscilloscope helpers (ports `src/core/viz/scope.ts`). The trace is triggered: it starts at a
//! rising zero-crossing so a held note's waveform stands still instead of scrolling.

/// Hysteresis used by the scope: the signal must dip below minus this before a crossing counts.
pub const DEFAULT_HYSTERESIS: f32 = 0.01;

/// Index of the first rising zero-crossing in `0..search_len`, or 0 if there is none (silence,
/// or a signal that never crosses). The signal must first dip below `-hysteresis`, so noise
/// around zero does not trigger early.
pub fn find_trigger(samples: &[f32], search_len: usize, hysteresis: f32) -> usize {
    let end = search_len.min(samples.len().saturating_sub(1));
    let mut armed = false;
    for i in 0..end {
        let v = samples[i];
        if v < -hysteresis {
            armed = true;
        } else if armed && v >= 0.0 && samples[i - 1] < 0.0 {
            return i;
        }
    }
    0
}

/// Sub-sample position of the first rising zero-crossing (linear interpolation across zero), or
/// `None` if there is none. Drawing at this offset removes the shimmer of snapping to a sample.
pub fn find_trigger_exact(samples: &[f32], search_len: usize, hysteresis: f32) -> Option<f64> {
    let i = find_trigger(samples, search_len, hysteresis);
    if i == 0 {
        return None;
    }
    let a = f64::from(samples[i - 1]);
    let b = f64::from(samples[i]);
    Some((i - 1) as f64 + if b == a { 0.0 } else { -a / (b - a) })
}

/// Samples in one period of `hz`.
pub fn period_samples(hz: f64, sample_rate: f64) -> f64 {
    sample_rate / hz.max(1.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeTrace {
    /// Index to start reading from (the sample just before the trigger crossing).
    pub start: usize,
    /// Fractional distance (0 to 1) from `start` to the exact crossing; draw sample j at
    /// x = j - offset.
    pub offset: f64,
    /// Number of samples to draw.
    pub length: usize,
}

/// The slice to draw: `periods` cycles of the latest note starting at a trigger point. Falls back
/// to a quarter of the buffer when no pitch is known (noise, or a chord with no single period).
pub fn scope_trace(samples: &[f32], sample_rate: f64, hz: Option<f64>, periods: f64) -> ScopeTrace {
    let n = samples.len();
    let p = match hz {
        Some(hz) if hz != 0.0 => period_samples(hz, sample_rate),
        _ => n as f64 / 4.0,
    };
    let length = (js_round(p * periods).max(0.0) as usize).min(n >> 1);
    // Search one full period so there are always `length` samples left after the trigger.
    let search = (js_round(p).max(0.0) as usize).min(n.saturating_sub(length + 1));
    match find_trigger_exact(samples, search, DEFAULT_HYSTERESIS) {
        None => ScopeTrace { start: 0, offset: 0.0, length },
        Some(pos) => {
            let start = pos.floor() as usize;
            ScopeTrace { start, offset: pos - start as f64, length: length.min(n - start) }
        }
    }
}

/// JavaScript's `Math.round`: halves round towards positive infinity.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    const SR: f64 = 48000.0;
    const H: f32 = DEFAULT_HYSTERESIS;

    fn sine(hz: f64, n: usize, phase: f64) -> Vec<f32> {
        (0..n).map(|i| (2.0 * PI * hz * i as f64 / SR + phase).sin() as f32).collect()
    }

    #[test]
    fn finds_a_rising_zero_crossing() {
        let x = sine(440.0, 2048, PI);
        let i = find_trigger(&x, 200, H);
        assert!(i > 0);
        assert!(x[i - 1] < 0.0);
        assert!(x[i] >= 0.0);
    }

    #[test]
    fn is_stationary_across_buffer_phases() {
        let hz = 220.0;
        let p = period_samples(hz, SR);
        let a = sine(hz, 4096, 0.3);
        let b = sine(hz, 4096, 2.1);
        let ia = find_trigger(&a, p.round() as usize + 2, H);
        let ib = find_trigger(&b, p.round() as usize + 2, H);
        assert!(a[ia].abs() < 0.07);
        assert!(b[ib].abs() < 0.07);
        assert!(a[ia + 20] - a[ia] > 0.0);
        assert!(b[ib + 20] - b[ib] > 0.0);
    }

    #[test]
    fn ignores_noise_jitter_around_zero() {
        let x: Vec<f32> = (0..100)
            .map(|i| match i {
                0..50 if i % 2 == 1 => 0.005,
                0..50 => -0.005,
                50..75 => -0.5,
                _ => 0.5,
            })
            .collect();
        assert_eq!(find_trigger(&x, 100, H), 75);
    }

    #[test]
    fn returns_zero_for_silence_or_no_rising_crossing() {
        assert_eq!(find_trigger(&[0.0; 100], 100, H), 0);
        assert_eq!(find_trigger(&[0.5; 100], 100, H), 0);
        assert_eq!(find_trigger(&[-0.5; 100], 100, H), 0);
    }

    #[test]
    fn locates_the_crossing_to_a_fraction_of_a_sample() {
        let hz = 313.0;
        let period = SR / hz;
        for phase in [0.4, 1.9, 3.3, 5.7] {
            let x = sine(hz, 2048, phase);
            let pos = find_trigger_exact(&x, 400, H).expect("crossing");
            let truth = ((TAU - phase % TAU) % TAU) / TAU * period;
            let k = ((pos - truth) / period).round();
            assert!((pos - (truth + k * period)).abs() < 0.02, "phase {phase}");
        }
    }

    #[test]
    fn exact_trigger_is_none_without_a_crossing() {
        assert_eq!(find_trigger_exact(&[0.0; 50], 50, H), None);
    }

    #[test]
    fn two_frames_at_different_phases_line_up() {
        let hz = 313.0;
        let frame = |phase: f64| {
            let x = sine(hz, 2048, phase);
            let t = scope_trace(&x, SR, Some(hz), 3.0);
            x[t.start + (100.0 + t.offset).round() as usize]
        };
        assert!((frame(0.4) - frame(2.2)).abs() < 0.1);
    }

    #[test]
    fn shows_three_periods_from_the_trigger() {
        let x = sine(440.0, 2048, 1.0);
        let t = scope_trace(&x, SR, Some(440.0), 3.0);
        let p = period_samples(440.0, SR);
        assert_eq!(t.length, (p * 3.0).round() as usize);
        assert!(t.start < p.round() as usize + 1);
        assert!(t.start + t.length <= 2048);
    }

    #[test]
    fn clamps_low_notes_and_falls_back_without_pitch() {
        let low = scope_trace(&sine(30.0, 2048, 0.0), SR, Some(30.0), 3.0);
        assert!(low.length <= 1024);
        assert!(low.start + low.length <= 2048);
        let no_pitch = scope_trace(&sine(100.0, 2048, 0.0), SR, None, 3.0);
        assert_eq!(no_pitch.length, 1024);
    }
}
