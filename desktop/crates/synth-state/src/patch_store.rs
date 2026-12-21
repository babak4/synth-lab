//! Patch store (ports `src/state/patch-store.ts`, plan T1.7): the editable patch the synth panel
//! binds to. The UI edits this store; [`EngineBinding`] keeps an engine in step with it. Neither
//! side knows about the other.
//!
//! With projects (T5.1) this is "the selected track's patch"; [`PatchProjectBinding`] does that, and
//! the engine binding stays the same.
//!
//! [`PatchProjectBinding`]: crate::PatchProjectBinding

use synth_core::contracts::{Patch, SynthEngine};
use synth_core::params::{ParamError, ParamId, ParamValue};

#[derive(Debug, Clone, Default)]
pub struct PatchStore {
    patch: Patch,
    revision: u64,
}

impl PatchStore {
    pub fn new(initial: Patch) -> Self {
        PatchStore { patch: initial, revision: 0 }
    }

    pub fn patch(&self) -> &Patch {
        &self.patch
    }

    /// Changes whenever the patch does.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Sets one parameter. `Ok(false)` when the value was already set (a no-op write changes
    /// nothing); global parameters and out-of-range values are refused.
    pub fn set_param(&mut self, id: ParamId, value: ParamValue) -> Result<bool, ParamError> {
        if self.patch.params.get(id) == Some(value) {
            return Ok(false);
        }
        self.patch.params.set(id, value)?;
        self.bump();
        Ok(true)
    }

    /// Replaces the whole patch (preset load, "Set it up", undo) with a copy of `patch`.
    pub fn load_patch(&mut self, patch: &Patch) {
        self.replace(patch.clone());
    }

    /// Replaces the whole patch. Returns false (and changes nothing) when it is the same patch.
    pub fn replace(&mut self, patch: Patch) -> bool {
        if patch == self.patch {
            return false;
        }
        self.patch = patch;
        self.bump();
        true
    }

    /// Back to the Init patch.
    pub fn reset(&mut self) {
        self.replace(Patch::default());
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// More changed parameters than this in one update is treated as a whole-patch load.
pub const BULK: usize = 6;

/// Pushes patch-store changes into an engine (the TS `bindEngineToPatch`). [`EngineBinding::bind`]
/// brings the engine in line at once; each [`EngineBinding::sync`] then sends only what changed:
/// a few parameters through `set_param` (smoothed), a bigger change as one `load_patch`. Dropping
/// the binding unbinds.
#[derive(Debug, Clone)]
pub struct EngineBinding {
    pushed: Patch,
    seen_revision: u64,
}

impl EngineBinding {
    pub fn bind(store: &PatchStore, engine: &mut dyn SynthEngine) -> Self {
        engine.load_patch(store.patch());
        EngineBinding { pushed: store.patch().clone(), seen_revision: store.revision() }
    }

    /// Sends the changes since the last sync. Returns how many parameters changed.
    pub fn sync(&mut self, store: &PatchStore, engine: &mut dyn SynthEngine) -> usize {
        if store.revision() == self.seen_revision {
            return 0;
        }
        self.seen_revision = store.revision();
        let next = store.patch();
        let changed = self.pushed.params.diff(&next.params);
        if changed.len() > BULK {
            engine.load_patch(next);
        } else {
            for &(id, value) in &changed {
                // Values in the store have already passed `PatchParams::set`, so the engine accepts them.
                let _ = engine.set_param(id, value, None);
            }
        }
        self.pushed.clone_from(next);
        changed.len()
    }
}

#[cfg(test)]
mod tests {
    use synth_core::mock::{MockCall, MockEngine};
    use synth_core::params::{ParamId, ParamValue};

    use super::*;

    fn patch(name: &str, values: &[(ParamId, ParamValue)]) -> Patch {
        let mut p = Patch::new(name);
        for &(id, v) in values {
            p.params.set(id, v).unwrap();
        }
        p
    }

    #[test]
    fn updates_one_param_and_ignores_no_op_writes() {
        let mut store = PatchStore::default();
        assert!(store.set_param(ParamId::FilterCutoff, ParamValue::Number(1000.0)).unwrap());
        assert_eq!(store.patch().params.filter_cutoff, 1000.0);
        let rev = store.revision();
        assert!(!store.set_param(ParamId::FilterCutoff, ParamValue::Number(1000.0)).unwrap());
        assert_eq!(store.revision(), rev);
        assert!(store.set_param(ParamId::FilterCutoff, ParamValue::Number(1.0)).is_err());
        assert!(store.set_param(ParamId::MasterVolume, ParamValue::Number(-6.0)).is_err());
    }

    #[test]
    fn load_patch_copies_so_later_edits_to_the_source_do_not_leak_in() {
        let mut store = PatchStore::default();
        let mut p = patch("X", &[(ParamId::FilterCutoff, ParamValue::Number(300.0))]);
        store.load_patch(&p);
        p.params.filter_cutoff = 1.0;
        assert_eq!(store.patch().params.filter_cutoff, 300.0);
    }

    #[test]
    fn syncs_the_engine_on_bind_then_forwards_single_edits_as_set_param() {
        let mut store =
            PatchStore::new(patch("Start", &[(ParamId::FilterCutoff, ParamValue::Number(400.0))]));
        let mut engine = MockEngine::default();
        let mut binding = EngineBinding::bind(&store, &mut engine);
        assert_eq!(engine.patch().params.filter_cutoff, 400.0);
        engine.calls.clear();

        store.set_param(ParamId::LfoDepth, ParamValue::Number(0.5)).unwrap();
        binding.sync(&store, &mut engine);
        assert_eq!(
            engine.calls,
            [MockCall::SetParam { id: ParamId::LfoDepth, value: ParamValue::Number(0.5), at: None }]
        );
        // Unbound: later edits no longer reach the engine.
        drop(binding);
        store.set_param(ParamId::LfoDepth, ParamValue::Number(0.9)).unwrap();
        assert_eq!(engine.patch().params.lfo_depth, 0.5);
    }

    #[test]
    fn forwards_a_preset_sized_change_as_one_load_patch() {
        let mut store = PatchStore::default();
        let mut engine = MockEngine::default();
        let mut binding = EngineBinding::bind(&store, &mut engine);
        engine.calls.clear();
        store.load_patch(&patch(
            "Pad",
            &[
                (ParamId::AmpEnvAttack, ParamValue::Number(1.0)),
                (ParamId::AmpEnvRelease, ParamValue::Number(2.0)),
                (ParamId::FilterCutoff, ParamValue::Number(900.0)),
                (ParamId::OscAWaveform, ParamValue::Enum("triangle")),
                (ParamId::OscBWaveform, ParamValue::Enum("sawtooth")),
                (ParamId::MixOscB, ParamValue::Number(0.7)),
                (ParamId::ReverbOn, ParamValue::Bool(true)),
                (ParamId::ReverbMix, ParamValue::Number(0.4)),
            ],
        ));
        binding.sync(&store, &mut engine);
        assert_eq!(engine.calls, [MockCall::LoadPatch { name: "Pad".into() }]);
        assert_eq!(engine.patch().name, "Pad");
        // Nothing new: nothing sent.
        assert_eq!(binding.sync(&store, &mut engine), 0);
        assert_eq!(engine.calls.len(), 1);
    }
}
