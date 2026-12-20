//! Measurements over rendered audio for tests and benchmarks (ports `src/audio/analysis.ts`'s
//! pure helpers and `src/audio/testing/measure.ts`, plan R2.1). These allocate and are never used
//! on the audio thread.

use realfft::RealFftPlanner;

pub use synth_core::db::{from_db, to_db};

pub fn peak(x: &[f32]) -> f64 {
    x.iter().fold(0.0f64, |p, &v| p.max(f64::from(v.abs())))
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Largest sample-to-sample step. A discontinuity (click) shows up as an outlier here.
pub fn max_step(x: &[f32]) -> f64 {
    x.windows(2).fold(0.0f64, |m, w| m.max(f64::from((w[1] - w[0]).abs())))
}

/// Positions where the step between samples exceeds `threshold`.
pub fn find_clicks(x: &[f32], threshold: f64) -> Vec<usize> {
    (1..x.len()).filter(|&i| f64::from((x[i] - x[i - 1]).abs()) > threshold).collect()
}

/// RMS per consecutive window.
pub fn rms_windows(x: &[f32], window: usize) -> Vec<f64> {
    x.chunks_exact(window).map(rms).collect()
}

/// First sample index where |x| exceeds `threshold`.
pub fn first_above(x: &[f32], threshold: f64) -> Option<usize> {
    x.iter().position(|&v| f64::from(v.abs()) > threshold)
}

/// Last sample index where |x| exceeds `threshold`.
pub fn last_above(x: &[f32], threshold: f64) -> Option<usize> {
    x.iter().rposition(|&v| f64::from(v.abs()) > threshold)
}

/// Single-sided amplitude spectrum (bins `0..=size/2`) of `x[start..start + size]` with a Hann
/// window, scaled so a full-scale sine centred on a bin reads about 1.0. Samples past the end of
/// `x` count as zero. `size` must be even.
pub fn spectrum(x: &[f32], size: usize, start: usize) -> Vec<f64> {
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(size);
    let mut input = fft.make_input_vec();
    let mut wsum = 0.0;
    for (i, v) in input.iter_mut().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / size as f64).cos();
        *v = f64::from(x.get(start + i).copied().unwrap_or(0.0)) * w;
        wsum += w;
    }
    let mut output = fft.make_output_vec();
    fft.process(&mut input, &mut output).expect("fft sizes come from the plan");
    output.iter().map(|c| 2.0 * c.norm() / wsum).collect()
}

/// Frequency (Hz) of the strongest spectral peak in `[min_hz, max_hz]`, with parabolic
/// interpolation between bins.
pub fn dominant_frequency(
    x: &[f32],
    sample_rate: f64,
    size: usize,
    start: usize,
    min_hz: f64,
    max_hz: f64,
) -> f64 {
    let mag = spectrum(x, size, start);
    let bin_hz = sample_rate / size as f64;
    let lo = ((min_hz / bin_hz).floor() as usize).max(1);
    let hi = ((max_hz / bin_hz).ceil() as usize).min(mag.len() - 2);
    let mut best = lo;
    for k in lo..=hi {
        if mag[k] > mag[best] {
            best = k;
        }
    }
    let a = (mag[best - 1] + 1e-20).ln();
    let b = (mag[best] + 1e-20).ln();
    let c = (mag[best + 1] + 1e-20).ln();
    let denom = a - 2.0 * b + c;
    let shift = if denom == 0.0 { 0.0 } else { 0.5 * (a - c) / denom };
    (best as f64 + shift) * bin_hz
}

/// Amplitude near `hz` (max of ±1 bin) in a spectrum from [`spectrum`].
pub fn amplitude_at(mag: &[f64], sample_rate: f64, size: usize, hz: f64) -> f64 {
    let k = (hz * size as f64 / sample_rate).round() as usize;
    let get = |i: usize| mag.get(i).copied().unwrap_or(0.0);
    get(k.wrapping_sub(1)).max(get(k)).max(get(k + 1))
}

/// Exact amplitude of the component at `hz` with a rectangular-window DFT. Leakage-free only when
/// `x` covers a whole number of periods of every component present.
pub fn tone_amplitude(x: &[f32], sample_rate: f64, hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / sample_rate;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        re += f64::from(v) * (w * i as f64).cos();
        im -= f64::from(v) * (w * i as f64).sin();
    }
    2.0 * re.hypot(im) / x.len() as f64
}

