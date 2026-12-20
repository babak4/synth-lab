//! Units of time as newtypes, so ticks, seconds and sample frames cannot be mixed up (plan R0.3).
//!
//! - `Seconds`: the audio clock at the API, as in the JS app (`CLAUDE.md` convention).
//! - `SampleTime`: the same clock inside the engine, as a frame counter.
//! - `Ticks`: musical time for the sequencer and the project model (PPQ 960).

use std::ops::{Add, Sub};

use serde::{Deserialize, Serialize};

/// Audio-clock time in seconds.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seconds(pub f64);

/// Audio-clock time in sample frames since the stream started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SampleTime(pub u64);

/// Musical time: 960 ticks per quarter note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ticks(pub u64);

impl Seconds {
    /// The nearest frame at `sample_rate`; negative times clamp to frame 0.
    pub fn to_samples(self, sample_rate: f64) -> SampleTime {
        SampleTime((self.0 * sample_rate).round().max(0.0) as u64)
    }
}

impl SampleTime {
    pub fn to_seconds(self, sample_rate: f64) -> Seconds {
        Seconds(self.0 as f64 / sample_rate)
    }
}

impl Add for Seconds {
    type Output = Seconds;
    fn add(self, rhs: Seconds) -> Seconds {
        Seconds(self.0 + rhs.0)
    }
}

impl Sub for Seconds {
    type Output = Seconds;
    fn sub(self, rhs: Seconds) -> Seconds {
        Seconds(self.0 - rhs.0)
    }
}

impl Add for Ticks {
    type Output = Ticks;
    fn add(self, rhs: Ticks) -> Ticks {
        Ticks(self.0 + rhs.0)
    }
}

impl Sub for Ticks {
    type Output = Ticks;
    /// Saturates at zero: musical time never goes negative.
    fn sub(self, rhs: Ticks) -> Ticks {
        Ticks(self.0.saturating_sub(rhs.0))
    }
}

impl Add for SampleTime {
    type Output = SampleTime;
    fn add(self, rhs: SampleTime) -> SampleTime {
        SampleTime(self.0 + rhs.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_and_samples_convert_both_ways() {
        assert_eq!(Seconds(0.5).to_samples(48_000.0), SampleTime(24_000));
        assert_eq!(Seconds(-1.0).to_samples(48_000.0), SampleTime(0));
        assert_eq!(SampleTime(44_100).to_seconds(44_100.0), Seconds(1.0));
        assert_eq!(Ticks(10) - Ticks(20), Ticks(0));
    }
}
