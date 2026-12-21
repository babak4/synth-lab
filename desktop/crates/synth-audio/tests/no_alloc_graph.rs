//! Real-time safety of the bridge (plan R3.1 acceptance, plan 6.3): a UI thread sends 10,000
//! commands per second of audio for a minute (notes, sustain, parameters, patch loads, reverb size
//! changes, tempo, master level, tracks added and removed) while the render thread runs the graph
//! in device-sized callbacks under `assert_no_alloc`. Nothing is dropped, nothing allocates or
//! frees on the render thread, and no note is left sounding.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_audio::{Controller, RealEngine};
use synth_core::contracts::{CommandKind, EngineCommand, Patch, SampleTime, SynthEngine};
use synth_core::params::{
    FilterType, LfoDestination, ParamId, ParamValue, ReverbSize, VoiceMode, WaveformOrOff,
};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f64 = 48_000.0;
const SECONDS: f64 = 60.0;
const PER_SECOND: f64 = 10_000.0;
const CALLBACK: usize = 256;
const TRACKS: usize = 4;

/// Deterministic pseudo-random numbers (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn rich_patch(i: usize) -> Patch {
    let mut p = Patch::default();
    let q = &mut p.params;
    q.osc_b_waveform = WaveformOrOff::Pulse;
    q.mix_osc_b = 0.5;
    q.mix_noise = 0.05;
    q.filter_type = FilterType::Lowpass;
    q.filter_env_amount = 0.5;
    q.lfo_depth = 0.3;
    q.lfo_destination = LfoDestination::Cutoff;
    q.lfo_retrigger = i.is_multiple_of(2);
    q.voice_mode = if i == 3 { VoiceMode::Legato } else { VoiceMode::Poly };
    q.dist_on = true;
    q.delay_on = true;
    q.reverb_on = true;
    q.reverb_size = [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall][i % 3];
    q.amp_env_release = 0.1;
    p
}

/// One random command for `engines`, sometimes replacing a track (built on this thread).
fn send_one(c: &Arc<Controller>, engines: &mut [RealEngine], rng: &mut Rng) {
    let t = rng.below(TRACKS as u64) as usize;
    let e = &mut engines[t];
    match rng.below(100) {
        0..40 => e.note_on(36 + rng.below(48) as u8, 1 + rng.below(127) as u8, None),
        40..80 => e.note_off(36 + rng.below(48) as u8, None),
        80..84 => e.set_sustain(rng.below(2) == 0, None),
        84..92 => {
            let cutoff = 40.0 + rng.below(15_000) as f64;
            e.set_param(ParamId::FilterCutoff, ParamValue::Number(cutoff), None).unwrap();
        }
        92..94 => {
            let size = [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall][rng.below(3) as usize];
            e.set_param(ParamId::ReverbSize, ParamValue::Enum(size.id()), None).unwrap();
        }
        94 => e.set_param(ParamId::ReverbOn, ParamValue::Bool(rng.below(2) == 0), None).unwrap(),
        95 => {
            let mut p = rich_patch(rng.below(4) as usize);
            p.params.osc_a_octave = rng.below(3) as f64 - 1.0;
            e.load_patch(&p);
        }
        96 => e.set_tempo(60.0 + rng.below(120) as f64),
        97 => {
            let gain = 0.1 + rng.below(100) as f32 / 100.0;
            c.send(EngineCommand { at: SampleTime(0), kind: CommandKind::SetMasterGain { gain } });
        }
        98 => e.all_notes_off(),
        _ => {
            if rng.below(20) == 0 {
                // Replace the track: dispose and claim the slot again with a fresh engine.
                e.dispose();
                engines[t] = RealEngine::new(c, rich_patch(t)).expect("the slot was just freed");
            } else {
                e.note_on(60, 100, None);
            }
        }
    }
}

#[test]
fn ten_thousand_commands_per_second_for_a_minute_without_allocating_or_dropping() {
    let c = Controller::new();
    let mut graph = c.connect(SR);
    let mut engines: Vec<RealEngine> =
        (0..TRACKS).map(|i| RealEngine::new(&c, rich_patch(i)).unwrap()).collect();
    let shared = c.shared().unwrap();
    let total = (SECONDS * PER_SECOND) as u64;
    let sent = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));

    let render = {
        let (sent, done, shared) = (Arc::clone(&sent), Arc::clone(&done), Arc::clone(&shared));
        std::thread::spawn(move || {
            let mut buf = vec![0.0f32; CALLBACK * 2];
            let mut peak = 0.0f32;
            while !done.load(Ordering::Acquire) {
                // Keep pace with the sender: 10,000 commands per second of audio.
                let due = (shared.frames() as f64 / SR * PER_SECOND) as u64;
                if due.min(total) > sent.load(Ordering::Acquire) {
                    std::thread::yield_now();
                    continue;
                }
                assert_no_alloc(|| graph.render(&mut buf, 2));
                peak = buf.iter().fold(peak, |m, s| m.max(s.abs()));
                assert!(buf.iter().all(|s| s.is_finite()));
            }
            (graph, peak)
        })
    };

    let mut rng = Rng(0x5EED_CAFE);
    let mut n = 0u64;
    while n < total {
        let due = ((shared.frames() as f64 / SR + 0.05) * PER_SECOND) as u64;
        while n < due.min(total) {
            send_one(&c, &mut engines, &mut rng);
            n += 1;
            sent.store(n, Ordering::Release);
        }
        std::thread::yield_now();
    }
    // Release everything and let the tails ring out.
    for e in &mut engines {
        e.set_sustain(false, None);
        e.all_notes_off();
    }
    let end = shared.frames() + (2.0 * SR) as u64;
    while shared.frames() < end {
        std::thread::yield_now();
    }
    done.store(true, Ordering::Release);
    let (graph, peak) = render.join().expect("the render thread did not panic");

    assert_eq!(n, total);
    assert!(shared.frames() as f64 / SR >= SECONDS);
    assert_eq!(shared.dropped(), 0, "no command was dropped");
    assert!(peak > 0.01, "it made sound");
    for e in &engines {
        assert_eq!(e.voice_states().len(), 0, "no stuck notes on slot {}", e.slot().0);
    }
    let stats = shared.callback_stats();
    eprintln!(
        "{} callbacks, load p50 {:.2} p99 {:.2} max {:.2}",
        stats.callbacks, stats.p50, stats.p99, stats.max
    );
    drop(graph);
}
