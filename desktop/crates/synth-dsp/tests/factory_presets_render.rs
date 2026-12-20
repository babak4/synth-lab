//! Smoke test: every factory preset renders through the engine (finite, audible, not blowing up).
//! The presets are read from the JS app's own file, which both apps share.

use synth_core::contracts::Preset;
use synth_dsp::engine::{NoteEvent, render_patch};
use synth_dsp::measure::{peak, rms};

const FACTORY_PRESETS: &str = include_str!("../../../../src/presets/factory-presets.json");

#[test]
fn every_factory_preset_renders_finite_audible_and_bounded() {
    let presets: Vec<Preset> = serde_json::from_str(FACTORY_PRESETS).expect("factory presets load");
    assert!(presets.len() >= 8);
    for preset in presets {
        let pitch = preset.audition_pitch.unwrap_or(60);
        let notes = [NoteEvent { pitch, start: 0.0, duration: 0.6, velocity: 100 }];
        let (l, r) = render_patch(&preset.patch.params, &notes, 1.0, 48_000.0, Some(120.0));
        assert!(l.iter().chain(&r).all(|v| v.is_finite()), "{}: non-finite output", preset.id);
        assert!(rms(&l) + rms(&r) > 1e-3, "{}: silent", preset.id);
        let p = peak(&l).max(peak(&r));
        assert!(p < 4.0, "{}: peak {p}", preset.id);
    }
}
