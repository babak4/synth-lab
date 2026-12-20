//! Metronome click (ports `src/audio/metronome.ts`, plan T5.2): a short sine blip, higher and louder
//! on the downbeat. The envelope is the JS one: 0 at the click time, a 2 ms linear rise to the peak, an
//! exponential fall to 0.0001 at 40 ms, then silence at 50 ms (where the JS oscillator stops).
//!
//! Clicks are triggered at sample frames and rendered sample-accurately, mixed (added) into a stereo
//! buffer (both channels get the same signal, as the JS click goes into the master input).

use synth_core::contracts::SampleTime;

/// Click frequencies in Hz.
pub const CLICK_HZ_ACCENT: f64 = 1568.0;
pub const CLICK_HZ_BEAT: f64 = 1046.5;
/// Peak gains.
pub const CLICK_PEAK_ACCENT: f64 = 0.5;
pub const CLICK_PEAK_BEAT: f64 = 0.3;
/// Envelope length (the exponential fall ends here), seconds.
pub const CLICK_S: f64 = 0.04;
/// Attack, seconds.
pub const CLICK_ATTACK_S: f64 = 0.002;
/// The oscillator stops this long after the click time, seconds.
pub const CLICK_STOP_S: f64 = CLICK_S + 0.01;
const FLOOR: f64 = 0.0001;

/// Clicks that can overlap (a click lasts 50 ms; even 240 BPM sixteenths are 62.5 ms apart).
const VOICES: usize = 4;

#[derive(Debug, Clone, Copy, Default)]
struct Click {
    active: bool,
    start: u64,
    accent: bool,
}

/// Renders scheduled clicks. Never allocates after `new`.
#[derive(Debug, Clone)]
pub struct Metronome {
    sample_rate: f64,
    clicks: [Click; VOICES],
    stop_frames: u64,
}

impl Metronome {
    pub fn new(sample_rate: f64) -> Self {
        Metronome {
            sample_rate,
            clicks: [Click::default(); VOICES],
            stop_frames: (CLICK_STOP_S * sample_rate).round() as u64,
        }
    }

    /// Schedule a click at frame `at`. If every voice is busy the oldest is replaced.
    pub fn trigger(&mut self, at: SampleTime, accent: bool) {
        let slot = self.clicks.iter().position(|c| !c.active).unwrap_or_else(|| {
            let mut oldest = 0;
            for (i, c) in self.clicks.iter().enumerate() {
                if c.start < self.clicks[oldest].start {
                    oldest = i;
                }
            }
            oldest
        });
        self.clicks[slot] = Click { active: true, start: at.0, accent };
    }

    /// Cancel every click, including ones not yet sounding (stop and seek).
    pub fn cancel_all(&mut self) {
        for c in &mut self.clicks {
            c.active = false;
        }
    }

    /// Clicks scheduled or sounding.
    pub fn active_count(&self) -> usize {
        self.clicks.iter().filter(|c| c.active).count()
    }

    /// Gain of a click `n` frames after it starts.
    fn gain(&self, n: u64, peak: f64) -> f64 {
        let t = n as f64 / self.sample_rate;
        if t < CLICK_ATTACK_S {
            peak * t / CLICK_ATTACK_S
        } else if t < CLICK_S {
            // Web Audio's exponential ramp from the peak (at the end of the attack) to the floor.
            peak * (FLOOR / peak).powf((t - CLICK_ATTACK_S) / (CLICK_S - CLICK_ATTACK_S))
        } else {
            FLOOR
        }
    }

    /// Add the clicks into `left` and `right`; `start` is the frame of `left[0]`.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], start: SampleTime) {
        let len = left.len().min(right.len()) as u64;
        let end = start.0 + len;
        for i in 0..VOICES {
            let c = self.clicks[i];
            if !c.active || c.start >= end {
                continue;
            }
            let (hz, peak) = if c.accent {
                (CLICK_HZ_ACCENT, CLICK_PEAK_ACCENT)
            } else {
                (CLICK_HZ_BEAT, CLICK_PEAK_BEAT)
            };
            let stop = c.start + self.stop_frames;
            let from = c.start.max(start.0);
            let to = stop.min(end);
            let omega = std::f64::consts::TAU * hz / self.sample_rate;
            for frame in from..to {
                let n = frame - c.start;
                let s = (omega * n as f64).sin() * self.gain(n, peak);
                let k = (frame - start.0) as usize;
                left[k] += s as f32;
                right[k] += s as f32;
            }
            if stop <= end {
                self.clicks[i].active = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{dominant_frequency, first_above, last_above, peak};

    const SR: f64 = 48_000.0;

    fn render(m: &mut Metronome, frames: usize) -> Vec<f32> {
        let mut l = vec![0.0; frames];
        let mut r = vec![0.0; frames];
        for (i, (bl, br)) in l.chunks_mut(128).zip(r.chunks_mut(128)).enumerate() {
            m.process(bl, br, SampleTime((i * 128) as u64));
        }
        assert_eq!(l, r);
        l
    }

    #[test]
    fn accent_is_higher_and_louder_than_a_beat() {
        let mut m = Metronome::new(SR);
        m.trigger(SampleTime(1000), true);
        m.trigger(SampleTime(24_000), false);
        let out = render(&mut m, 48_000);
        let (a, b) = (&out[..12_000], &out[24_000..36_000]);
        assert!((peak(a) - 0.5).abs() < 0.02, "accent peak {}", peak(a));
        assert!((peak(b) - 0.3).abs() < 0.02, "beat peak {}", peak(b));
        let fa = dominant_frequency(&out, SR, 2048, 1000, 200.0, 5000.0);
        let fb = dominant_frequency(&out, SR, 2048, 24_000, 200.0, 5000.0);
        assert!((fa - 1568.0).abs() < 30.0, "{fa}");
        assert!((fb - 1046.5).abs() < 30.0, "{fb}");
    }

    #[test]
    fn click_starts_on_its_frame_and_lasts_50_ms() {
        let mut m = Metronome::new(SR);
        m.trigger(SampleTime(1000), true);
        let out = render(&mut m, 9600);
        assert!(out[..1000].iter().all(|&s| s == 0.0));
        let first = first_above(&out, 1e-3).unwrap();
        assert!((1000..1010).contains(&first), "{first}");
        let last = last_above(&out, 0.0).unwrap();
        assert!(last < 1000 + 2400, "{last}");
        // Most of the energy is in the first 20 ms.
        assert!(peak(&out[1000 + 1440..]) < 0.02);
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn cancel_silences_scheduled_clicks() {
        let mut m = Metronome::new(SR);
        m.trigger(SampleTime(4000), true);
        m.cancel_all();
        assert!(render(&mut m, 9600).iter().all(|&s| s == 0.0));
    }
}
