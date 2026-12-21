//! The running app (ports `src/app/runtime.ts` and the wiring in `App.tsx`, plan R5.7): the stores,
//! the audio host and one engine per track, the keyboard player, and the shell's zones filled with
//! the synth panel, plots, presets, visualisers and keyboard.
//!
//! Each frame: the keyboard player reads the note keys before any widget, the shell draws, the
//! player then takes the arrows and Esc no widget claimed, panel and preset edits go to the
//! [`Editor`], and note events go to the bus (the notes store listens) and, through the note
//! router, to the selected track's engine. A note key or an on-screen key starts audio when it is
//! off, as a key press did in the browser.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use eframe::egui::{self, Ui};
use synth_audio::{Controller, Host};
use synth_core::contracts::{AppEvent, AudioHost, EventBus, SynthEngine, VoiceState};
use synth_core::params::{ParamId, PatchParams, SectionId};
use synth_core::pitch::mtof;
use synth_core::tabs::TabId;
use synth_state::{AppStore, AudioState, Editor, NotesStore, PresetStore, TabStore};
use synth_ui::keyboard::{self, KeyboardPlayer, KeyboardZoneAction, KeyboardZoneModel};
use synth_ui::kit::{self, Slider};
use synth_ui::presets::PresetMenu;
use synth_ui::shell::{self, AudioStatus, MenuCommand, ShellAction, ShellModel, ShellSlots};
use synth_ui::synth::{self, PanelOutput, SectionExtras};
use synth_ui::visualisers::{self, EnvKind, OutputInput};

use crate::note_router;
use crate::settings::{self, Settings};
use crate::track_engines::TrackEngines;

pub struct SynthLabApp {
    data_dir: Option<PathBuf>,
    tabs: TabStore,
    app: AppStore,
    editor: Editor,
    presets: PresetStore,
    preset_menu: PresetMenu,
    help_open: bool,
    player: KeyboardPlayer,
    bus: EventBus,
    notes: Rc<RefCell<NotesStore>>,
    host: Host,
    engines: TrackEngines,
    /// Why audio could not start, shown in the top bar until it starts.
    audio_error: Option<String>,
    master_db: Option<f64>,
    saved_tab: u64,
}

impl std::fmt::Debug for SynthLabApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SynthLabApp").field("tab", &self.tabs.tab()).finish_non_exhaustive()
    }
}

impl SynthLabApp {
    pub fn new() -> Self {
        Self::with_data_dir(settings::data_dir())
    }

    /// The app keeping its presets and settings in `data_dir` (tests pass a temporary folder).
    pub fn with_data_dir(data_dir: Option<PathBuf>) -> Self {
        let saved = data_dir.as_deref().map_or_else(Settings::default, Settings::load);
        let presets_dir =
            data_dir.as_ref().map_or_else(|| std::env::temp_dir().join("synth-lab"), Clone::clone);
        let mut presets = PresetStore::new(presets_dir.join("presets"));
        presets.init();
        let mut bus = EventBus::new();
        let notes = Rc::new(RefCell::new(NotesStore::new()));
        // The subscriptions live as long as the bus.
        NotesStore::subscribe(&notes, &mut bus);
        let controller = Controller::new();
        let tabs = TabStore::new(saved.tab.as_deref());
        let saved_tab = tabs.revision();
        let mut app = SynthLabApp {
            data_dir,
            tabs,
            app: AppStore::new(),
            editor: Editor::default(),
            presets,
            preset_menu: PresetMenu::new(),
            help_open: false,
            player: KeyboardPlayer::new(),
            bus,
            notes,
            host: Host::new(std::sync::Arc::clone(&controller)),
            engines: TrackEngines::new(controller),
            audio_error: None,
            master_db: None,
            saved_tab,
        };
        app.sync_audio();
        app
    }

