//! Spectral fingerprints for golden-render tests (ports `src/audio/testing/fingerprint.ts`, plan
//! R2.1 / JS T1.8). Compares spectral shape and level with tolerances rather than exact samples,
//! so harmless DSP differences do not fail a test but a real change in a sound does. Allocates;
//! never used on the audio thread. Serialises to the same JSON shape as `tests/golden/*.json`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::measure::{peak, rms, spectrum, to_db};

pub const BAND_EDGES_HZ: [f64; 14] =
    [40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1000.0, 1600.0, 2500.0, 4000.0, 6300.0, 10000.0, 16000.0];
/// FFT frame; the analysed region must be at least this long.
pub const FRAME: usize = 16384;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    /// Sample rate it was taken at (bands are in Hz, so this must match to compare).
    pub sample_rate: f64,
    pub rms_db: f64,
    pub peak_db: f64,
    pub centroid_hz: f64,
    /// Power per band in dB (relative to full scale), one per gap in [`BAND_EDGES_HZ`].
    pub bands_db: Vec<f64>,
}

/// The region is shorter than one [`FRAME`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooShort {
    pub got: usize,
}

impl fmt::Display for TooShort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fingerprint: need at least {FRAME} samples, got {}", self.got)
    }
}

impl std::error::Error for TooShort {}

/// JavaScript's `Math.round(n * 10) / 10` (halves round up).
fn round1(n: f64) -> f64 {
    (n * 10.0 + 0.5).floor() / 10.0
}

/// Fingerprints `x[start..start + length]`, averaging power over half-overlapping Hann frames
/// (Welch) so the result is stable for noisy sounds.
pub fn fingerprint(
    x: &[f32],
    sample_rate: f64,
    start: usize,
    length: usize,
) -> Result<Fingerprint, TooShort> {
    let hop = FRAME / 2;
    let mut power = vec![0.0f64; FRAME / 2 + 1];
    let mut frames = 0usize;
    let mut at = start;
    while at + FRAME <= start + length {
        for (p, m) in power.iter_mut().zip(spectrum(x, FRAME, at)) {
            *p += m * m;
        }
        frames += 1;
        at += hop;
    }
    if frames == 0 {
        return Err(TooShort { got: length });
    }
    for p in &mut power {
        *p /= frames as f64;
    }

    let bin_hz = sample_rate / FRAME as f64;
    let mut band_power = [0.0f64; BAND_EDGES_HZ.len() - 1];
    let (mut total, mut weighted) = (0.0, 0.0);
    for (k, &p) in power.iter().enumerate().skip(1) {
        let f = k as f64 * bin_hz;
        total += p;
        weighted += p * f;
        if let Some(b) = (0..band_power.len()).find(|&b| f >= BAND_EDGES_HZ[b] && f < BAND_EDGES_HZ[b + 1]) {
            band_power[b] += p;
        }
    }
    let region = &x[start..(start + length).min(x.len())];
    Ok(Fingerprint {
        sample_rate,
        rms_db: round1(to_db(rms(region))),
        peak_db: round1(to_db(peak(region))),
        centroid_hz: if total > 0.0 { (weighted / total + 0.5).floor() } else { 0.0 },
        bands_db: band_power.iter().map(|p| round1(10.0 * (p + 1e-18).log10())).collect(),
    })
}

/// Fingerprints all of `x`.
pub fn fingerprint_all(x: &[f32], sample_rate: f64) -> Result<Fingerprint, TooShort> {
    fingerprint(x, sample_rate, 0, x.len())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub rms_db: f64,
    /// Fractional, for example 0.12 = ±12%.
    pub centroid: f64,
    pub band_db: f64,
    /// Bands quieter than this on both sides are ignored (they are noise floor).
    pub floor_db: f64,
}

pub const DEFAULT_TOLERANCE: Tolerance =
    Tolerance { rms_db: 1.5, centroid: 0.12, band_db: 3.5, floor_db: -75.0 };

