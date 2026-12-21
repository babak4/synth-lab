//! Preset menu tests (ports `src/ui/PresetMenu.test.tsx`, plan R5.4), through the accessibility
//! tree as in testing-library, plus the desktop-only parts: rename, import from a typed path or a
//! dropped file, and export to a file and the clipboard.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::accesskit::Role;
use egui::{DroppedFile, Key, Modifiers, OutputCommand};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::contracts::AppEvent;
use synth_core::params::{ParamId, ParamValue};
use synth_state::{PatchStore, PresetStore, factory_presets};
use synth_ui::presets::{
    EXPORT_FIELD_LABEL, IMPORT_FIELD_LABEL, NAME_FIELD_LABEL, PRESET_SELECT_LABEL, PresetMenu,
    PresetMenuOutput,
};

/// A fresh directory under the system temp dir, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = std::env::temp_dir().join(format!("synth-ui-{tag}-{}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct State {
    menu: PresetMenu,
    presets: PresetStore,
    patch: PatchStore,
    output: PresetMenuOutput,
    _dir: TempDir,
}

type H = Harness<'static, State>;

fn mount() -> H {
    let dir = TempDir::new("presets");
    let mut presets = PresetStore::new(dir.path().join("presets"));
    presets.init();
    let state = State {
        menu: PresetMenu::new(),
        presets,
        patch: PatchStore::default(),
        output: PresetMenuOutput::default(),
        _dir: dir,
    };
    let mut h = Harness::builder().with_size(egui::vec2(1280.0, 600.0)).build_ui_state(
        |ui, s: &mut State| {
            let dropped = s.menu.handle_dropped_files(ui.ctx(), &mut s.presets, &mut s.patch);
            s.output.merge(dropped);
            let out = s.menu.show(ui, &mut s.presets, &mut s.patch);
            s.output.merge(out);
        },
        state,
    );
    h.run();
    h
}

fn take_output(h: &mut H) -> PresetMenuOutput {
    std::mem::take(&mut h.state_mut().output)
}

fn click(h: &mut H, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run();
}

fn choose(h: &mut H, preset_name: &str) {
    h.get_by_role_and_label(Role::ComboBox, PRESET_SELECT_LABEL).click();
    h.run();
    h.get_by_label(preset_name).click();
    h.run();
}

/// Replaces a text field's contents: focus, select all, type.
fn retype(h: &mut H, field: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, field).focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_by_role_and_label(Role::TextInput, field).type_text(text);
    h.run();
}

fn user_names(h: &H) -> Vec<String> {
    h.state().presets.user().iter().map(|p| p.name.clone()).collect()
}

fn has_text(h: &H, text: &str) -> bool {
    h.query_by_label(text).is_some()
}

fn message_containing(h: &H, text: &str) -> bool {
    h.query_by_label_contains(text).is_some()
}

#[test]
fn lists_init_and_the_twelve_teaching_presets_under_factory() {
    let mut h = mount();
    assert_eq!(h.state().presets.current_id(), Some("init"));
    h.get_by_role_and_label(Role::ComboBox, PRESET_SELECT_LABEL).click();
    h.run();
    let factory = factory_presets();
    assert_eq!(factory.len(), 13);
    let _ = h.get_by_label("Factory");
    for p in &factory {
        let _ = h.get_by_label(&p.name);
    }
    assert!(!has_text(&h, "Yours"), "no user group without user presets");
}

#[test]
fn choosing_a_preset_loads_it_into_the_patch_store() {
    let mut h = mount();
    let _ = take_output(&mut h);
    choose(&mut h, "Wobble Bass");
    let s = h.state();
    assert!(s.patch.patch().params.lfo_sync);
    assert_eq!(s.patch.patch().name, "Wobble Bass");
    let out = take_output(&mut h);
    assert!(out.patch_replaced, "the app syncs the engine and records history");
    assert_eq!(out.events, [AppEvent::PatchLoad { track_id: None }]);
}

#[test]
fn shows_edited_after_a_tweak_and_restore_puts_the_preset_back() {
    let mut h = mount();
    assert!(!has_text(&h, "edited"));
    assert!(h.get_by_role_and_label(Role::Button, "Restore").accesskit_node().is_disabled());
    h.state_mut().patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
    h.run();
    assert!(has_text(&h, "edited"));
    click(&mut h, "Restore");
    assert_eq!(h.state().patch.patch().params.filter_cutoff, 8000.0);
    assert!(!has_text(&h, "edited"));
}

