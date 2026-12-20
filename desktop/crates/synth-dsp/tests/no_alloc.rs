//! Real-time safety (plan 6.3): rendering never allocates or frees. The global allocator aborts
//! the test if any code inside `assert_no_alloc` touches the heap. Each DSP unit adds a case here.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::contracts::SampleTime;
use synth_dsp::param::SmoothedParam;
use synth_dsp::process::BLOCK;

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn smoothed_param_renders_without_allocating() {
    let mut p = SmoothedParam::new(0.0);
    let mut out = [0.0f32; BLOCK];
    assert_no_alloc(|| {
        p.set_value_at_time(0.5, 0.001);
        p.linear_ramp_to_value_at_time(1.0, 0.01);
        p.exponential_ramp_to_value_at_time(0.1, 0.02);
        p.set_target_at_time(0.0, 0.03, 0.01);
        for i in 0..100u32 {
            p.fill(&mut out, f64::from(i) * BLOCK as f64 / 48000.0, 1.0 / 48000.0);
        }
    });
    let _ = SampleTime(0);
}
