//! Procedural reverb impulse responses (`impulse.ts`): decaying, progressively darker noise with a
//! few early reflections. Pure and seeded (mulberry32, same seeds), so the result is deterministic.

use synth_core::params::ReverbSize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImpulseSpec {
    /// Time for the tail to fall 60 dB, in seconds.
    pub rt60: f64,
    /// Silence before the first reflection, in seconds.
    pub pre_delay: f64,
    /// Cutoff (Hz) of the one-pole darkening at t = 0 and at the end of the tail.
    pub bright_hz: f64,
    pub dark_hz: f64,
    /// Early reflection count and the time window (s) they fall in.
    pub early_count: u32,
    pub early_spread: f64,
}

/// Specs in `ReverbSize::ALL` order (short, room, hall).
pub const IMPULSE_SPECS: [ImpulseSpec; 3] = [
    ImpulseSpec {
        rt60: 0.45,
        pre_delay: 0.002,
        bright_hz: 9000.0,
        dark_hz: 2500.0,
        early_count: 4,
        early_spread: 0.02,
    },
    ImpulseSpec {
        rt60: 1.3,
        pre_delay: 0.008,
        bright_hz: 8000.0,
        dark_hz: 1800.0,
        early_count: 8,
        early_spread: 0.04,
    },
    ImpulseSpec {
        rt60: 3.0,
        pre_delay: 0.02,
        bright_hz: 7000.0,
        dark_hz: 1200.0,
        early_count: 14,
        early_spread: 0.09,
    },
];

/// Tail length as a multiple of RT60: ends the impulse at about −66 dB.
pub const TAIL_FACTOR: f64 = 1.1;

pub(crate) fn size_index(size: ReverbSize) -> usize {
    match size {
        ReverbSize::Short => 0,
        ReverbSize::Room => 1,
        ReverbSize::Hall => 2,
    }
}

pub fn spec(size: ReverbSize) -> &'static ImpulseSpec {
    &IMPULSE_SPECS[size_index(size)]
}

/// Impulse length in frames.
pub fn impulse_len(size: ReverbSize, sample_rate: f64) -> usize {
    let s = spec(size);
    ((s.rt60 * TAIL_FACTOR + s.pre_delay) * sample_rate).round() as usize
}

/// mulberry32: tiny seeded PRNG, bit-identical to the JS.
struct Mulberry32(u32);

impl Mulberry32 {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let s = self.0;
        let mut t = (s ^ (s >> 15)).wrapping_mul(1 | s);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(0x3d | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

/// Returns `[left, right]`, normalised to unit energy per channel on average.
pub fn generate_impulse(size: ReverbSize, sample_rate: f64) -> [Vec<f32>; 2] {
    let spec = spec(size);
    let n = impulse_len(size, sample_rate);
    let tau = spec.rt60 / 1000f64.ln(); // amplitude time constant: −60 dB at rt60
    let pre = (spec.pre_delay * sample_rate).round() as usize;
    let seed_base: u32 = match size {
        ReverbSize::Short => 11,
        ReverbSize::Room => 23,
        ReverbSize::Hall => 37,
    };
    let mut channels = [0u32, 1].map(|ch| {
        let mut rand = Mulberry32(seed_base * 100 + ch);
        let mut out = vec![0.0f32; n];
        let mut lp = 0.0;
        for (i, o) in out.iter_mut().enumerate().skip(pre) {
            let t = (i - pre) as f64 / sample_rate;
            // Cutoff slides from bright to dark across the tail (high frequencies die first).
            let frac = (t / (spec.rt60 * 1.2)).min(1.0);
            let fc = spec.bright_hz * (spec.dark_hz / spec.bright_hz).powf(frac);
            let a = 1.0 - (-2.0 * std::f64::consts::PI * fc / sample_rate).exp();
            lp += a * ((rand.next() * 2.0 - 1.0) - lp);
            *o = (lp * (-t / tau).exp()) as f32;
        }
        // Early reflections: sparse spikes, independent per channel for width.
        for k in 0..spec.early_count {
            let at = pre + (rand.next() * spec.early_spread * sample_rate).round() as usize;
            if at < n {
                // The sign is drawn only for a reflection inside the impulse, as in the JS.
                let sign = if rand.next() < 0.5 { -1.0 } else { 1.0 };
                out[at] = (f64::from(out[at])
                    + sign * (0.9 - 0.6 * (f64::from(k) / f64::from(spec.early_count))))
                    as f32;
            }
        }
        out
    });
    let e: f64 = channels.iter().flatten().map(|&v| f64::from(v) * f64::from(v)).sum();
    let g = 1.0 / (e / 2.0).sqrt();
    for c in &mut channels {
        for v in c.iter_mut() {
            *v = (f64::from(*v) * g) as f32;
        }
    }
    channels
}

/// Reverberation time from the Schroeder backward-integrated energy decay curve: twice the time
/// from −5 dB to −35 dB.
pub fn measure_rt60(ir: &[f32], sample_rate: f64) -> f64 {
    let mut edc = vec![0.0f64; ir.len()];
    let mut acc = 0.0;
    for i in (0..ir.len()).rev() {
        acc += f64::from(ir[i]) * f64::from(ir[i]);
        edc[i] = acc;
    }
    let total = edc[0];
    let db = |i: usize| 10.0 * (edc[i] / total + 1e-30).log10();
    let mut i5 = 0;
    let mut i35 = 0;
    for i in 0..ir.len() {
        if i5 == 0 && db(i) <= -5.0 {
            i5 = i;
        }
        if i35 == 0 && db(i) <= -35.0 {
            i35 = i;
            break;
        }
    }
    (i35 as f64 - i5 as f64) / sample_rate * 2.0
}
