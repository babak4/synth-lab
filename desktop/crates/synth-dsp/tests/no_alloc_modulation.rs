//! Real-time safety (plan 6.3) for the envelope and the LFO (R2.4): commands and rendering never
//! allocate or free.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::contracts::SampleTime;
use synth_core::params::{LfoDestination, LfoShape};
use synth_dsp::envelope::{Envelope, EnvelopeShape};
use synth_dsp::lfo::{Lfo, LfoSettings, ModOutputs};
use synth_dsp::process::{BLOCK, Process};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f64 = 48000.0;

#[test]
fn envelope_renders_without_allocating() {
    let mut e = Envelope::new(SR);
    let mut out = [0.0f32; BLOCK];
    let shape = EnvelopeShape { attack: 0.01, decay: 0.05, sustain: 0.5, release: 0.05 };
    assert_no_alloc(|| {
        for i in 0..2000u64 {
            let t = (i * BLOCK as u64) as f64 / SR;
            match i % 40 {
                0 => e.gate_on(t, shape, 1.0),
                3 => e.gate_on(t, shape, 0.7),
                10 => e.set_sustain(t, 0.8),
                25 => e.gate_off(t),
                _ => {}
            }
            e.process(&mut out, SampleTime(i * BLOCK as u64));
            let _ = e.stage_at(t);
        }
    });
}

#[test]
fn lfo_renders_without_allocating() {
    let settings =
        LfoSettings { shape: LfoShape::Sine, rate_hz: 5.0, depth: 0.5, destination: LfoDestination::Pitch };
    let mut lfo = Lfo::new(SR, settings, 7);
    let mut bufs = [[0.0f32; BLOCK]; 5];
    let shapes = LfoShape::ALL;
    let dests =
        [LfoDestination::Pitch, LfoDestination::Cutoff, LfoDestination::Amp, LfoDestination::PulseWidth];
    assert_no_alloc(|| {
        for i in 0..2000u64 {
            let t = (i * BLOCK as u64) as f64 / SR;
            match i % 50 {
                0 => lfo.set_shape(shapes[(i / 50) as usize % shapes.len()], t),
                10 => lfo.restart(t),
                20 => lfo.set_rate(1.0 + (i % 7) as f64, t),
                30 => lfo.set_destination(dests[(i / 50) as usize % 4], t),
                40 => lfo.set_depth((i % 3) as f64 / 2.0, t),
                _ => {}
            }
            let [raw, pitch, cutoff, amp, pw] = &mut bufs;
            let mut o =
                ModOutputs { raw, pitch_cents: pitch, cutoff_cents: cutoff, amp_gain: amp, pulse_width: pw };
            lfo.process_mod(&mut o, SampleTime(i * BLOCK as u64));
            lfo.process(&mut bufs[0], SampleTime(i * BLOCK as u64));
            let _ = lfo.phase_at(t);
        }
    });
}