/// Pitch (Hz) from rising zero crossings, interpolated between samples. Best for clean, low-
/// harmonic signals; use [`dominant_frequency`] for rich ones.
pub fn pitch_by_zero_crossings(x: &[f32], sample_rate: f64) -> Option<f64> {
    let mut first = None;
    let mut last = 0.0;
    let mut count = 0usize;
    for i in 1..x.len() {
        let (a, b) = (f64::from(x[i - 1]), f64::from(x[i]));
        if a < 0.0 && b >= 0.0 {
            let at = (i - 1) as f64 + a / (a - b);
            if first.is_none() {
                first = Some(at);
            } else {
                count += 1;
            }
            last = at;
        }
    }
    let first = first?;
    (count > 0).then(|| count as f64 * sample_rate / (last - first))
}

/// Pitch difference in cents.
pub fn cents(hz: f64, reference: f64) -> f64 {
    1200.0 * (hz / reference).log2()
}

/// Local maxima of a spectrum above `floor` (linear amplitude), as `(hz, amplitude)`, loudest
/// first.
pub fn spectral_peaks(mag: &[f64], sample_rate: f64, size: usize, floor: f64) -> Vec<(f64, f64)> {
    let bin_hz = sample_rate / size as f64;
    let mut peaks: Vec<(f64, f64)> = (1..mag.len().saturating_sub(1))
        .filter(|&k| mag[k] > floor && mag[k] >= mag[k - 1] && mag[k] > mag[k + 1])
        .map(|k| (k as f64 * bin_hz, mag[k]))
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    peaks
}

/// Sample indices where the short-term RMS (window `window`) rises from below `threshold` to above
/// it: note onsets.
pub fn onsets(x: &[f32], window: usize, threshold: f64) -> Vec<usize> {
    let mut out = Vec::new();
    let mut above = false;
    for (w, chunk) in x.chunks(window).enumerate() {
        let r = rms(chunk);
        if !above && r > threshold {
            let start = w * window;
            out.push(start + first_above(chunk, threshold).unwrap_or(0));
        }
        above = r > threshold;
    }
    out
}

/// A measured value per window.
#[derive(Debug, Clone)]
pub struct Series {
    pub values: Vec<f64>,
    /// Windows per second.
    pub rate: f64,
}

/// Apply `f` to successive windows (start index) of `x`.
pub fn windowed(len: usize, sample_rate: f64, size: usize, hop: usize, f: impl Fn(usize) -> f64) -> Series {
    let mut values = Vec::new();
    let mut s = 0;
    while s + size <= len {
        values.push(f(s));
        s += hop;
    }
    Series { values, rate: sample_rate / hop as f64 }
}

pub fn rms_series(x: &[f32], sample_rate: f64, window_ms: f64) -> Series {
    let size = (sample_rate * window_ms / 1000.0).round() as usize;
    windowed(x.len(), sample_rate, size, size, |s| rms(&x[s..s + size]))
}

/// Spectral centroid (Hz) of the window at `start`, over 40 Hz to 16 kHz.
pub fn centroid_at(x: &[f32], sample_rate: f64, start: usize, size: usize) -> f64 {
    let mag = spectrum(x, size, start);
    let bin_hz = sample_rate / size as f64;
    let (mut num, mut den) = (0.0, 0.0);
    let lo = (40.0 / bin_hz).ceil() as usize;
    let hi = mag.len().min((16000.0 / bin_hz).floor() as usize);
    for (k, m) in mag.iter().enumerate().take(hi).skip(lo) {
        let p = m * m;
        num += p * k as f64 * bin_hz;
        den += p;
    }
    if den > 0.0 { num / den } else { 0.0 }
}

pub fn centroid_series(x: &[f32], sample_rate: f64, hop: usize, size: usize) -> Series {
    windowed(x.len(), sample_rate, size, hop, |s| centroid_at(x, sample_rate, s, size))
}