#[test]
fn save_as_asks_for_a_name_saves_a_user_preset_and_selects_it() {
    let mut h = mount();
    h.state_mut().patch.set_param(ParamId::FilterCutoff, ParamValue::Number(640.0)).unwrap();
    h.run();
    click(&mut h, "Save as…");
    assert!(h.get_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).is_focused());
    assert_eq!(
        h.get_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).value().as_deref(),
        Some("Init copy")
    );
    retype(&mut h, NAME_FIELD_LABEL, "My bass");
    click(&mut h, "Save");
    assert_eq!(user_names(&h), ["My bass"]);
    assert!(h.query_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).is_none(), "form closed");
    let s = h.state();
    assert_eq!(s.presets.current_id(), Some(s.presets.user()[0].id.as_str()));
    assert_eq!(s.patch.patch().params.filter_cutoff, 640.0);
    let _ = h.get_by_role_and_label(Role::Button, "Delete");
    let _ = h.get_by_role_and_label(Role::Button, "Rename…");
    assert!(has_text(&h, "Saved \u{201c}My bass\u{201d}."));
    h.get_by_role_and_label(Role::ComboBox, PRESET_SELECT_LABEL).click();
    h.run();
    let _ = h.get_by_label("Yours");
}

#[test]
fn enter_in_the_name_field_saves() {
    let mut h = mount();
    click(&mut h, "Save as…");
    retype(&mut h, NAME_FIELD_LABEL, "Quick");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(user_names(&h), ["Quick"]);
}

#[test]
fn escape_cancels_the_naming_form_without_saving() {
    let mut h = mount();
    click(&mut h, "Save as…");
    h.key_press(Key::Escape);
    h.run();
    assert!(h.query_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).is_none());
    assert_eq!(user_names(&h), [] as [String; 0]);
}

#[test]
fn an_empty_name_is_refused_with_a_visible_error() {
    let mut h = mount();
    click(&mut h, "Save as…");
    retype(&mut h, NAME_FIELD_LABEL, "   ");
    click(&mut h, "Save");
    assert!(has_text(&h, "Give the preset a name."));
    let _ = h.get_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL); // still open to fix it
}

#[test]
fn factory_presets_cannot_be_renamed_or_deleted() {
    let h = mount();
    assert!(h.query_by_role_and_label(Role::Button, "Rename…").is_none());
    assert!(h.query_by_role_and_label(Role::Button, "Delete").is_none());
}

#[test]
fn rename_changes_the_name_of_the_current_user_preset() {
    let mut h = mount();
    {
        let s = h.state_mut();
        s.presets.save_as("Temp", &mut s.patch).unwrap();
    }
    h.run();
    let _ = take_output(&mut h);
    click(&mut h, "Rename…");
    assert_eq!(h.get_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).value().as_deref(), Some("Temp"));
    retype(&mut h, NAME_FIELD_LABEL, "Bass two");
    click(&mut h, "Rename");
    assert_eq!(user_names(&h), ["Bass two"]);
    assert_eq!(h.state().patch.patch().name, "Bass two");
    assert!(h.query_by_role_and_label(Role::TextInput, NAME_FIELD_LABEL).is_none());
    assert!(take_output(&mut h).patch_replaced);
}

#[test]
fn delete_removes_a_user_preset() {
    let mut h = mount();
    {
        let s = h.state_mut();
        s.presets.save_as("Temp", &mut s.patch).unwrap();
    }
    h.run();
    click(&mut h, "Delete");
    assert_eq!(user_names(&h), [] as [String; 0]);
    assert!(h.query_by_role_and_label(Role::Button, "Delete").is_none());
}

#[test]
fn imports_a_preset_from_a_typed_path() {
    let mut h = mount();
    let dir = TempDir::new("import");
    let file = dir.path().join("organ.json");
    std::fs::write(&file, h.state().presets.export_json("organ").unwrap()).unwrap();
    let _ = take_output(&mut h);
    click(&mut h, "Import…");
    retype(&mut h, IMPORT_FIELD_LABEL, &file.to_string_lossy());
    click(&mut h, "Import");
    assert_eq!(user_names(&h), ["Organ (2)"]);
    let s = h.state();
    assert_eq!(s.presets.current_id(), Some(s.presets.user()[0].id.as_str()));
    assert_eq!(s.patch.patch().name, "Organ (2)");
    assert!(h.query_by_role_and_label(Role::TextInput, IMPORT_FIELD_LABEL).is_none(), "dialog closed");
    assert!(has_text(&h, "Imported \u{201c}Organ (2)\u{201d}."));
    let out = take_output(&mut h);
    assert!(out.patch_replaced);
    assert_eq!(out.events, [AppEvent::PatchLoad { track_id: None }]);
}

