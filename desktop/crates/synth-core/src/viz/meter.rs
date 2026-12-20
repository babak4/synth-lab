//! Output meter ballistics (ports `src/core/viz/meter.ts`): instant attack, steady fall, peak
//! hold.

use crate::db::to_db;

pub const METER_FLOOR_DB: f64 = -60.0;
/// Fall rate of the bar.
pub const FALL_DB_PER_S: f64 = 24.0;
pub const HOLD_SECONDS: f64 = 1.2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterState {
    /// Displayed level in dBFS.
    pub level_db: f64,
    /// Peak-hold marker in dBFS.
    pub hold_db: f64,
    /// Time (s) the peak marker has been held.
    pub hold_age: f64,
}

impl Default for MeterState {
    fn default() -> Self {
        Self { level_db: METER_FLOOR_DB, hold_db: METER_FLOOR_DB, hold_age: 0.0 }
    }
}

impl MeterState {
    /// Advance by `dt` seconds with the latest linear peak.
    #[must_use]
    pub fn step(self, linear_peak: f64, dt: f64) -> Self {
        let in_db = to_db(linear_peak).max(METER_FLOOR_DB);
        let level_db =
            if in_db >= self.level_db { in_db } else { in_db.max(self.level_db - FALL_DB_PER_S * dt) };
        let (mut hold_db, mut hold_age) = (self.hold_db, self.hold_age);
        if in_db >= hold_db {
            hold_db = in_db;
            hold_age = 0.0;
        } else {
            hold_age += dt;
            if hold_age > HOLD_SECONDS {
                hold_db = level_db.max(hold_db - FALL_DB_PER_S * dt);
            }
        }
        Self { level_db, hold_db, hold_age }
    }
}

/// dBFS to a 0 to 1 bar height.
pub fn meter_fraction(db: f64) -> f64 {
    ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, digits: i32) -> bool {
        (a - b).abs() < 10f64.powi(-digits) / 2.0
    }

    #[test]
    fn attacks_instantly_and_falls_at_a_steady_rate() {
        let mut m = MeterState::default().step(0.5, 0.016);
        assert!(close(m.level_db, -6.02, 1));
        m = m.step(0.0, 0.5);
        assert!(close(m.level_db, -6.02 - FALL_DB_PER_S * 0.5, 1));
    }

    #[test]
    fn never_falls_below_the_floor() {
        let mut m = MeterState::default().step(1.0, 0.016);
        for _ in 0..1000 {
            m = m.step(0.0, 0.1);
        }
        assert_eq!(m.level_db, METER_FLOOR_DB);
        assert_eq!(m.hold_db, METER_FLOOR_DB);
    }

    #[test]
    fn holds_the_peak_marker_for_a_moment_then_lets_it_fall() {
        let mut m = MeterState::default().step(1.0, 0.016);
        assert!(close(m.hold_db, 0.0, 5));
        m = m.step(0.0, HOLD_SECONDS * 0.9);
        assert!(close(m.hold_db, 0.0, 5));
        m = m.step(0.0, 0.5).step(0.0, 0.5);
        assert!(m.hold_db < 0.0);
    }

    #[test]
    fn a_new_higher_peak_resets_the_hold() {
        let m = MeterState::default().step(0.1, 0.016).step(0.0, 1.0).step(0.9, 0.016);
        assert_eq!(m.hold_age, 0.0);
        assert!(close(m.hold_db, -0.9, 1));
    }

    #[test]
    fn maps_db_to_a_unit_bar() {
        assert_eq!(meter_fraction(0.0), 1.0);
        assert_eq!(meter_fraction(-60.0), 0.0);
        assert!((meter_fraction(-30.0) - 0.5).abs() < 1e-10);
        assert_eq!(meter_fraction(6.0), 1.0);
    }
}
