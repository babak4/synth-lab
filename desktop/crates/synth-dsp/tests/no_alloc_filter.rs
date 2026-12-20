//! Real-time safety (plan 6.3) for the filter: processing and modulating never allocate.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::params::FilterType;
use synth_dsp::filter::{Biquad, BiquadParams, CutoffModulation, filter_q};
use synth_dsp::process::BLOCK;

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn filter_processes_without_allocating() {
    let params =
        BiquadParams { frequency: 1000.0, q: filter_q(5.0, FilterType::Lowpass), gain: 0.0, detune: 0.0 };
    let mut f = Biquad::new(FilterType::Lowpass, params, 48000.0);
    let m = CutoffModulation { env_amount: 0.5, key_tracking: 1.0, lfo_depth: 0.5 };
    let mut buf = [0.0f32; BLOCK];
    assert_no_alloc(|| {
        for i in 0..500u32 {
            let t = f64::from(i);
            for (j, s) in buf.iter_mut().enumerate() {
                *s = ((t * 128.0 + j as f64) * 0.05).sin() as f32;
            }
            if i == 250 {
                f.set_type(FilterType::Notch);
                f.set_resonance(5.0);
            }
            f.set_detune(m.cents((t * 0.01).fract(), 72.0, (t * 0.1).sin()));
            f.process(&mut buf);
            let _ = f.magnitude_response(440.0);
        }
    });
    assert!(buf.iter().all(|v| v.is_finite()));
}
