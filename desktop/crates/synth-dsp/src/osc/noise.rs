//! Seeded white noise. The JS voice loops a 2 s buffer of `Math.random()` noise from a random
//! offset; here a seeded PRNG runs forever, so renders are deterministic.

/// mulberry32, the PRNG `effects/impulse.ts` uses, bit for bit (`next_f64` equals the JS value).
#[derive(Debug, Clone, Copy)]
pub struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    pub fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let s = self.state;
        let mut t = (s ^ (s >> 15)).wrapping_mul(1 | s);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(0x3d | t)) ^ t;
        t ^ (t >> 14)
    }

    /// Uniform in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        f64::from(self.next_u32()) / 4_294_967_296.0
    }
}

/// Uniform white noise in `[-1, 1)` (RMS 1/√3, as the JS noise buffer).
#[derive(Debug, Clone, Copy)]
pub struct Noise {
    rng: Mulberry32,
}

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self { rng: Mulberry32::new(seed) }
    }

    /// Restart the sequence from `seed` (give each voice its own seed so voices are uncorrelated).
    pub fn reseed(&mut self, seed: u32) {
        self.rng = Mulberry32::new(seed);
    }

    pub fn process(&mut self, out: &mut [f32]) {
        for o in out {
            *o = (self.rng.next_f64() * 2.0 - 1.0) as f32;
        }
    }
}