    fn apply(&mut self, ctx: &egui::Context, action: ShellAction) {
        match action {
            ShellAction::SelectTab(tab) | ShellAction::Menu(MenuCommand::ShowTab(tab)) => {
                self.tabs.select(tab);
            }
            ShellAction::Menu(MenuCommand::ToggleHelp | MenuCommand::HelpIndex) => self.help_open ^= true,
            ShellAction::Menu(MenuCommand::Undo) => {
                self.editor.undo();
            }
            ShellAction::Menu(MenuCommand::Redo) => {
                self.editor.redo();
            }
            ShellAction::Menu(MenuCommand::ImportPreset) => self.preset_menu.open_import(),
            ShellAction::Menu(MenuCommand::ExportPreset) => self.preset_menu.open_export(),
            ShellAction::Menu(MenuCommand::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            ShellAction::Menu(MenuCommand::ToggleFullScreen) => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            ShellAction::ToggleAudio => {
                if self.app.audio() == AudioState::On {
                    self.stop_audio();
                } else {
                    self.start_audio();
                }
            }
            // Projects and settings come with R7.
            ShellAction::Menu(_) => {}
        }
    }

    /// Opens the output device (the top-bar button, or the first note played).
    fn start_audio(&mut self) {
        if self.app.audio() != AudioState::Off {
            return;
        }
        self.app.set_audio(AudioState::Starting);
        match self.host.start() {
            Ok(()) => {
                self.app.set_audio(AudioState::On);
                self.audio_error = None;
            }
            Err(e) => {
                self.app.set_audio(AudioState::Off);
                self.audio_error = Some(e.to_string());
            }
        }
    }

    fn stop_audio(&mut self) {
        let now = self.host.current_time();
        self.dispatch(vec![AppEvent::Panic { audio_time: now }]);
        if let Err(e) = self.host.stop() {
            self.audio_error = Some(e.to_string());
        }
        self.app.set_audio(AudioState::Off);
    }

    /// Sends note events to the bus and the selected engine.
    fn dispatch(&mut self, events: Vec<AppEvent>) {
        for event in events {
            if let Some(engine) = self.engines.selected_mut() {
                note_router::route(&event, engine);
            }
            self.bus.emit(&event);
        }
    }

    /// Keeps the engines and the master level in step with the stores.
    fn sync_audio(&mut self) {
        self.editor.sync();
        let project = self.editor.project.project();
        self.engines.sync(project, self.editor.project.selected_track_id(), &self.editor.patch);
        let db = self.app.master_volume_db();
        if self.master_db != Some(db) {
            self.master_db = Some(db);
            self.host.set_master_volume_db(db);
        }
    }

    fn save_settings(&mut self) {
        if self.tabs.revision() == self.saved_tab {
            return;
        }
        self.saved_tab = self.tabs.revision();
        if let Some(dir) = &self.data_dir {
            let settings = Settings { tab: Some(self.tabs.saved_value().to_owned()) };
            if let Err(e) = settings.save(dir) {
                eprintln!("synth-lab: could not save settings: {e}");
            }
        }
    }
}

impl eframe::App for SynthLabApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    fn on_exit(&mut self) {
        self.save_settings();
        self.engines.dispose();
    }
}

impl SynthLabApp {
    /// One frame of the whole app.
    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let now = self.host.current_time();
        let mut events = self.player.handle(&ctx, &mut self.app, now);
        let mut gesture = self.player.take_first_gesture();
        // Preset loads land in the patch store; `sync_audio` below records them and loads the engine.
        let _ = self.preset_menu.handle_dropped_files(&ctx, &mut self.presets, &mut self.editor.patch);

