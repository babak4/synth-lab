//! Offline rendering into buffers (plan R2.1): what the tests, golden renders and benchmarks use
//! instead of an `OfflineAudioContext`.

use synth_core::contracts::{SampleTime, Seconds};

use crate::process::{BLOCK, Process, ProcessStereo};

/// Frames in `seconds` at `sample_rate`.
pub fn frames(seconds: f64, sample_rate: f64) -> usize {
    Seconds(seconds).to_samples(sample_rate).0 as usize
}

/// Render `seconds` of a mono unit in [`BLOCK`]-sized blocks.
pub fn render(seconds: f64, sample_rate: f64, unit: &mut impl Process) -> Vec<f32> {
    let mut out = vec![0.0; frames(seconds, sample_rate)];
    for (i, block) in out.chunks_mut(BLOCK).enumerate() {
        unit.process(block, SampleTime((i * BLOCK) as u64));
    }
    out
}

/// Render `seconds` of a stereo unit in [`BLOCK`]-sized blocks; returns `(left, right)`.
pub fn render_stereo(seconds: f64, sample_rate: f64, unit: &mut impl ProcessStereo) -> (Vec<f32>, Vec<f32>) {
    let n = frames(seconds, sample_rate);
    let mut left = vec![0.0; n];
    let mut right = vec![0.0; n];
    for (i, (l, r)) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)).enumerate() {
        unit.process_stereo(l, r, SampleTime((i * BLOCK) as u64));
    }
    (left, right)
}

/// `(left + right) / 2`.
pub fn mono(left: &[f32], right: &[f32]) -> Vec<f32> {
    left.iter().zip(right).map(|(l, r)| (l + r) * 0.5).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_in_blocks_with_frame_positions() {
        let mut starts = Vec::new();
        let mut unit = |out: &mut [f32], start: SampleTime| {
            starts.push(start.0);
            out.fill(1.0);
        };
        let out = render(300.0 / 48000.0, 48000.0, &mut unit);
        assert_eq!(out.len(), 300);
        assert!(out.iter().all(|&v| v == 1.0));
        assert_eq!(starts, vec![0, 128, 256]);
    }
}
