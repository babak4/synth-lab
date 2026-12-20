//! Tempo-sync maths shared by the LFO and the delay (plan R2.4, ports
//! `src/audio/modulation/rate.ts`). Pure.

use synth_core::params::Division;

/// Length of a division in quarter-note beats: 1/1 = 4 beats … 1/32 = 0.125 beats.
pub fn division_beats(division: Division) -> f64 {
    let denominator: u8 = match division {
        Division::Whole => 1,
        Division::Half => 2,
        Division::Quarter => 4,
        Division::Eighth => 8,
        Division::Sixteenth => 16,
        Division::ThirtySecond => 32,
    };
    4.0 / f64::from(denominator)
}

/// Frequency (Hz) of one LFO cycle per `division` at `bpm`.
pub fn synced_rate_hz(bpm: f64, division: Division) -> f64 {
    bpm / 60.0 / division_beats(division)
}

/// Duration (s) of `division` at `bpm`, for example for a synced delay.
pub fn synced_seconds(bpm: f64, division: Division) -> f64 {
    60.0 / bpm * division_beats(division)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateSettings {
    pub sync: bool,
    pub rate_hz: f64,
    pub division: Division,
    pub bpm: f64,
}

/// The rate the LFO runs at: the synced rate when sync is on, else the free rate.
pub fn effective_rate_hz(s: RateSettings) -> f64 {
    if s.sync { synced_rate_hz(s.bpm, s.division) } else { s.rate_hz }
}

#[cfg(test)]
mod tests {
    //! `rate.test.ts`, ported unchanged.
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 5e-10, "{a} != {b}");
    }

    #[test]
    fn division_lengths_in_beats() {
        let beats: Vec<f64> = Division::ALL.iter().map(|&d| division_beats(d)).collect();
        assert_eq!(beats, [4.0, 2.0, 1.0, 0.5, 0.25, 0.125]);
    }

    #[test]
    fn synced_rates() {
        use Division::*;
        for (bpm, div, hz) in [
            (60.0, Quarter, 1.0),
            (120.0, Quarter, 2.0),
            (180.0, Quarter, 3.0),
            (120.0, Eighth, 4.0),
            (120.0, Whole, 0.5),
            (60.0, Sixteenth, 4.0),
            (180.0, ThirtySecond, 24.0),
        ] {
            close(synced_rate_hz(bpm, div), hz);
        }
    }

    #[test]
    fn delay_times() {
        close(synced_seconds(120.0, Division::Quarter), 0.5);
        close(synced_seconds(120.0, Division::Eighth), 0.25);
        close(synced_seconds(60.0, Division::Whole), 4.0);
    }

    #[test]
    fn sync_wins_over_the_free_rate() {
        let s = RateSettings { sync: true, rate_hz: 7.0, division: Division::Quarter, bpm: 120.0 };
        assert_eq!(effective_rate_hz(s), 2.0);
        assert_eq!(effective_rate_hz(RateSettings { sync: false, ..s }), 7.0);
    }
}
