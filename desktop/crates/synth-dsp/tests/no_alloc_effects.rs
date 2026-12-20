//! Real-time safety for the effects (plan 6.3): chains, delay, distortion, the shared reverb hub
//! and its convolvers render without touching the heap. Detaching a send (which starts the
//! convolver's release countdown) is allowed on the audio thread too.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use synth_core::params::{ParamId, ParamValue, PatchParams, ReverbSize};
use synth_dsp::effects::{EffectsChain, ReverbHub};
use synth_dsp::process::BLOCK;

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn effects_render_without_allocating() {
    let sr = 48000.0;
    let mut hub = ReverbHub::new(sr);
    let params = |size| PatchParams {
        dist_on: true,
        delay_on: true,
        delay_pingpong: true,
        reverb_on: true,
        reverb_size: size,
        ..PatchParams::default()
    };
    let mut chains: Vec<EffectsChain> = [ReverbSize::Short, ReverbSize::Room, ReverbSize::Hall]
        .map(|z| EffectsChain::new(sr, &params(z), &mut hub))
        .into();
    let mut l = [0.0f32; BLOCK];
    let mut r = [0.0f32; BLOCK];
    let (mut ml, mut mr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    assert_no_alloc(|| {
        for b in 0..400 {
            ml.fill(0.0);
            mr.fill(0.0);
            for (k, c) in chains.iter_mut().enumerate() {
                for (i, (x, y)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                    *x = (((b * BLOCK + i) * (k + 3)) % 97) as f32 / 97.0 - 0.5;
                    *y = *x;
                }
                if b == 100 {
                    // Parameter moves on the audio thread.
                    c.set_track_gain(0.5, false);
                    c.set_tempo(100.0);
                }
                c.process(&mut l, &mut r, &mut hub);
                ml.iter_mut().zip(&l).for_each(|(m, v)| *m += v);
                mr.iter_mut().zip(&r).for_each(|(m, v)| *m += v);
            }
            hub.process_stereo(&mut ml, &mut mr);
        }
    });
    // Off on the UI side; the detach (250 ms later) and release (tail) happen inside rendering.
    for c in &mut chains {
        assert!(c.set_param(ParamId::ReverbOn, ParamValue::Bool(false), &mut hub, false));
    }
    assert_no_alloc(|| {
        for _ in 0..2000 {
            for c in &mut chains {
                c.process(&mut l, &mut r, &mut hub);
            }
            hub.process_stereo(&mut ml, &mut mr);
        }
    });
    assert_eq!(hub.active_convolvers(), 0);
    while hub.take_released().is_some() {}
}
