//! The newest [`EngineView`] for the UI, as a seqlock built only from atomics (no `unsafe`, no
//! lock). The audio thread writes once per callback and never waits; a reader retries if a write
//! overlapped its read. Each voice is packed into [`VOICE_WORDS`] words.

use std::sync::atomic::{AtomicU64, Ordering, fence};

use synth_core::contracts::{EnvPosition, EnvStage, MAX_TRACKS, VoiceState};
use synth_dsp::allocator::POOL_SIZE;

use crate::graph::{EngineView, TrackView};

const VOICE_WORDS: usize = 6;
const TRACK_WORDS: usize = 2 + POOL_SIZE * VOICE_WORDS;
/// Reads give up (keeping the previous view) after this many overlapping writes.
const READ_TRIES: usize = 64;

#[derive(Debug)]
pub struct ViewCell {
    seq: AtomicU64,
    words: Box<[AtomicU64]>,
}

impl Default for ViewCell {
    fn default() -> Self {
        ViewCell {
            seq: AtomicU64::new(0),
            words: (0..MAX_TRACKS * TRACK_WORDS).map(|_| AtomicU64::new(0)).collect(),
        }
    }
}

fn stage_bits(s: EnvStage) -> u64 {
    match s {
        EnvStage::Attack => 0,
        EnvStage::Decay => 1,
        EnvStage::Sustain => 2,
        EnvStage::Release => 3,
    }
}

fn stage_of(bits: u64) -> EnvStage {
    match bits & 3 {
        0 => EnvStage::Attack,
        1 => EnvStage::Decay,
        2 => EnvStage::Sustain,
        _ => EnvStage::Release,
    }
}

impl ViewCell {
    /// Publishes `view`. One writer only (the audio thread).
    pub fn write(&self, view: &EngineView) {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        for (t, tv) in view.iter().enumerate() {
            let w = &self.words[t * TRACK_WORDS..(t + 1) * TRACK_WORDS];
            let count = tv.voice_count.min(POOL_SIZE);
            w[0].store(u64::from(tv.active) | (count as u64) << 1, Ordering::Relaxed);
            w[1].store(tv.lfo_phase.to_bits(), Ordering::Relaxed);
            for (v, voice) in tv.voices[..count].iter().enumerate() {
                let o = 2 + v * VOICE_WORDS;
                let head = u64::from(voice.id)
                    | u64::from(voice.pitch) << 32
                    | u64::from(voice.velocity) << 40
                    | u64::from(voice.held) << 48
                    | stage_bits(voice.amp.stage) << 52
                    | stage_bits(voice.filter.stage) << 56;
                w[o].store(head, Ordering::Relaxed);
                w[o + 1].store(voice.amp.elapsed.to_bits(), Ordering::Relaxed);
                w[o + 2].store(voice.amp.level.to_bits(), Ordering::Relaxed);
                w[o + 3].store(voice.filter.elapsed.to_bits(), Ordering::Relaxed);
                w[o + 4].store(voice.filter.level.to_bits(), Ordering::Relaxed);
                w[o + 5].store(voice.lfo_phase.to_bits(), Ordering::Relaxed);
            }
        }
        self.seq.store(s.wrapping_add(2), Ordering::Release);
    }

    /// Copies the newest complete view into `out`. Returns `false` (leaving `out` as it was) if
    /// every try overlapped a write.
    pub fn read(&self, out: &mut EngineView) -> bool {
        let mut next = [TrackView::default(); MAX_TRACKS];
        for _ in 0..READ_TRIES {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            for (t, tv) in next.iter_mut().enumerate() {
                let w = &self.words[t * TRACK_WORDS..(t + 1) * TRACK_WORDS];
                let head = w[0].load(Ordering::Relaxed);
                tv.active = head & 1 == 1;
                tv.voice_count = ((head >> 1) as usize).min(POOL_SIZE);
                tv.lfo_phase = f64::from_bits(w[1].load(Ordering::Relaxed));
                for (v, voice) in tv.voices[..tv.voice_count].iter_mut().enumerate() {
                    let o = 2 + v * VOICE_WORDS;
                    let h = w[o].load(Ordering::Relaxed);
                    let f = |i: usize| f64::from_bits(w[o + i].load(Ordering::Relaxed));
                    *voice = VoiceState {
                        id: h as u32,
                        pitch: (h >> 32) as u8,
                        velocity: (h >> 40) as u8,
                        held: (h >> 48) & 1 == 1,
                        amp: EnvPosition { stage: stage_of(h >> 52), elapsed: f(1), level: f(2) },
                        filter: EnvPosition { stage: stage_of(h >> 56), elapsed: f(3), level: f(4) },
                        lfo_phase: f(5),
                    };
                }
            }
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == s1 {
                *out = next;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_view_reads_back_exactly() {
        let cell = ViewCell::default();
        let mut view = [TrackView::default(); MAX_TRACKS];
        view[3].active = true;
        view[3].voice_count = 2;
        view[3].lfo_phase = 0.25;
        view[3].voices[1] = VoiceState {
            id: 77,
            pitch: 64,
            velocity: 101,
            held: true,
            amp: EnvPosition { stage: EnvStage::Release, elapsed: 0.5, level: 0.125 },
            filter: EnvPosition { stage: EnvStage::Decay, elapsed: 0.1, level: 0.9 },
            lfo_phase: 0.75,
        };
        cell.write(&view);
        let mut out = [TrackView::default(); MAX_TRACKS];
        assert!(cell.read(&mut out));
        assert_eq!(out, view);
    }

    #[test]
    fn reads_racing_a_writer_are_never_torn() {
        let cell = std::sync::Arc::new(ViewCell::default());
        let writer = {
            let cell = std::sync::Arc::clone(&cell);
            std::thread::spawn(move || {
                let mut view = [TrackView::default(); MAX_TRACKS];
                for i in 0..20_000u32 {
                    for tv in &mut view {
                        tv.voice_count = 1;
                        tv.voices[0].id = i;
                        tv.lfo_phase = f64::from(i);
                    }
                    cell.write(&view);
                }
            })
        };
        let mut out = [TrackView::default(); MAX_TRACKS];
        while !writer.is_finished() {
            if cell.read(&mut out) {
                let id = out[0].voices[0].id;
                assert!(out.iter().all(|tv| tv.voices[0].id == id && tv.lfo_phase == f64::from(id)));
            }
        }
        writer.join().unwrap();
    }
}
