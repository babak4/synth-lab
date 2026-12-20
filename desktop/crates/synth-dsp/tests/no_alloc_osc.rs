//! Real-time safety for the oscillators (plan 6.3): rendering, swapping waveforms, detuning and
//! restarting slots never touch the heap.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::params::{SubWaveform, Waveform};
use synth_dsp::osc::{Noise, OscShape, OscSlot, Oscillator, SlotInputs};
use synth_dsp::process::BLOCK;

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn oscillators_render_without_allocating() {
    let sr = 48000.0;
    let mut slot = OscSlot::new(Waveform::Sawtooth, sr);
    let mut sub = OscSlot::new(SubWaveform::Square, sr);
    let mut osc = Oscillator::new(OscShape::Pulse, sr);
    let mut noise = Noise::new(1);
    let pitch = [220.0f32; BLOCK];
    let cents = [5.0f32; BLOCK];
    let pw = [0.1f32; BLOCK];
    let mut out = [0.0f32; BLOCK];
    let shapes = [Waveform::Sine, Waveform::Triangle, Waveform::Square, Waveform::Pulse, Waveform::Sawtooth];
    assert_no_alloc(|| {
        for i in 0..400u32 {
            let t = f64::from(i) * BLOCK as f64 / sr;
            if i == 0 {
                slot.start(0.0);
                sub.start(0.0);
            }
            if i % 7 == 3 {
                slot.set_kind(shapes[(i as usize / 7) % shapes.len()], t);
                slot.set_detune(f64::from(i % 50), t, 0.01);
                slot.set_pulse_width(0.3, t, 0.01);
            }
            if i == 300 {
                slot.stop(t);
                slot.reset(Waveform::Pulse.into());
                slot.start(t);
            }
            let inputs = SlotInputs { pitch_hz: &pitch, pitch_mod_cents: Some(&cents), pw_mod: Some(&pw) };
            slot.process(inputs, &mut out, t);
            sub.process(SlotInputs { pitch_hz: &pitch, pitch_mod_cents: None, pw_mod: None }, &mut out, t);
            osc.process(&pitch, Some(&pw), &mut out);
            noise.process(&mut out);
        }
    });
}
