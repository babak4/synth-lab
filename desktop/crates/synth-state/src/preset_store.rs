//! Presets (ports `src/state/preset-store.ts` and the preset half of `storage.ts`, plan T2.5b): the
//! factory list plus the user's own. Selecting one loads it into the patch store (and so the engine).
//! Import and export are JSON, validated on the way in.
//!
//! The JS app kept user presets in `IndexedDB`; here each one is a file, `<id>.json`, in a directory
//! the app passes in. The factory presets are the JS app's own file, built in.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use synth_core::contracts::{AppEvent, PATCH_SCHEMA_VERSION, Preset, new_id};
use synth_core::params::PatchParams;

use crate::{Message, PatchStore, truncate_utf16, write_atomic};

const FACTORY_PRESETS_JSON: &str = include_str!("../../../../src/presets/factory-presets.json");

/// Longest preset name, in UTF-16 code units.
pub const PRESET_NAME_MAX: usize = 64;

/// The built-in presets, in menu order.
pub fn factory_presets() -> Vec<Preset> {
    serde_json::from_str(FACTORY_PRESETS_JSON).expect("factory presets are valid (tested in synth-core)")
}

#[derive(Debug, Clone)]
pub struct PresetStore {
    dir: PathBuf,
    factory: Vec<Preset>,
    user: Vec<Preset>,
    current_id: Option<String>,
    ready: bool,
    message: Option<Message>,
    events: Vec<AppEvent>,
    revision: u64,
}

