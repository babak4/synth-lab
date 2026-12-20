//! Patch contract (plan R0.2, LOCKED; ports `src/core/contracts/patch.ts`).
//!
//! A patch serialises to the same JSON as the JS app:
//! `{"schemaVersion":1,"name":"Init","params":{"filter-cutoff":180,…}}`. Missing params mean the
//! registry default, so older and partial patches (every factory preset) still load; unknown keys
//! are ignored, as the zod schema strips them.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::params::registry::{kind_name, unknown_option};
use crate::params::{ParamError, ParamId, ParamKind, ParamValue, PatchParams};

pub const PATCH_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub schema_version: u32,
    pub name: String,
    pub params: PatchParams,
}

impl Default for Patch {
    fn default() -> Self {
        Patch::new("Init")
    }
}

impl Patch {
    /// A patch with every parameter at its default.
    pub fn new(name: impl Into<String>) -> Self {
        Patch { schema_version: PATCH_SCHEMA_VERSION, name: name.into(), params: PatchParams::default() }
    }

    /// Checks what serde cannot: the schema version and the name's length.
    /// Parameter values were already checked when the params were deserialised or set.
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version("schemaVersion", self.schema_version, PATCH_SCHEMA_VERSION)?;
        check_len("name", &self.name, 1, 64)
    }

    /// Parses and validates a patch from JSON, as `parsePatch` does.
    pub fn from_json(json: &str) -> Result<Patch, ContractError> {
        let patch: Patch = serde_json::from_str(json)?;
        patch.validate()?;
        Ok(patch)
    }
}

/// A named patch plus teaching metadata. Used for factory presets and user presets (T2.5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Help entry id (section or control) that this preset demonstrates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teaches: Option<String>,
    /// MIDI note that shows the preset off in its natural register (a bass is auditioned low, a lead high).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audition_pitch: Option<u8>,
    pub patch: Patch,
}

impl Preset {
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version("schemaVersion", self.schema_version, PATCH_SCHEMA_VERSION)?;
        check_len("id", &self.id, 1, 64)?;
        check_len("name", &self.name, 1, 64)?;
        if let Some(d) = &self.description {
            check_len("description", d, 0, 500)?;
        }
        if let Some(t) = &self.teaches {
            check_len("teaches", t, 1, usize::MAX)?;
        }
        if let Some(p) = self.audition_pitch {
            check_max("auditionPitch", f64::from(p), 127.0)?;
        }
        self.patch.validate().map_err(|e| e.within("patch"))
    }
}

/// Why a patch, preset or project was refused. The message names the path, like the zod errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContractError {
    #[error("{0}")]
    Json(String),
    #[error("{path}: {message}")]
    Invalid { path: String, message: String },
}

impl ContractError {
    pub fn invalid(path: impl Into<String>, message: impl Into<String>) -> Self {
        ContractError::Invalid { path: path.into(), message: message.into() }
    }

    /// Prefixes the path with the field that contains it (`name` becomes `patch.name`).
    #[must_use]
    pub fn within(self, parent: &str) -> Self {
        match self {
            ContractError::Invalid { path, message } => {
                ContractError::Invalid { path: format!("{parent}.{path}"), message }
            }
            json @ ContractError::Json(_) => json,
        }
    }
}

impl From<serde_json::Error> for ContractError {
    fn from(e: serde_json::Error) -> Self {
        ContractError::Json(e.to_string())
    }
}

pub(crate) fn check_version(path: &str, found: u32, expected: u32) -> Result<(), ContractError> {
    if found == expected {
        Ok(())
    } else {
        Err(ContractError::invalid(path, format!("expected {expected}, found {found}")))
    }
}

/// Length in UTF-16 code units, as JavaScript counts it, so limits agree with the JS app.
pub(crate) fn check_len(path: &str, s: &str, min: usize, max: usize) -> Result<(), ContractError> {
    let len = s.encode_utf16().count();
    if len < min {
        Err(ContractError::invalid(path, format!("must be at least {min} characters")))
    } else if len > max {
        Err(ContractError::invalid(path, format!("must be at most {max} characters")))
    } else {
        Ok(())
    }
}

pub(crate) fn check_max(path: &str, value: f64, max: f64) -> Result<(), ContractError> {
    if value > max { Err(ContractError::invalid(path, format!("must be at most {max}"))) } else { Ok(()) }
}

// ─── PatchParams serde: a JSON object keyed by registry id ──────────────────────────────

