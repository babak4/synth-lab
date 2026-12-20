//! Every factory preset loads and re-serialises to equivalent JSON (plan R0.2 acceptance).
//! The presets are read from the JS app's own file, which both apps share.

use serde_json::Value;
use synth_core::contracts::Preset;
use synth_core::params::{ParamId, PatchParams};

const FACTORY_PRESETS: &str = include_str!("../../../../src/presets/factory-presets.json");

fn presets() -> Vec<Value> {
    serde_json::from_str(FACTORY_PRESETS).expect("factory presets are JSON")
}

#[test]
fn every_factory_preset_loads_and_validates() {
    let raw = presets();
    assert!(raw.len() >= 8, "expected the factory set, found {}", raw.len());
    for p in raw {
        let preset: Preset = serde_json::from_value(p.clone()).unwrap_or_else(|e| panic!("{}: {e}", p["id"]));
        preset.validate().unwrap_or_else(|e| panic!("{}: {e}", preset.id));
    }
}

#[test]
fn re_serialising_keeps_every_value_and_fills_defaults() {
    let defaults = serde_json::to_value(PatchParams::default()).unwrap();
    for raw in presets() {
        let preset: Preset = serde_json::from_value(raw.clone()).unwrap();
        let saved = serde_json::to_value(&preset).unwrap();

        // Everything but the params is identical.
        for key in ["schemaVersion", "id", "name", "description", "teaches", "auditionPitch"] {
            assert_eq!(saved.get(key), raw.get(key), "{}: {key}", preset.id);
        }
        assert_eq!(saved["patch"]["name"], raw["patch"]["name"]);

        // Every param is written; those the file gave keep their value, the rest are the defaults.
        let params = saved["patch"]["params"].as_object().unwrap();
        assert_eq!(params.len(), ParamId::PATCH.len());
        for (key, value) in params {
            let expected = raw["patch"]["params"].get(key).unwrap_or(&defaults[key]);
            assert_eq!(value.as_f64(), expected.as_f64(), "{}: {key}", preset.id);
            if !value.is_number() {
                assert_eq!(value, expected, "{}: {key}", preset.id);
            }
        }

        // And it loads back to the same preset.
        assert_eq!(serde_json::from_value::<Preset>(saved).unwrap(), preset);
    }
}