        let model = ShellModel {
            tab: self.tabs.tab(),
            audio: match self.app.audio() {
                AudioState::Off => AudioStatus::Off,
                AudioState::Starting => AudioStatus::Starting,
                AudioState::On => AudioStatus::On,
            },
            help_open: self.help_open,
            can_undo: self.editor.history.can_undo(),
            can_redo: self.editor.history.can_redo(),
        };
        let (voices, lfo_phase) = self
            .engines
            .selected_mut()
            .map_or_else(|| (Vec::new(), 0.0), |e| (e.voice_states(), e.lfo_phase()));
        let params = self.editor.patch.patch().params;
        let notes = self.notes.borrow();
        let mut slots = Slots {
            app: &mut self.app,
            presets: &mut self.presets,
            preset_menu: &mut self.preset_menu,
            patch: &mut self.editor.patch,
            host: &self.host,
            audio_error: self.audio_error.as_deref(),
            params,
            voices: &voices,
            lfo_phase,
            keyboard: KeyboardZoneModel {
                held: notes.held().collect(),
                last: notes.last(),
                octave: 0,
                velocity: 0,
                live: false,
                now,
            },
            panel: PanelOutput::default(),
            zone_actions: Vec::new(),
            reset_clip: false,
        };
        slots.keyboard.octave = slots.app.kbd_octave();
        slots.keyboard.velocity = slots.app.kbd_velocity();
        slots.keyboard.live = slots.app.keyboard_live();
        drop(notes);
        let actions = shell::show(ui, &model, &mut slots);
        let Slots { panel, zone_actions, reset_clip, .. } = slots;

        events.extend(self.player.handle_unclaimed(&ctx, &mut self.app, now));
        for action in zone_actions {
            match action {
                KeyboardZoneAction::Event(e) => events.push(e),
                KeyboardZoneAction::SetGlobal(id, value) => self.app.set_global(id, value),
                KeyboardZoneAction::Gesture => gesture = true,
            }
        }
        for (id, value) in panel.edits {
            // The panel only offers values the registry accepts.
            let _ = self.editor.patch.set_param(id, value);
        }
        if panel.gesture_ended {
            self.editor.end_gesture();
        }
        for action in actions {
            self.apply(&ctx, action);
        }
        if kit::take_help_request(&ctx).is_some() {
            self.help_open = true;
        }
        if reset_clip {
            self.host.reset_clip();
        }
        if gesture {
            self.start_audio();
        }
        self.sync_audio();
        self.dispatch(events);
        self.save_settings();
    }
}

/// What the shell's zones draw from this frame, and what they asked for.
struct Slots<'a> {
    app: &'a mut AppStore,
    presets: &'a mut PresetStore,
    preset_menu: &'a mut PresetMenu,
    patch: &'a mut synth_state::PatchStore,
    host: &'a Host,
    audio_error: Option<&'a str>,
    params: PatchParams,
    voices: &'a [VoiceState],
    lfo_phase: f64,
    keyboard: KeyboardZoneModel,
    panel: PanelOutput,
    zone_actions: Vec<KeyboardZoneAction>,
    reset_clip: bool,
}

impl ShellSlots for Slots<'_> {
    fn top_bar(&mut self, ui: &mut Ui) {
        let _ = self.preset_menu.show(ui, self.presets, self.patch);
        let mut db = self.app.master_volume_db();
        if ui.add(Slider::new(ParamId::MasterVolume, &mut db)).changed() {
            self.app.set_global(ParamId::MasterVolume, db);
        }
        if let Some(error) = self.audio_error {
            ui.colored_label(synth_ui::theme::palette(ui.ctx()).danger, error);
        }
    }

    fn tab_body(&mut self, ui: &mut Ui, tab: TabId) {
        if tab == TabId::Composition {
            shell::placeholder_tab(ui, tab);
            return;
        }
        let mut plots =
            Plots { voices: self.voices, lfo_phase: self.lfo_phase, sample_rate: self.host.sample_rate() };
        let out = synth::tab_body(ui, tab, &self.params, &mut plots);
        self.panel.edits.extend(out.edits);
        self.panel.gesture_ended |= out.gesture_ended;
    }

    fn output_strip(&mut self, ui: &mut Ui) {
        let held_hz = self
            .keyboard
            .held
            .last()
            .or(self.keyboard.last.as_ref())
            .map(|&p| mtof(f64::from(p), self.params.master_tune));
        let input = OutputInput {
            analyser: self.host.analyser(),
            sample_rate: self.host.sample_rate(),
            meter: self.host.meter(),
            held_hz,
            a4: self.params.master_tune,
            running: self.app.audio() == AudioState::On,
        };
        shell::zone(ui, "Output", |ui| {
            self.reset_clip |= visualisers::output_strip(ui, &input).reset_clip;
        });
    }

    fn keyboard(&mut self, ui: &mut Ui) {
        self.zone_actions.extend(keyboard::keyboard_zone(ui, &self.keyboard));
    }
}