#[test]
fn importing_a_bad_file_shows_a_clear_error_and_changes_nothing() {
    let mut h = mount();
    let dir = TempDir::new("import-bad");
    let file = dir.path().join("bad.json");
    std::fs::write(&file, r#"{"not":"a preset"}"#).unwrap();
    let before = h.state().patch.patch().clone();
    click(&mut h, "Import…");
    retype(&mut h, IMPORT_FIELD_LABEL, &file.to_string_lossy());
    click(&mut h, "Import");
    assert!(message_containing(&h, "Nothing was imported"));
    assert_eq!(user_names(&h), [] as [String; 0]);
    assert_eq!(*h.state().patch.patch(), before);
    let _ = h.get_by_role_and_label(Role::TextInput, IMPORT_FIELD_LABEL); // open to try another
}

#[test]
fn importing_a_missing_file_says_it_could_not_be_read() {
    let mut h = mount();
    let dir = TempDir::new("import-missing");
    click(&mut h, "Import…");
    retype(&mut h, IMPORT_FIELD_LABEL, &dir.path().join("nope.json").to_string_lossy());
    click(&mut h, "Import");
    assert!(message_containing(&h, "so nothing was imported"));
    assert_eq!(user_names(&h), [] as [String; 0]);
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn a_json_file_dropped_on_the_window_is_imported() {
    let mut h = mount();
    let dir = TempDir::new("drop");
    let file = dir.path().join("Warm.json");
    std::fs::write(&file, h.state().presets.export_json("warm-pad").unwrap()).unwrap();
    h.input_mut().dropped_files.push(Arc::new(Dropped(file)));
    h.run();
    assert_eq!(user_names(&h), ["Warm Pad (2)"]);
    assert!(take_output(&mut h).patch_replaced);
}

#[test]
fn a_dropped_file_that_is_not_json_is_refused() {
    let mut h = mount();
    let dir = TempDir::new("drop-txt");
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "hello").unwrap();
    h.input_mut().dropped_files.push(Arc::new(Dropped(file)));
    h.run();
    assert!(has_text(&h, "Only .json preset files can be imported."));
    assert_eq!(user_names(&h), [] as [String; 0]);
}

#[test]
fn export_writes_the_preset_to_a_file_and_the_clipboard() {
    let mut h = mount();
    choose(&mut h, "Organ");
    click(&mut h, "Export…");
    let prefilled = h.get_by_role_and_label(Role::TextInput, EXPORT_FIELD_LABEL).value().unwrap_or_default();
    assert!(prefilled.ends_with("Organ.json"), "{prefilled}");
    let dir = TempDir::new("export");
    let file = dir.path().join("out.json");
    retype(&mut h, EXPORT_FIELD_LABEL, &file.to_string_lossy());
    h.get_by_role_and_label(Role::Button, "Export").click();
    h.step();
    let copied = h
        .output()
        .platform_output
        .commands
        .iter()
        .any(|c| matches!(c, OutputCommand::CopyText(t) if t.contains("\"name\": \"Organ\"")));
    assert!(copied, "the JSON is on the clipboard");
    h.run();
    let written = std::fs::read_to_string(&file).unwrap();
    assert_eq!(written, h.state().presets.export_json("organ").unwrap());
    assert!(h.query_by_role_and_label(Role::TextInput, EXPORT_FIELD_LABEL).is_none(), "dialog closed");
    assert!(message_containing(&h, "Exported \u{201c}Organ\u{201d}"));
}

#[test]
fn export_to_a_folder_that_does_not_exist_reports_it_and_stays_open() {
    let mut h = mount();
    click(&mut h, "Export…");
    let dir = TempDir::new("export-bad");
    retype(&mut h, EXPORT_FIELD_LABEL, &dir.path().join("missing").join("x.json").to_string_lossy());
    click(&mut h, "Export");
    assert!(message_containing(&h, "Could not write"));
    let _ = h.get_by_role_and_label(Role::TextInput, EXPORT_FIELD_LABEL);
}

#[test]
fn the_file_menu_commands_open_the_import_and_export_dialogs() {
    let mut h = mount();
    h.state_mut().menu.open_import();
    h.run();
    assert!(h.get_by_role_and_label(Role::TextInput, IMPORT_FIELD_LABEL).is_focused());
    click(&mut h, "Cancel");
    assert!(!h.state().menu.dialog_open());
    h.state_mut().menu.open_export();
    h.run();
    let _ = h.get_by_role_and_label(Role::TextInput, EXPORT_FIELD_LABEL);
}

#[test]
fn a_factory_preset_with_a_description_has_a_named_help_button() {
    let mut h = mount();
    choose(&mut h, "Wobble Bass");
    let _ = h.get_by_role_and_label(Role::Button, "Help: Preset Wobble Bass");
}