/// Strongest periodic component of a series between `min_hz` and `max_hz`, as `(hz, depth)` with
/// depth relative to the series mean.
pub fn modulation_frequency(series: &Series, min_hz: f64, max_hz: f64, steps: usize) -> (f64, f64) {
    let v = &series.values;
    let m = mean(v);
    let mut best = (0.0, 0.0);
    for i in 0..=steps {
        let hz = min_hz + (max_hz - min_hz) * i as f64 / steps as f64;
        let (mut re, mut im) = (0.0, 0.0);
        for (k, &a) in v.iter().enumerate() {
            let t = k as f64 / series.rate;
            re += (a - m) * (2.0 * std::f64::consts::PI * hz * t).cos();
            im -= (a - m) * (2.0 * std::f64::consts::PI * hz * t).sin();
        }
        let amp = 2.0 * re.hypot(im) / v.len() as f64;
        if amp > best.1 * m || best.0 == 0.0 {
            best = (hz, if m > 0.0 { amp / m } else { 0.0 });
        }
    }
    best
}

pub fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

pub fn std_dev(v: &[f64]) -> f64 {
    let m = mean(v);
    (v.iter().map(|a| (a - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

/// Fraction of spectral power above `cut_hz` in the window at `start`.
pub fn high_share(x: &[f32], sample_rate: f64, start: usize, cut_hz: f64, size: usize) -> f64 {
    let mag = spectrum(x, size, start);
    let cut = (cut_hz * size as f64 / sample_rate).round() as usize;
    let (mut hi, mut all) = (0.0, 0.0);
    for (k, m) in mag.iter().enumerate().skip(1) {
        let p = m * m;
        all += p;
        if k >= cut {
            hi += p;
        }
    }
    if all > 0.0 { hi / all } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, sr: f64, n: usize, amp: f64) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32).collect()
    }

    #[test]
    fn level_helpers() {
        let x = sine(480.0, 48000.0, 4800, 0.5);
        assert!((peak(&x) - 0.5).abs() < 1e-3);
        assert!((rms(&x) - 0.5 / 2f64.sqrt()).abs() < 1e-3);
        assert_eq!(first_above(&[0.0, 0.0, 0.2], 0.1), Some(2));
        assert_eq!(last_above(&[0.2, 0.0, 0.0], 0.1), Some(0));
        assert_eq!(find_clicks(&[0.0, 0.0, 1.0, 1.0], 0.5), vec![2]);
    }

    #[test]
    fn spectrum_reads_full_scale_sine_near_one() {
        let sr = 48000.0;
        let size = 4096;
        let hz = 48.0 * sr / size as f64; // centred on bin 48
        let x = sine(hz, sr, size, 1.0);
        let mag = spectrum(&x, size, 0);
        assert!((mag[48] - 1.0).abs() < 0.01, "{}", mag[48]);
        assert!((amplitude_at(&mag, sr, size, hz) - 1.0).abs() < 0.01);
    }

    #[test]
    fn pitch_estimators_agree() {
        let sr = 48000.0;
        let x = sine(440.0, sr, 48000, 0.8);
        let f = dominant_frequency(&x, sr, 16384, 0, 20.0, 20000.0);
        assert!(cents(f, 440.0).abs() < 0.5, "{f}");
        let z = pitch_by_zero_crossings(&x, sr).unwrap();
        assert!(cents(z, 440.0).abs() < 0.1, "{z}");
        assert!((tone_amplitude(&sine(480.0, sr, 4800, 0.3), sr, 480.0) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn peaks_and_onsets() {
        let sr = 48000.0;
        let mut x = vec![0.0f32; 4800];
        x.extend(sine(1000.0, sr, 4800, 0.5));
        assert_eq!(onsets(&x, 128, 0.05).len(), 1);
        let mag = spectrum(&x, 4096, 4800);
        let p = spectral_peaks(&mag, sr, 4096, 0.01);
        assert!((p[0].0 - 1000.0).abs() < sr / 4096.0);
    }

    #[test]
    fn modulation_finds_tremolo_rate() {
        let sr = 48000.0;
        let x: Vec<f32> = (0..96000)
            .map(|i| {
                let t = f64::from(i) / sr;
                ((1.0 + 0.5 * (2.0 * std::f64::consts::PI * 5.0 * t).sin())
                    * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as f32
            })
            .collect();
        let s = rms_series(&x, sr, 10.0);
        let (hz, depth) = modulation_frequency(&s, 1.0, 10.0, 90);
        assert!((hz - 5.0).abs() < 0.2, "{hz}");
        assert!(depth > 0.3);
    }
}
