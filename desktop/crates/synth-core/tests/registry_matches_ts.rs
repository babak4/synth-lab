//! The Rust registry must match the TypeScript one exactly (plan R0.2 acceptance): same ids in the
//! same order, same ranges, defaults, scales, units, steps, labels, help ids and sections.
//! `fixtures/ts-registry.json` is written by `desktop/scripts/dump-ts-fixtures.ts`.

use serde_json::{Map, Value, json};
use synth_core::params::{ParamDef, ParamKind, REGISTRY, SECTIONS};

fn ts_registry() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-registry.json")).expect("fixture is JSON")
}

/// A Rust definition in the shape `JSON.stringify` gives a TypeScript one.
fn as_ts_json(d: &ParamDef) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(d.id));
    m.insert("section".into(), json!(d.section.id()));
    m.insert("label".into(), json!(d.label));
    if let Some(s) = d.short_label {
        m.insert("shortLabel".into(), json!(s));
    }
    m.insert("helpId".into(), json!(d.help_id));
    m.insert("scope".into(), json!(d.scope.id()));
    m.insert("stage".into(), json!(d.stage.id()));
    m.insert("smoothingMs".into(), json!(d.smoothing_ms));
    match d.kind {
        ParamKind::Continuous(c) => {
            m.insert("type".into(), json!("continuous"));
            m.insert("min".into(), json!(c.min));
            m.insert("max".into(), json!(c.max));
            m.insert("default".into(), json!(c.default));
            m.insert("scale".into(), json!(c.scale.id()));
            m.insert("unit".into(), json!(c.unit.id()));
            m.insert("step".into(), json!(c.step));
        }
        ParamKind::Enum { options, default } => {
            m.insert("type".into(), json!("enum"));
            let opts: Vec<Value> =
                options.iter().map(|o| json!({ "value": o.value, "label": o.label })).collect();
            m.insert("options".into(), Value::Array(opts));
            m.insert("default".into(), json!(default));
        }
        ParamKind::Bool { default } => {
            m.insert("type".into(), json!("bool"));
            m.insert("default".into(), json!(default));
        }
    }
    Value::Object(m)
}

/// Compares numbers by value, so the TS `8000` equals the Rust `8000.0`.
fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect()),
        other => other.clone(),
    }
}

#[test]
fn every_parameter_matches_the_typescript_registry() {
    let ts = ts_registry();
    let ts_params = ts["params"].as_array().unwrap();
    let ts_ids: Vec<&str> = ts_params.iter().map(|p| p["id"].as_str().unwrap()).collect();
    let rust_ids: Vec<&str> = REGISTRY.iter().map(|d| d.id).collect();
    assert_eq!(rust_ids, ts_ids, "ids or their order differ");

    for (rust, ts) in REGISTRY.iter().zip(ts_params) {
        assert_eq!(normalise(&as_ts_json(rust)), normalise(ts), "definition of {} differs", rust.id);
    }
}

#[test]
fn sections_match_the_typescript_registry() {
    let ts = ts_registry();
    let rust: Vec<Value> = SECTIONS
        .iter()
        .map(|s| json!({ "id": s.id.id(), "title": s.title, "helpId": s.help_id, "order": s.order }))
        .collect();
    assert_eq!(normalise(&Value::Array(rust)), normalise(&ts["sections"]));
}

#[test]
fn enum_defaults_are_options_and_continuous_defaults_are_in_range() {
    for d in REGISTRY {
        match d.kind {
            ParamKind::Continuous(c) => assert!(c.min <= c.default && c.default <= c.max, "{}", d.id),
            ParamKind::Enum { default, .. } => assert!(d.option(default).is_some(), "{}", d.id),
            ParamKind::Bool { .. } => {}
        }
    }
}
