//! The preset menu (ports `src/ui/PresetMenu.tsx`, plan R5.4 and T2.5): the current preset with an
//! "edited" mark, a drop-down of the factory presets and the user's own, Restore, Save as, Rename,
//! Delete, and import and export as JSON. The presets themselves live in
//! [`synth_state::PresetStore`]; this module holds only what the menu is in the middle of (which
//! dialog is open and the text being typed).
//!
//! Where the app has native panels ([`PresetMenu::use_panels`]), Import and Export ask for one
//! (see [`crate::panels`]); elsewhere they take a typed path. Export also copies the JSON to the
//! clipboard, and a `.json` file dropped on the window imports either way
//! ([`PresetMenu::handle_dropped_files`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{Align2, Button, Context, EventFilter, Id, Key, Modifiers, RichText, TextEdit, Ui, Window, vec2};
use synth_core::contracts::{AppEvent, Preset};
use synth_core::params::registry::{REGISTRY, SECTIONS};
use synth_state::preset_store::PRESET_NAME_MAX;
use synth_state::{Message, MessageKind, PatchStore, PresetStore};

use crate::kit::{self, HelpButton};
use crate::panels::{PanelPurpose, PanelRequest, PanelSlot};
use crate::theme;

/// The widest a message beside the preset list is shown; the rest of it shows on hover.
const MESSAGE_WIDTH: f32 = 180.0;
/// The accessible name of the preset drop-down.
pub const PRESET_SELECT_LABEL: &str = "Preset";
/// The accessible name of the name field in Save as and Rename.
pub const NAME_FIELD_LABEL: &str = "Name";
/// The accessible name of the path field in the Import dialog (the JS file input's name).
pub const IMPORT_FIELD_LABEL: &str = "Import a preset file";
/// The accessible name of the path field in the Export dialog.
pub const EXPORT_FIELD_LABEL: &str = "Export to file";

const FIELD_WIDTH: f32 = 320.0;

/// What a frame of the menu did, for the app to act on.
#[derive(Debug, Clone, Default, PartialEq)]
#[must_use]
pub struct PresetMenuOutput {
    /// The patch store's patch was replaced or renamed (select, restore, save, rename, import), so
    /// the app should run `editor.sync()` and record history.
    pub patch_replaced: bool,
    /// The preset store's queued events (`AppEvent::PatchLoad`), for the app to put on the bus.
    pub events: Vec<AppEvent>,
}

