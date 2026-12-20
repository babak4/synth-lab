//! A project saved by the JS app loads, validates and re-saves equivalently (plan R0.3 acceptance).
//! `fixtures/js-project.synthlab.json` is written by the JS app's `serialiseProject`, through
//! `desktop/scripts/dump-ts-fixtures.ts`.

use serde_json::{Value, json};
use synth_core::contracts::{Project, Ticks, TimeSignature};
use synth_core::params::WaveformOrOff;

fn saved_file() -> Value {
    serde_json::from_str(include_str!("fixtures/js-project.synthlab.json")).expect("fixture is JSON")
}

/// Compares numbers by value, so the JS `96` equals the Rust `96.0`.
fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect()),
        other => other.clone(),
    }
}

#[test]
fn a_js_project_loads_and_validates() {
    let file = saved_file();
    assert_eq!(file["format"], "synth-lab-project");
    let project = Project::from_value(file["project"].clone()).unwrap();
    assert_eq!(project.name, "Fixture song");
    assert_eq!(project.time_signature, TimeSignature::THREE_FOUR);
    assert_eq!(project.tracks.len(), 2);
    assert_eq!(project.tracks[0].notes[1].start, Ticks(480));
    assert_eq!(project.tracks[0].patch.params.osc_b_waveform, WaveformOrOff::Pulse);
    assert_eq!(project.tracks[0].patch.params.filter_cutoff, 1234.5);
    assert!(project.tracks[1].mute);
    assert_eq!(project.tracks[1].volume_db, -6.5);
}

#[test]
fn a_js_project_re_saves_equivalently() {
    let file = saved_file();
    let project = Project::from_value(file["project"].clone()).unwrap();
    let saved = serde_json::to_value(&project).unwrap();
    assert_eq!(normalise(&saved), normalise(&file["project"]));
    assert_eq!(Project::from_value(saved).unwrap(), project);
}

#[test]
fn an_invalid_project_is_refused_with_its_path() {
    let mut file = saved_file();
    file["project"]["tracks"][1]["notes"][0]["velocity"] = json!(0);
    let err = Project::from_value(file["project"].clone()).unwrap_err();
    assert_eq!(err.to_string(), "tracks.1.notes.0.velocity: must be between 1 and 127");

    let mut file = saved_file();
    file["project"]["tracks"][0]["patch"]["params"]["filter-cutoff"] = json!(99999);
    let err = Project::from_value(file["project"].clone()).unwrap_err();
    assert!(err.to_string().contains("filter-cutoff: must be at most 20000"), "{err}");
}