impl PresetStore {
    /// The factory presets, with user presets kept in `dir` (created on the first save). Call
    /// [`PresetStore::init`] to read the saved ones.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_factory(dir, factory_presets())
    }

    pub fn with_factory(dir: impl Into<PathBuf>, factory: Vec<Preset>) -> Self {
        let current_id = factory.iter().find(|p| p.id == "init").map(|p| p.id.clone());
        PresetStore {
            dir: dir.into(),
            factory,
            user: Vec::new(),
            current_id,
            ready: false,
            message: None,
            events: Vec::new(),
            revision: 0,
        }
    }

    pub fn factory(&self) -> &[Preset] {
        &self.factory
    }

    /// The user's presets, sorted by name.
    pub fn user(&self) -> &[Preset] {
        &self.user
    }

    /// The preset most recently loaded or saved; the "edited" marker compares against it.
    pub fn current_id(&self) -> Option<&str> {
        self.current_id.as_deref()
    }

    /// True once `init` has run (whether or not the saved presets could be read).
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// The last outcome worth telling the user; cleared by the next selection.
    pub fn message(&self) -> Option<&Message> {
        self.message.as_ref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn find(&self, id: &str) -> Option<&Preset> {
        self.factory.iter().chain(&self.user).find(|p| p.id == id)
    }

    /// Reads the saved presets. A corrupt file is skipped; an unreadable directory leaves the
    /// factory presets working and says so.
    pub fn init(&mut self) {
        match read_user_presets(&self.dir) {
            Ok(mut loaded) => {
                sort_by_name(&mut loaded);
                self.user = loaded;
            }
            Err(_) => self.message = Some(Message::error("Your saved presets could not be loaded.")),
        }
        self.ready = true;
        self.bump();
    }

    /// Loads a preset into the patch store. False (and nothing changes) for an unknown id.
    pub fn select(&mut self, id: &str, patch: &mut PatchStore) -> bool {
        let Some(p) = self.find(id) else { return false };
        patch.load_patch(&p.patch);
        self.events.push(AppEvent::PatchLoad { track_id: None });
        self.current_id = Some(id.to_owned());
        self.message = None;
        self.bump();
        true
    }

    /// Re-loads the current preset, discarding edits ("safe to experiment").
    pub fn restore(&mut self, patch: &mut PatchStore) {
        if let Some(id) = self.current_id.clone() {
            self.select(&id, patch);
        }
    }

    /// Saves the current patch as a new user preset with a free name, and makes it current.
    pub fn save_as(&mut self, name: &str, patch: &mut PatchStore) -> Option<Preset> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return self.fail("Give the preset a name.");
        }
        let name = self.unique_name(&truncate_utf16(trimmed, PRESET_NAME_MAX));
        let mut saved = patch.patch().clone();
        saved.name.clone_from(&name);
        let preset = Preset {
            schema_version: PATCH_SCHEMA_VERSION,
            id: format!("user_{}", new_id("p")),
            name: name.clone(),
            description: None,
            teaches: None,
            audition_pitch: None,
            patch: saved,
        };
        if self.persist(&preset).is_err() {
            return self.fail(
                "Could not save: the presets folder cannot be written. You can still export the preset as a file.",
            );
        }
        self.add_user(preset.clone());
        self.current_id = Some(preset.id.clone());
        patch.load_patch(&preset.patch); // the edited patch now carries the saved name
        self.message = Some(Message::info(format!("Saved \u{201c}{name}\u{201d}.")));
        self.bump();
        Some(preset)
    }

    /// Deletes a user preset. Factory presets cannot be deleted.
    pub fn remove(&mut self, id: &str) {
        if !self.user.iter().any(|p| p.id == id) {
            return;
        }
        match std::fs::remove_file(self.path_of(id)) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => {
                self.fail::<()>("Could not delete: the presets folder cannot be written.");
                return;
            }
        }
        self.user.retain(|p| p.id != id);
        if self.current_id.as_deref() == Some(id) {
            self.current_id = None;
        }
        self.message = Some(Message::info("Deleted."));
        self.bump();
    }

    /// Renames a user preset (factory presets cannot be renamed) to a free name, and keeps its id.
    /// When it is the current preset, the patch store's patch takes the new name too, edits kept.
    /// False (with a message for a bad name or an unwritable folder) when nothing changed.
    pub fn rename(&mut self, id: &str, name: &str, patch: &mut PatchStore) -> bool {
        let Some(index) = self.user.iter().position(|p| p.id == id) else { return false };
        let trimmed = truncate_utf16(name.trim(), PRESET_NAME_MAX);
        if trimmed.is_empty() {
            self.fail::<()>("Give the preset a name.");
            return false;
        }
        if self.user[index].name == trimmed {
            return false;
        }
        let name = self.unique_name(&trimmed);
        let mut renamed = self.user[index].clone();
        renamed.name.clone_from(&name);
        renamed.patch.name.clone_from(&name);
        if self.persist(&renamed).is_err() {
            self.fail::<()>("Could not rename: the presets folder cannot be written.");
            return false;
        }
        self.user.remove(index);
        self.add_user(renamed);
        if self.current_id.as_deref() == Some(id) {
            let mut current = patch.patch().clone();
            current.name.clone_from(&name);
            patch.replace(current);
        }
        self.message = Some(Message::info(format!("Renamed to \u{201c}{name}\u{201d}.")));
        self.bump();
        true
    }

    /// A preset as pretty-printed JSON, for Export.
    pub fn export_json(&self, id: &str) -> Option<String> {
        self.find(id).map(|p| serde_json::to_string_pretty(p).expect("presets serialise"))
    }

    /// Imports a preset from JSON under a fresh id and a free name, so an import never overwrites
    /// anything, and selects it. Garbage is refused with a message and changes nothing.
    pub fn import_json(&mut self, text: &str, patch: &mut PatchStore) -> Option<Preset> {
        let Ok(raw) = serde_json::from_str::<serde_json::Value>(text) else {
            return self.fail("That file is not valid JSON, so nothing was imported.");
        };
        let parsed = serde_json::from_value::<Preset>(raw)
            .map_err(|e| e.to_string())
            .and_then(|p| p.validate().map(|()| p).map_err(|e| e.to_string()));
        let mut preset = match parsed {
            Ok(p) => p,
            Err(e) => {
                return self.fail(&format!("That is not a Synth Lab preset ({e}). Nothing was imported."));
            }
        };
        let name = self.unique_name(&preset.name);
        preset.id = format!("user_{}", new_id("p"));
        preset.name.clone_from(&name);
        preset.patch.name.clone_from(&name);
        if self.persist(&preset).is_err() {
            return self.fail("Could not save the imported preset: the presets folder cannot be written.");
        }
        self.add_user(preset.clone());
        self.select(&preset.id, patch);
        self.message = Some(Message::info(format!("Imported \u{201c}{name}\u{201d}.")));
        Some(preset)
    }

    /// True when `params` differ from the current preset (or no preset is current).
    pub fn is_edited(&self, params: &PatchParams) -> bool {
        self.current_id.as_deref().and_then(|id| self.find(id)).is_none_or(|p| p.patch.params != *params)
    }

    /// `AppEvent::PatchLoad` for every selection since the last call, for the caller to emit.
    pub fn take_events(&mut self) -> Vec<AppEvent> {
        std::mem::take(&mut self.events)
    }

    /// A free name: "Name", then "Name (2)", "Name (3)" and so on.
    fn unique_name(&self, name: &str) -> String {
        let taken = |n: &str| self.factory.iter().chain(&self.user).any(|p| p.name == n);
        if !taken(name) {
            return name.to_owned();
        }
        // At most every preset's name is taken, so this always finds one.
        (2..=self.factory.len() + self.user.len() + 2)
            .map(|n| format!("{name} ({n})"))
            .find(|n| !taken(n))
            .expect("some number is free")
    }

    fn add_user(&mut self, preset: Preset) {
        self.user.push(preset);
        sort_by_name(&mut self.user);
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn persist(&self, preset: &Preset) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(preset).expect("presets serialise");
        write_atomic(&self.path_of(&preset.id), json.as_bytes())
    }

    fn fail<T>(&mut self, text: &str) -> Option<T> {
        self.message = Some(Message::error(text));
        self.bump();
        None
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Every valid `<id>.json` in `dir`. A missing directory is an empty list (nothing saved yet).
fn read_user_presets(dir: &Path) -> std::io::Result<Vec<Preset>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(preset) = serde_json::from_str::<Preset>(&text) else { continue };
        // A corrupt or renamed file is skipped, not fatal.
        let stem_matches = path.file_stem().is_some_and(|s| s == preset.id.as_str());
        if stem_matches && preset.validate().is_ok() {
            out.push(preset);
        }
    }
    Ok(out)
}

