//! Decibel conversions (ports `src/core/db.ts`). Silence maps to -240 dB rather than minus
//! infinity so arithmetic stays finite.

pub fn to_db(linear: f64) -> f64 {
    if linear <= 1e-12 { -240.0 } else { 20.0 * linear.log10() }
}

pub fn from_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_both_ways_and_keeps_silence_finite() {
        assert!((to_db(1.0)).abs() < 1e-12);
        assert!((to_db(0.5) + 6.020_599_913).abs() < 1e-6);
        assert_eq!(to_db(0.0), -240.0);
        assert!((from_db(-6.020_599_913) - 0.5).abs() < 1e-9);
    }
}