impl PresetMenuOutput {
    /// Folds another frame's output into this one.
    pub fn merge(&mut self, other: PresetMenuOutput) {
        self.patch_replaced |= other.patch_replaced;
        self.events.extend(other.events);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Dialog {
    SaveAs {
        name: String,
    },
    Rename {
        id: String,
        name: String,
    },
    Import {
        path: String,
    },
    /// `None` until the first frame fills in the default path (the menu command that opens it
    /// cannot see the store).
    Export {
        path: Option<String>,
    },
}

/// A message of the menu's own (a file that could not be read or written), shown until the store
/// changes again, after which the store's message takes over.
#[derive(Debug, Clone)]
struct Notice {
    message: Message,
    store_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Select(String),
    Restore,
    OpenSaveAs,
    OpenRename,
    OpenImport,
    OpenExport,
    Delete(String),
    Submit,
    Cancel,
}

/// The preset menu's UI state. Draw it with [`PresetMenu::show`] in the top bar.
#[derive(Debug, Default)]
pub struct PresetMenu {
    dialog: Option<Dialog>,
    focus_field: bool,
    /// Where the app has native panels, Import and Export ask for one instead of showing `dialog`.
    panels: PanelSlot,
    notice: Option<Notice>,
    /// "Preset {name}" labels for the help buttons, which need `'static` text; one per preset name
    /// ever shown, so the leak is bounded.
    help_labels: HashMap<String, &'static str>,
}

impl PresetMenu {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a dialog (Save as, Rename, Import, Export) is open.
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// Has Import and Export ask for native panels, which the app shows.
    pub fn use_panels(&mut self) {
        self.panels.use_native();
    }

    /// The panel asked for since the last call.
    pub fn take_panel_request(&mut self, presets: &PresetStore) -> Option<PanelRequest> {
        self.prepare_export(presets);
        self.panels.take()
    }

    /// Opens the Import dialog, or asks for its panel (File > Import preset…).
    pub fn open_import(&mut self) {
        if self.panels.is_native() {
            self.panels.ask(PanelRequest {
                purpose: PanelPurpose::ImportPreset,
                directory: documents_dir(),
                file_name: None,
            });
            return;
        }
        self.open(Dialog::Import { path: documents_dir().map_or_else(String::new, |d| path_text(&d) + "/") });
    }

    /// Opens the Export dialog for the current preset (File > Export preset…).
    pub fn open_export(&mut self) {
        self.open(Dialog::Export { path: None });
    }

    /// Draws the menu and its dialog, and applies what the user did to the stores.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetStore,
        patch: &mut PatchStore,
    ) -> PresetMenuOutput {
        let before = patch.revision();
        let mut actions = Vec::new();
        ui.horizontal(|ui| self.bar(ui, presets, patch, &mut actions));
        self.prepare_export(presets);
        self.dialog_window(ui.ctx(), &mut actions);
        for action in actions {
            self.apply(action, ui.ctx(), presets, patch);
        }
        PresetMenuOutput { patch_replaced: patch.revision() != before, events: presets.take_events() }
    }

    /// Imports any `.json` files dropped on the window this frame. Call it once per frame. Project
    /// files (`.synthlab.json`) are left for the project code.
    pub fn handle_dropped_files(
        &mut self,
        ctx: &Context,
        presets: &mut PresetStore,
        patch: &mut PatchStore,
    ) -> PresetMenuOutput {
        let before = patch.revision();
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let location = file.path();
            let name = location.file_name().map_or_default(|n| n.to_string_lossy().to_lowercase());
            if name.ends_with(".synthlab.json") {
                continue;
            }
            if !location.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
                self.set_notice(presets, Message::error("Only .json preset files can be imported."));
                continue;
            }
            match file.bytes().map(String::from_utf8) {
                Ok(Ok(text)) => self.import_text(&text, presets, patch),
                _ => self.set_notice(presets, read_error(location)),
            }
        }
        PresetMenuOutput { patch_replaced: patch.revision() != before, events: presets.take_events() }
    }

    fn open(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.focus_field = true;
    }

    fn bar(&mut self, ui: &mut Ui, presets: &PresetStore, patch: &PatchStore, actions: &mut Vec<Action>) {
        let current = presets.current_id().and_then(|id| presets.find(id));
        let edited = presets.is_edited(&patch.patch().params);
        let is_user = current.is_some_and(|c| presets.user().iter().any(|p| p.id == c.id));

        // Two lines: the group stays narrow enough for one top bar, and what comes and goes on the
        // first ("edited", a message) is narrower than the buttons, so nothing else moves.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = theme::space::XS;
            ui.horizontal(|ui| {
                self.preset_line(ui, presets, current, edited, actions);
            });
            ui.horizontal(|ui| Self::buttons(ui, current, edited, is_user, actions));
        });
    }

    /// The list of presets, what is said about the current one, and the last message.
    fn preset_line(
        &mut self,
        ui: &mut Ui,
        presets: &PresetStore,
        current: Option<&Preset>,
        edited: bool,
        actions: &mut Vec<Action>,
    ) {
        let selected = current.map_or("Custom", |c| c.name.as_str());
        let current_id = presets.current_id();
        egui::ComboBox::from_id_salt("synth-ui::presets::select")
            .selected_text(selected)
            .width(160.0)
            .truncate()
            .show_ui(ui, |ui| {
                ui.label(RichText::new("Factory").small().weak());
                for p in presets.factory() {
                    if ui.selectable_label(current_id == Some(p.id.as_str()), &p.name).clicked() {
                        actions.push(Action::Select(p.id.clone()));
                    }
                }
                if !presets.user().is_empty() {
                    ui.separator();
                    ui.label(RichText::new("Yours").small().weak());
                    for p in presets.user() {
                        if ui.selectable_label(current_id == Some(p.id.as_str()), &p.name).clicked() {
                            actions.push(Action::Select(p.id.clone()));
                        }
                    }
                }
                kit::reveal_focused(ui);
            })
            .response
            .accessible_name(PRESET_SELECT_LABEL);

        if edited {
            ui.label(RichText::new("edited").italics().color(theme::palette(ui.ctx()).text_muted))
                .on_hover_text("You have changed this sound since loading the preset");
        }
        if let Some(c) = current.filter(|c| c.description.is_some()) {
            let help_id = static_help_id(c.teaches.as_deref().unwrap_or("oscillators"));
            let label = self.help_label(&c.name);
            ui.add(HelpButton::new(help_id, label));
        }

        if let Some(message) = self.visible_message(presets) {
            let p = theme::palette(ui.ctx());
            let colour = if message.kind == MessageKind::Error { p.danger } else { p.text_muted };
            let text = RichText::new(&message.text).color(colour);
            let shown = kit::short_label(ui, text, MESSAGE_WIDTH);
            kit::live_polite(ui, &shown);
        }
    }

    fn buttons(
        ui: &mut Ui,
        current: Option<&Preset>,
        edited: bool,
        is_user: bool,
        actions: &mut Vec<Action>,
    ) {
        let restore = ui
            .add_enabled(edited && current.is_some(), Button::new("Restore"))
            .on_hover_text("Put the preset back as it was");
        if restore.clicked() {
            actions.push(Action::Restore);
        }
        if ui.button("Save as…").clicked() {
            actions.push(Action::OpenSaveAs);
        }
        if is_user && ui.button("Rename…").clicked() {
            actions.push(Action::OpenRename);
        }
        if ui.add_enabled(current.is_some(), Button::new("Export…")).clicked() {
            actions.push(Action::OpenExport);
        }
        if ui.button("Import…").clicked() {
            actions.push(Action::OpenImport);
        }
        if is_user
            && ui.button("Delete").clicked()
            && let Some(c) = current
        {
            actions.push(Action::Delete(c.id.clone()));
        }
    }

    fn visible_message<'a>(&'a self, presets: &'a PresetStore) -> Option<&'a Message> {
        match &self.notice {
            Some(n) if n.store_revision == presets.revision() => Some(&n.message),
            _ => presets.message(),
        }
    }

    fn help_label(&mut self, name: &str) -> &'static str {
        if let Some(label) = self.help_labels.get(name) {
            return label;
        }
        let label: &'static str = Box::leak(format!("Preset {name}").into_boxed_str());
        self.help_labels.insert(name.to_owned(), label);
        label
    }

    /// Fills in the Export dialog's default path (or turns it into a panel request), or refuses
    /// when there is nothing to export.
    fn prepare_export(&mut self, presets: &PresetStore) {
        let Some(Dialog::Export { path }) = &mut self.dialog else { return };
        if path.is_some() {
            return;
        }
        if let Some(p) = presets.current_id().and_then(|id| presets.find(id)) {
            let default = default_export_path(&p.name);
            if self.panels.is_native() {
                self.panels.ask(PanelRequest {
                    purpose: PanelPurpose::ExportPreset(p.id.clone()),
                    directory: documents_dir(),
                    file_name: default.file_name().map(|n| n.to_string_lossy().into_owned()),
                });
                self.dialog = None;
            } else {
                *path = Some(path_text(&default));
            }
        } else {
            self.dialog = None;
            self.set_notice(presets, Message::error("Choose a preset to export first."));
        }
    }

    fn dialog_window(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let Some(dialog) = &mut self.dialog else { return };
        let (title, field_label, submit, text) = match dialog {
            Dialog::SaveAs { name } => ("Save preset as", NAME_FIELD_LABEL, "Save", name),
            Dialog::Rename { name, .. } => ("Rename preset", NAME_FIELD_LABEL, "Rename", name),
            Dialog::Import { path } => ("Import preset", IMPORT_FIELD_LABEL, "Import", path),
            Dialog::Export { path: Some(path) } => ("Export preset", EXPORT_FIELD_LABEL, "Export", path),
            Dialog::Export { path: None } => return,
        };
        let is_name = field_label == NAME_FIELD_LABEL;
        let field_id = Id::unique("synth-ui::presets::field");
        let focus_field = std::mem::take(&mut self.focus_field);
        Window::new(title)
            .id(Id::unique("synth-ui::presets::dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 64.0))
            .show(ctx, |ui| {
                // Esc in the field cancels, and is taken so the keyboard player does not panic.
                let escape = ui.memory(|m| m.has_focus(field_id))
                    && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                ui.horizontal(|ui| {
                    ui.label(if is_name { "Name" } else { "File" });
                    let mut edit =
                        TextEdit::singleline(text).id(field_id).desired_width(FIELD_WIDTH).event_filter(
                            // Esc stays with the field so the check above sees it.
                            EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                                ..Default::default()
                            },
                        );
                    if is_name {
                        edit = edit.char_limit(PRESET_NAME_MAX);
                    }
                    let field = ui.add(edit).accessible_name(field_label);
                    if focus_field {
                        field.request_focus();
                    }
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        actions.push(Action::Submit);
                    }
                });
                if !is_name {
                    let hint = if submit == "Export" {
                        "The JSON is also copied to the clipboard."
                    } else {
                        "You can also drop a .json file on the window."
                    };
                    ui.label(RichText::new(hint).small().weak());
                }
                ui.horizontal(|ui| {
                    if ui.button(submit).clicked() {
                        actions.push(Action::Submit);
                    }
                    if ui.button("Cancel").clicked() || escape {
                        actions.push(Action::Cancel);
                    }
                });
            });
    }

    fn apply(&mut self, action: Action, ctx: &Context, presets: &mut PresetStore, patch: &mut PatchStore) {
        match action {
            Action::Select(id) => {
                presets.select(&id, patch);
            }
            Action::Restore => presets.restore(patch),
            Action::OpenSaveAs => {
                let current = presets.current_id().and_then(|id| presets.find(id));
                let is_user = current.is_some_and(|c| presets.user().iter().any(|p| p.id == c.id));
                let name = match current {
                    Some(c) if is_user => c.name.clone(),
                    Some(c) => format!("{} copy", c.name),
                    None => "My sound copy".to_owned(),
                };
                self.open(Dialog::SaveAs { name });
            }
            Action::OpenRename => {
                if let Some(c) =
                    presets.current_id().and_then(|id| presets.user().iter().find(|p| p.id == id))
                {
                    self.open(Dialog::Rename { id: c.id.clone(), name: c.name.clone() });
                }
            }
            Action::OpenImport => self.open_import(),
            Action::OpenExport => {
                self.open_export();
                self.prepare_export(presets);
            }
            Action::Delete(id) => presets.remove(&id),
            Action::Cancel => self.dialog = None,
            Action::Submit => self.submit(ctx, presets, patch),
        }
    }

    fn submit(&mut self, ctx: &Context, presets: &mut PresetStore, patch: &mut PatchStore) {
        let Some(dialog) = self.dialog.clone() else { return };
        let done = match dialog {
            Dialog::SaveAs { name } => presets.save_as(&name, patch).is_some(),
            Dialog::Rename { id, name } => {
                let revision = presets.revision();
                // No change (the same name) closes too; a refused name keeps the dialog open.
                presets.rename(&id, &name, patch) || presets.revision() == revision
            }
            Dialog::Import { path: typed } => self.import_file(&expand_home(&typed), presets, patch),
            Dialog::Export { path: Some(typed) } => {
                let id = presets.current_id().unwrap_or_default().to_owned();
                self.export_file(ctx, presets, &id, &expand_home(&typed))
            }
            Dialog::Export { path: None } => false,
        };
        if done {
            self.dialog = None;
        }
    }

    /// Imports the preset file at `path`. True when it was imported.
    pub fn import_file(
        &mut self,
        location: &Path,
        presets: &mut PresetStore,
        patch: &mut PatchStore,
    ) -> bool {
        if let Ok(text) = std::fs::read_to_string(location) {
            self.import_text(&text, presets, patch);
            presets.message().is_none_or(|m| m.kind != MessageKind::Error)
        } else {
            self.set_notice(presets, read_error(location));
            false
        }
    }

    fn import_text(&mut self, text: &str, presets: &mut PresetStore, patch: &mut PatchStore) {
        self.notice = None;
        presets.import_json(text, patch);
    }

    /// Writes the preset `id` to `path` and copies it to the clipboard. True when written.
    pub fn export_file(&mut self, ctx: &Context, presets: &PresetStore, id: &str, path: &Path) -> bool {
        let Some((name, json)) = presets.find(id).map(|p| p.name.clone()).zip(presets.export_json(id)) else {
            self.set_notice(presets, Message::error("Choose a preset to export first."));
            return false;
        };
        ctx.copy_text(json.clone());
        let shown = path.display();
        match std::fs::write(path, json) {
            Ok(()) => {
                let text =
                    format!("Exported \u{201c}{name}\u{201d} to {shown}. The JSON is also on the clipboard.");
                self.set_notice(presets, Message::info(text));
                true
            }
            Err(e) => {
                let text = format!("Could not write {shown} ({e}). The JSON is on the clipboard instead.");
                self.set_notice(presets, Message::error(text));
                false
            }
        }
    }

    fn set_notice(&mut self, presets: &PresetStore, message: Message) {
        self.notice = Some(Notice { message, store_revision: presets.revision() });
    }
}

fn read_error(path: &Path) -> Message {
    Message::error(format!("Could not read {}, so nothing was imported.", path.display()))
}

/// A `'static` help id for a preset's `teaches` key: a section or a control in the registry, or
/// the oscillators section when it names neither.
fn static_help_id(teaches: &str) -> &'static str {
    SECTIONS
        .iter()
        .map(|s| s.help_id)
        .chain(REGISTRY.iter().map(|d| d.help_id))
        .find(|id| *id == teaches)
        .unwrap_or("oscillators")
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn documents_dir() -> Option<PathBuf> {
    home_dir().map(|h| h.join("Documents"))
}

/// `~/Documents/<name>.json`, with characters that are awkward in file names replaced; just the
/// file name when `HOME` is not set.
pub fn default_export_path(preset_name: &str) -> PathBuf {
    let file: String = preset_name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let file = if file.is_empty() { "preset".to_owned() } else { file };
    let file = format!("{file}.json");
    documents_dir().map_or_else(|| PathBuf::from(&file), |d| d.join(&file))
}

/// Expands a leading `~` to `HOME`, so typed paths work as in a shell.
pub fn expand_home(path: &str) -> PathBuf {
    let path = path.trim();
    match (path.strip_prefix('~'), home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(path),
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