fn sort_by_name(presets: &mut [Preset]) {
    presets
        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::Patch;
    use synth_core::params::{ParamId, ParamValue};

    use super::*;
    use crate::MessageKind;
    use crate::test_util::TempDir;

    fn setup() -> (PresetStore, PatchStore, TempDir) {
        let dir = TempDir::new("presets");
        (PresetStore::new(dir.path().join("presets")), PatchStore::default(), dir)
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map_or_default(|rd| rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect());
        names.sort();
        names
    }

    // Selecting presets.

    #[test]
    fn starts_on_init_matching_the_patch_store() {
        let (store, patch, _d) = setup();
        assert_eq!(store.current_id(), Some("init"));
        assert!(!store.is_edited(&patch.patch().params));
    }

    #[test]
    fn loads_a_factory_preset_into_the_patch_store() {
        let (mut store, mut patch, _d) = setup();
        assert!(store.select("plucked-bass", &mut patch));
        assert_eq!(patch.patch().params.filter_cutoff, 180.0);
        assert_eq!(patch.patch().name, "Plucked Bass");
        assert_eq!(store.current_id(), Some("plucked-bass"));
        assert!(!store.is_edited(&patch.patch().params));
    }

    #[test]
    fn ignores_an_unknown_id() {
        let (mut store, mut patch, _d) = setup();
        assert!(!store.select("nope", &mut patch));
        assert_eq!(store.current_id(), Some("init"));
    }

    #[test]
    fn flags_edits_and_restore_puts_the_preset_back_exactly() {
        let (mut store, mut patch, _d) = setup();
        store.select("warm-pad", &mut patch);
        patch.set_param(ParamId::FilterCutoff, ParamValue::Number(123.0)).unwrap();
        assert!(store.is_edited(&patch.patch().params));
        store.restore(&mut patch);
        assert_eq!(patch.patch().params.filter_cutoff, 1400.0);
        assert!(!store.is_edited(&patch.patch().params));
    }

    #[test]
    fn a_patch_that_matches_no_preset_counts_as_edited() {
        let (mut store, patch, _d) = setup();
        store.current_id = None;
        assert!(store.is_edited(&patch.patch().params));
    }

    #[test]
    fn announces_the_change_as_a_bus_event() {
        let (mut store, mut patch, _d) = setup();
        store.select("organ", &mut patch);
        assert_eq!(store.take_events(), [AppEvent::PatchLoad { track_id: None }]);
        assert_eq!(store.take_events(), [] as [AppEvent; 0]);
    }

    // User presets.

    #[test]
    fn saves_the_current_patch_under_a_name_persists_it_and_makes_it_current() {
        let (mut store, mut patch, d) = setup();
        patch.set_param(ParamId::FilterCutoff, ParamValue::Number(777.0)).unwrap();
        let saved = store.save_as("  My sound  ", &mut patch).unwrap();
        assert_eq!(saved.name, "My sound");
        assert_eq!(saved.patch.params.filter_cutoff, 777.0);
        assert_eq!(store.user().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["My sound"]);
        assert_eq!(store.current_id(), Some(saved.id.as_str()));
        assert!(!store.is_edited(&patch.patch().params));
        assert_eq!(patch.patch().name, "My sound");
        assert_eq!(files(&d.path().join("presets")), [format!("{}.json", saved.id)]);
    }

    #[test]
    fn survives_a_restart_a_fresh_store_reads_the_saved_presets_back() {
        let (mut store, mut patch, d) = setup();
        patch.set_param(ParamId::LfoDepth, ParamValue::Number(0.4)).unwrap();
        let saved = store.save_as("Keeper", &mut patch).unwrap();
        let mut again = PresetStore::new(d.path().join("presets"));
        assert!(!again.ready());
        again.init();
        assert_eq!(again.user().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), [saved.id.as_str()]);
        assert_eq!(again.user()[0].patch.params.lfo_depth, 0.4);
        assert!(again.ready());
        assert_eq!(again.message(), None);
    }

    #[test]
    fn never_reuses_a_name() {
        let (mut store, mut patch, _d) = setup();
        let a = store.save_as("Init", &mut patch).unwrap();
        let b = store.save_as("Init", &mut patch).unwrap();
        assert_eq!([a.name, b.name], ["Init (2)", "Init (3)"]);
    }

    #[test]
    fn rejects_an_empty_name_without_changing_anything() {
        let (mut store, mut patch, _d) = setup();
        assert!(store.save_as("   ", &mut patch).is_none());
        assert_eq!(store.message().unwrap().kind, MessageKind::Error);
        assert_eq!(store.user(), []);
    }

    #[test]
    fn deletes_user_presets_only_and_clears_the_current_marker() {
        let (mut store, mut patch, d) = setup();
        let p = store.save_as("Temp", &mut patch).unwrap();
        store.remove("init");
        assert!(store.factory().iter().any(|f| f.id == "init"));
        store.remove(&p.id);
        assert_eq!(store.user(), []);
        assert_eq!(store.current_id(), None);
        assert_eq!(files(&d.path().join("presets")), [] as [String; 0]);
    }

    #[test]
    fn renames_a_user_preset_in_place_keeping_its_id_and_edits() {
        let (mut store, mut patch, d) = setup();
        let p = store.save_as("Temp", &mut patch).unwrap();
        patch.set_param(ParamId::FilterCutoff, ParamValue::Number(321.0)).unwrap();
        assert!(store.rename(&p.id, "  Organ ", &mut patch));
        assert_eq!(store.user()[0].id, p.id);
        assert_eq!(store.user()[0].name, "Organ (2)", "a factory preset already has that name");
        assert_eq!(patch.patch().name, "Organ (2)");
        assert_eq!(patch.patch().params.filter_cutoff, 321.0, "edits are kept");
        assert_eq!(store.message().unwrap().kind, MessageKind::Info);
        let mut again = PresetStore::new(d.path().join("presets"));
        again.init();
        assert_eq!(again.user()[0].name, "Organ (2)");
        assert_eq!(files(&d.path().join("presets")), [format!("{}.json", p.id)]);
    }

    #[test]
    fn rename_refuses_factory_presets_and_empty_names() {
        let (mut store, mut patch, _d) = setup();
        assert!(!store.rename("init", "Mine", &mut patch));
        assert_eq!(store.factory()[0].name, "Init");
        let p = store.save_as("Temp", &mut patch).unwrap();
        assert!(!store.rename(&p.id, "   ", &mut patch));
        assert_eq!(store.message().unwrap().kind, MessageKind::Error);
        assert_eq!(store.user()[0].name, "Temp");
        assert!(!store.rename(&p.id, "Temp", &mut patch), "same name is a no-op");
    }

    #[test]
    fn skips_a_corrupt_stored_file_instead_of_failing() {
        let d = TempDir::new("presets-corrupt");
        let good = Preset {
            schema_version: 1,
            id: "a".into(),
            name: "Good".into(),
            description: None,
            teaches: None,
            audition_pitch: None,
            patch: Patch::new("Good"),
        };
        std::fs::write(d.path().join("a.json"), serde_json::to_string(&good).unwrap()).unwrap();
        std::fs::write(d.path().join("b.json"), r#"{"garbage":true}"#).unwrap();
        std::fs::write(d.path().join("c.json"), "not json").unwrap();
        std::fs::write(d.path().join("other.txt"), "ignored").unwrap();
        let mut store = PresetStore::new(d.path());
        store.init();
        assert_eq!(store.user().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert_eq!(store.message(), None);
    }

    // Import and export.

    #[test]
    fn exports_json_that_imports_back_as_an_identical_new_preset() {
        let (mut store, mut patch, _d) = setup();
        store.select("supersaw-lead", &mut patch);
        let json = store.export_json("supersaw-lead").unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["name"], "Supersaw Lead");
        let imported = store.import_json(&json, &mut patch).unwrap();
        assert_ne!(imported.id, "supersaw-lead"); // a fresh id: cannot overwrite the original
        assert_eq!(imported.name, "Supersaw Lead (2)");
        assert_eq!(imported.patch.params, store.find("supersaw-lead").unwrap().patch.params);
        assert_eq!(store.current_id(), Some(imported.id.as_str()));
    }

    #[test]
    fn refuses_garbage_with_a_clear_message_and_no_state_change() {
        let (mut store, mut patch, _d) = setup();
        store.select("organ", &mut patch);
        let before = patch.patch().clone();
        let bad_range = r#"{"schemaVersion":1,"id":"x","name":"x","patch":{"schemaVersion":1,"name":"x","params":{"filter-cutoff":5}}}"#;
        for bad in ["not json {", r#"{"hello":1}"#, bad_range] {
            assert!(store.import_json(bad, &mut patch).is_none(), "{bad}");
            let m = store.message().unwrap();
            assert_eq!(m.kind, MessageKind::Error);
            assert!(m.text.to_lowercase().contains("nothing was imported"), "{}", m.text);
        }
        assert_eq!(store.user(), []);
        assert_eq!(*patch.patch(), before);
    }

    #[test]
    fn export_of_an_unknown_id_is_none() {
        let (store, _, _d) = setup();
        assert_eq!(store.export_json("nope"), None);
    }

    // When the folder is unusable.

    #[test]
    fn factory_presets_still_work_and_saving_reports_why_it_failed() {
        let d = TempDir::new("presets-broken");
        let not_a_dir = d.path().join("file");
        std::fs::write(&not_a_dir, "x").unwrap();
        let mut store = PresetStore::new(&not_a_dir);
        let mut patch = PatchStore::default();
        store.init();
        assert!(store.ready());
        assert_eq!(store.message().unwrap().kind, MessageKind::Error);
        store.select("organ", &mut patch);
        assert_eq!(patch.patch().params.osc_b_octave, 1.0);
        assert!(store.save_as("Nope", &mut patch).is_none());
        assert!(store.message().unwrap().text.contains("cannot be written"));
        assert_eq!(store.user(), []);
    }
}