impl Serialize for PatchParams {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(ParamId::PATCH.len()))?;
        for &id in ParamId::PATCH {
            match self.get(id).expect("patch ids have values") {
                ParamValue::Number(n) => map.serialize_entry(id.id(), &n)?,
                ParamValue::Enum(v) => map.serialize_entry(id.id(), v)?,
                ParamValue::Bool(b) => map.serialize_entry(id.id(), &b)?,
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for PatchParams {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, serde_json::Value>::deserialize(d)?;
        let mut params = PatchParams::default();
        for (key, json) in &raw {
            // Unknown and global keys are dropped, as zod strips keys its object schema does not name.
            let Some(id) = ParamId::from_id(key).filter(|id| id.is_patch()) else { continue };
            let value = value_from_json(id, json).map_err(D::Error::custom)?;
            params.set(id, value).map_err(D::Error::custom)?;
        }
        Ok(params)
    }
}

/// Reads one JSON value as the parameter's type. Enum values resolve to the registry's own strings.
pub fn value_from_json(id: ParamId, json: &serde_json::Value) -> Result<ParamValue, ParamError> {
    let kind = id.def().kind;
    let wrong = || ParamError::WrongType { id, expected: kind_name(kind) };
    match kind {
        ParamKind::Continuous(_) => json.as_f64().map(ParamValue::Number).ok_or_else(wrong),
        ParamKind::Bool { .. } => json.as_bool().map(ParamValue::Bool).ok_or_else(wrong),
        ParamKind::Enum { .. } => {
            let s = json.as_str().ok_or_else(wrong)?;
            id.def().option(s).map(|o| ParamValue::Enum(o.value)).ok_or_else(|| unknown_option(id, s))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{FilterType, Waveform};

    #[test]
    fn missing_params_take_registry_defaults() {
        let p =
            Patch::from_json(r#"{"schemaVersion":1,"name":"Bass","params":{"filter-cutoff":180}}"#).unwrap();
        assert_eq!(p.params.filter_cutoff, 180.0);
        assert_eq!(p.params.osc_a_waveform, Waveform::Sawtooth);
        assert_eq!(p.params.amp_env_sustain, 0.8);
    }

    #[test]
    fn refuses_values_the_zod_schema_refuses() {
        let parse = |params: &str| {
            Patch::from_json(&format!(r#"{{"schemaVersion":1,"name":"X","params":{params}}}"#))
                .unwrap_err()
                .to_string()
        };
        assert!(parse(r#"{"filter-cutoff":5}"#).contains("filter-cutoff: must be at least 20"));
        assert!(parse(r#"{"filter-cutoff":"loud"}"#).contains("expected a number"));
        assert!(parse(r#"{"filter-type":"comb"}"#).contains("\"comb\" is not one of lowpass"));
        assert!(parse(r#"{"lfo-sync":1}"#).contains("true or false"));
        let err = Patch::from_json(r#"{"schemaVersion":2,"name":"X","params":{}}"#).unwrap_err();
        assert_eq!(err, ContractError::invalid("schemaVersion", "expected 1, found 2"));
        assert!(Patch::from_json(r#"{"schemaVersion":1,"name":"","params":{}}"#).is_err());
    }

    #[test]
    fn ignores_unknown_and_global_keys() {
        let p =
            Patch::from_json(r#"{"schemaVersion":1,"name":"X","params":{"wobble":1,"master-volume":-3}}"#)
                .unwrap();
        assert_eq!(p.params, PatchParams::default());
    }

    #[test]
    fn serialises_every_param_by_registry_id() {
        let mut p = Patch::new("Init");
        p.params.filter_type = FilterType::Bandpass;
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["params"]["filter-type"], "bandpass");
        assert_eq!(json["params"].as_object().unwrap().len(), ParamId::PATCH.len());
        assert_eq!(serde_json::from_value::<Patch>(json).unwrap(), p);
    }

    #[test]
    fn set_validates_and_diff_lists_changes() {
        let mut a = PatchParams::default();
        assert_eq!(
            a.set(ParamId::MasterVolume, ParamValue::Number(-6.0)),
            Err(ParamError::NotInPatch(ParamId::MasterVolume))
        );
        assert!(a.set(ParamId::FilterCutoff, ParamValue::Number(1e6)).is_err());
        assert!(a.set(ParamId::FilterCutoff, ParamValue::Bool(true)).is_err());
        let mut b = a;
        b.set(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
        b.set(ParamId::OscAWaveform, ParamValue::Enum("square")).unwrap();
        assert_eq!(
            a.diff(&b),
            vec![
                (ParamId::OscAWaveform, ParamValue::Enum("square")),
                (ParamId::FilterCutoff, ParamValue::Number(500.0))
            ]
        );
    }
}