/// Human-readable differences; empty means "matches".
pub fn compare_fingerprints(actual: &Fingerprint, expected: &Fingerprint, tol: &Tolerance) -> Vec<String> {
    let mut problems = Vec::new();
    if actual.sample_rate != expected.sample_rate {
        problems.push(format!("sample rate {} ≠ {}", actual.sample_rate, expected.sample_rate));
    }
    if (actual.rms_db - expected.rms_db).abs() > tol.rms_db {
        problems.push(format!("level {} dB vs {} dB", actual.rms_db, expected.rms_db));
    }
    if expected.centroid_hz > 0.0 && (actual.centroid_hz / expected.centroid_hz - 1.0).abs() > tol.centroid {
        problems
            .push(format!("brightness (centroid) {} Hz vs {} Hz", actual.centroid_hz, expected.centroid_hz));
    }
    for (i, &e) in expected.bands_db.iter().enumerate() {
        let a = actual.bands_db.get(i).copied().unwrap_or(f64::NEG_INFINITY);
        if a.max(e) < tol.floor_db {
            continue;
        }
        if (a - e).abs() > tol.band_db || a.is_nan() {
            problems.push(format!("band {}–{} Hz: {a} dB vs {e} dB", BAND_EDGES_HZ[i], BAND_EDGES_HZ[i + 1]));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48000.0;

    fn tone(hz: f64, amp: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32).collect()
    }

    fn fp(hz: f64, amp: f64) -> Fingerprint {
        fingerprint_all(&tone(hz, amp, SR as usize), SR).unwrap()
    }

    fn peak_band(f: &Fingerprint) -> usize {
        (0..f.bands_db.len()).max_by(|&a, &b| f.bands_db[a].total_cmp(&f.bands_db[b])).unwrap()
    }

    #[test]
    fn puts_a_tone_in_the_right_band_and_reports_level_and_brightness() {
        let f = fp(1200.0, 0.5);
        let band = (0..BAND_EDGES_HZ.len() - 1)
            .find(|&i| (BAND_EDGES_HZ[i]..BAND_EDGES_HZ[i + 1]).contains(&1200.0));
        assert_eq!(Some(peak_band(&f)), band);
        assert!((f.rms_db + 9.0).abs() < 0.5, "{}", f.rms_db);
        assert!((f.peak_db + 6.0).abs() < 0.5, "{}", f.peak_db);
        assert!((f.centroid_hz - 1200.0).abs() / 1200.0 < 0.05);
    }

    #[test]
    fn distinguishes_dark_from_bright_sounds() {
        assert!(fp(5000.0, 0.5).centroid_hz > fp(200.0, 0.5).centroid_hz * 10.0);
    }

    #[test]
    fn is_stable_across_the_region_and_rejects_a_too_short_region() {
        let x = tone(440.0, 0.5, 2 * SR as usize);
        let a = fingerprint(&x, SR, 0, SR as usize).unwrap();
        let b = fingerprint(&x, SR, SR as usize, SR as usize).unwrap();
        assert_eq!(compare_fingerprints(&a, &b, &DEFAULT_TOLERANCE), Vec::<String>::new());
        let err = fingerprint_all(&tone(440.0, 0.5, 1000), SR).unwrap_err();
        assert!(err.to_string().contains("at least"));
    }

    #[test]
    fn accepts_identical_or_slightly_quieter_flags_real_differences() {
        let base = fp(440.0, 0.5);
        let cmp = |a: &Fingerprint| compare_fingerprints(a, &base, &DEFAULT_TOLERANCE).join(",");
        assert_eq!(cmp(&base), "");
        assert_eq!(cmp(&fp(440.0, 0.45)), ""); // -0.9 dB
        assert!(cmp(&fp(440.0, 0.25)).contains("level")); // -6 dB
        let moved = cmp(&fp(3000.0, 0.5));
        assert!(moved.contains("brightness") && moved.contains("band"), "{moved}");
    }

    #[test]
    fn ignores_bands_below_the_noise_floor_on_both_sides() {
        let base = fp(440.0, 0.5);
        let quiet = Fingerprint {
            bands_db: base.bands_db.iter().map(|&b| if b < -75.0 { -100.0 } else { b }).collect(),
            ..base.clone()
        };
        assert_eq!(compare_fingerprints(&quiet, &base, &DEFAULT_TOLERANCE), Vec::<String>::new());
    }

    #[test]
    fn refuses_to_compare_across_sample_rates() {
        let base = fp(440.0, 0.5);
        let other = Fingerprint { sample_rate: 44100.0, ..base.clone() };
        assert!(compare_fingerprints(&other, &base, &DEFAULT_TOLERANCE).join(",").contains("sample rate"));
    }

    #[test]
    fn round_trips_the_golden_json_shape() {
        let json = r#"{"sampleRate":48000,"rmsDb":-9,"peakDb":-6,"centroidHz":440,"bandsDb":[-120,-3.5]}"#;
        let f: Fingerprint = serde_json::from_str(json).unwrap();
        assert_eq!(f.sample_rate, 48000.0);
        assert_eq!(f.bands_db, vec![-120.0, -3.5]);
        let back: Fingerprint = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert_eq!(back, f);
    }
}