/// The per-section plots (R5.3), below each section's controls.
struct Plots<'a> {
    voices: &'a [VoiceState],
    lfo_phase: f64,
    sample_rate: f64,
}

impl SectionExtras for Plots<'_> {
    fn after_controls(&mut self, ui: &mut Ui, section: SectionId, params: &PatchParams) {
        match section {
            SectionId::AmpEnv => visualisers::envelope_plot(ui, EnvKind::Amp, params, self.voices),
            SectionId::FilterEnv => visualisers::envelope_plot(ui, EnvKind::Filter, params, self.voices),
            SectionId::Filter => {
                visualisers::filter_plot(ui, params, self.voices, self.lfo_phase, self.sample_rate);
            }
            SectionId::Lfo => visualisers::lfo_plot(ui, params.lfo_shape, self.lfo_phase),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synth-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn harness(app: SynthLabApp) -> Harness<'static, SynthLabApp> {
        Harness::builder()
            .with_size(shell::DEFAULT_WINDOW_SIZE)
            .build_ui_state(|ui, app: &mut SynthLabApp| app.frame(ui), app)
    }

    fn key(harness: &mut Harness<'_, SynthLabApp>, key: egui::Key, pressed: bool) {
        harness.event(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
    }

    #[test]
    fn a_note_key_reaches_the_notes_store_and_the_selected_engine() {
        let dir = temp_dir("app-notes");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.input_mut().focused = true;
        h.run_steps(2);
        key(&mut h, egui::Key::Z, true);
        assert_eq!(h.state().notes.borrow().held().collect::<Vec<_>>(), vec![48]);
        h.get_by_label("Notes playing");
        key(&mut h, egui::Key::Z, false);
        assert_eq!(h.state().notes.borrow().held_count(), 0);
        assert_eq!(h.state().notes.borrow().last(), Some(48));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panel_edit_reaches_the_engine_and_can_be_undone() {
        let dir = temp_dir("app-edit");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().tabs.select(TabId::Shape);
        h.run_steps(2);
        h.get_by_label("Cutoff").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Home);
        h.run_steps(2);
        assert_eq!(h.state().editor.patch.patch().params.filter_cutoff, 20.0);
        let engine_cutoff = h.state_mut().engines.selected_mut().unwrap().patch().params.filter_cutoff;
        assert_eq!(engine_cutoff, 20.0);
        assert!(h.state().editor.history.can_undo());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remembers_the_open_tab_between_runs() {
        let dir = temp_dir("app-tab");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.get_by_label("Effects").click();
        h.run_steps(2);
        assert_eq!(h.state().tabs.tab(), TabId::Effects);
        drop(h);
        let h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        assert_eq!(h.state().tabs.tab(), TabId::Effects);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choosing_a_preset_loads_it_into_the_engine() {
        let dir = temp_dir("app-preset");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        let preset = h.state().presets.factory()[1].clone();
        {
            let app = h.state_mut();
            app.presets.select(&preset.id, &mut app.editor.patch);
        }
        h.run_steps(2);
        let engine = h.state_mut().engines.selected_mut().unwrap().patch();
        assert_eq!(engine.params, preset.patch.params);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
