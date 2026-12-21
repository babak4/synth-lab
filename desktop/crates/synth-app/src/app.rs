//! The running app (ports `src/app/runtime.ts` and the wiring in `App.tsx`, plan R5.7): the stores,
//! the audio host and one engine per track, the keyboard player, and the shell's zones filled with
//! the synth panel, plots, presets, visualisers and keyboard.
//!
//! Each frame: the keyboard player reads the note keys before any widget, the shell draws, the
//! player then takes the arrows and Esc no widget claimed, panel and preset edits go to the
//! [`Editor`], and note events go to the bus (the notes store listens) and, through the note
//! router, to the selected track's engine. A note key or an on-screen key starts audio when it is
//! off, as a key press did in the browser.
//!
//! Help (R6): the drawer draws from the embedded help content and the help and "Try this" stores.
//! `?` opens help for the focused control (or the index), a help button opens its entry, and Esc
//! closes the drawer before the keyboard player sees it, so closing help does not also silence the
//! synth. Opening an entry shows the tab its control is on. "Try this" demo notes go to the bus and
//! the selected engine like any other note.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use eframe::egui::{self, Key, Modifiers, Ui};
use synth_audio::{Controller, Host, SeqTransport};
use synth_content::HelpContent;
use synth_core::contracts::{
    AppEvent, AudioHost, EventBus, NoteSource, Project, Seconds, SynthEngine, VoiceState,
};
use synth_core::params::{ParamId, PatchParams, SectionId};
use synth_core::pitch::mtof;
use synth_core::tabs::{TabId, tab_for_help_id};
use synth_state::{
    AppStore, AudioState, Editor, HelpStore, INDEX_ID, NotesStore, Persistence, PresetStore,
    ProjectFileStore, ProjectStore, TabStore, TransportStore, TryThisStore,
};
use synth_ui::composer::piano_roll::{self, PianoRollAction, PianoRollModel, PianoRollState};
use synth_ui::composer::tracks::{self, TrackAction};
use synth_ui::composer::transport::{self, TransportAction, TransportModel};
use synth_ui::help::{self, DrawerModel, HelpAction};
use synth_ui::keyboard::{self, KeyboardPlayer, KeyboardZoneAction, KeyboardZoneModel};
use synth_ui::kit::{self, Slider};
use synth_ui::presets::PresetMenu;
use synth_ui::project_menu::{self, ProjectCommand, ProjectMenu};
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
    project_file: ProjectFileStore,
    project_menu: ProjectMenu,
    /// Autosave of the working project (`project.json` in the data folder).
    persistence: Persistence,
    /// The window title last sent, so it is only sent when it changes.
    title: String,
    help_content: HelpContent,
    help: HelpStore,
    try_this: TryThisStore,
    /// The widget that had focus when help opened; it gets focus back when help closes.
    help_opener: Option<egui::Id>,
    player: KeyboardPlayer,
    bus: EventBus,
    notes: Rc<RefCell<NotesStore>>,
    host: Host,
    engines: TrackEngines,
    transport: TransportStore,
    /// The app's handle on the transport driver the transport store owns.
    seq: SeqTransport,
    piano: PianoRollState,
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
        // The autosaved project comes back before anything depends on its tracks.
        let mut persistence = Persistence::new(&presets_dir);
        let mut restored = ProjectStore::new(Project::default());
        persistence.restore(&mut restored, Instant::now());
        let editor = Editor::new(restored.project().clone());
        persistence.start(&editor.project);
        let project_file = ProjectFileStore::new(&editor.project);
        let mut bus = EventBus::new();
        let notes = Rc::new(RefCell::new(NotesStore::new()));
        // The subscriptions live as long as the bus.
        NotesStore::subscribe(&notes, &mut bus);
        let controller = Controller::new();
        let seq = SeqTransport::new(std::sync::Arc::clone(&controller));
        let mut transport = TransportStore::new();
        let _ = transport.attach_driver(Box::new(seq.clone()));
        let tabs = TabStore::new(saved.tab.as_deref());
        let saved_tab = tabs.revision();
        let mut app = SynthLabApp {
            data_dir,
            tabs,
            app: AppStore::new(),
            editor,
            presets,
            preset_menu: PresetMenu::new(),
            project_file,
            project_menu: ProjectMenu::new(),
            persistence,
            title: String::new(),
            help_content: HelpContent::embedded(),
            help: HelpStore::new(),
            try_this: TryThisStore::new(),
            help_opener: None,
            player: KeyboardPlayer::new(),
            bus,
            notes,
            host: Host::new(std::sync::Arc::clone(&controller)),
            engines: TrackEngines::new(controller),
            transport,
            seq,
            piano: PianoRollState::default(),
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
            ShellAction::Menu(MenuCommand::ToggleHelp) => {
                self.help.toggle();
                self.show_help_tab();
            }
            ShellAction::Menu(MenuCommand::HelpIndex) => self.open_help(INDEX_ID),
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
            ShellAction::Menu(MenuCommand::NewProject) => self.project_command(ProjectCommand::New),
            ShellAction::Menu(MenuCommand::OpenProject) => self.project_command(ProjectCommand::Open),
            ShellAction::Menu(MenuCommand::SaveProject) => self.project_command(ProjectCommand::Save),
            ShellAction::Menu(MenuCommand::SaveProjectAs) => self.project_command(ProjectCommand::SaveAs),
            // About and Settings have nothing to show yet.
            ShellAction::Menu(MenuCommand::About | MenuCommand::Settings) => {}
        }
    }

    fn shell_model(&self) -> ShellModel {
        ShellModel {
            tab: self.tabs.tab(),
            audio: match self.app.audio() {
                AudioState::Off => AudioStatus::Off,
                AudioState::Starting => AudioStatus::Starting,
                AudioState::On => AudioStatus::On,
            },
            help_open: self.help.is_open(),
            can_undo: self.editor.history.can_undo(),
            can_redo: self.editor.history.can_redo(),
        }
    }

    /// Remembers what had focus when help opened, and gives it focus back when help closes.
    fn return_help_focus(&mut self, ctx: &egui::Context, was_open: bool, focused: Option<egui::Id>) {
        match (was_open, self.help.is_open()) {
            (false, true) => self.help_opener = focused,
            (true, false) => {
                if let Some(id) = self.help_opener.take() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            _ => {}
        }
    }

    /// Applies what the composer zones asked for: track list edits, piano-roll audition notes (into
    /// `events`) and transport requests, with Space and Home when no widget took them. Returns true
    /// when audio should start (an audition note, or Play).
    fn apply_composer(
        &mut self,
        ctx: &egui::Context,
        mut out: ComposerOutput,
        now: Seconds,
        events: &mut Vec<AppEvent>,
    ) -> bool {
        let mut gesture = false;
        if self.tabs.tab() != TabId::Composition {
            out.piano.extend(self.piano.release_all());
        }
        for action in out.tracks {
            action.apply(&mut self.editor.project);
        }
        for PianoRollAction::Audition { pitch, on } in out.piano {
            gesture |= on;
            events.push(self.audition(pitch, on, now));
        }
        for action in out.transport.into_iter().chain(transport::unclaimed_keys(ctx)) {
            // Play is a user gesture: it starts audio when it is off.
            gesture |= action == TransportAction::Toggle && !self.transport.is_running();
            action.apply(&mut self.transport, &mut self.editor.project);
        }
        gesture
    }

    /// A piano-roll audition note, played on the selected track like the on-screen keyboard.
    fn audition(&self, pitch: u8, on: bool, now: Seconds) -> AppEvent {
        let track_id = Some(self.editor.project.selected_track_id().to_owned());
        if on {
            let velocity = self.app.kbd_velocity();
            AppEvent::NoteOn { pitch, velocity, source: NoteSource::Audition, audio_time: now, track_id }
        } else {
            AppEvent::NoteOff { pitch, source: NoteSource::Audition, audio_time: now, track_id }
        }
    }

    fn project_command(&mut self, command: ProjectCommand) {
        self.project_menu.command(command, &mut self.editor.project, &mut self.project_file);
    }

    /// Autosaves the project when its timer is due, and keeps the window title (with its edited
    /// mark) in step.
    fn sync_project(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.persistence.update(&self.editor.project, now);
        if let Some(deadline) = self.persistence.next_deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(now));
        }
        let title = project_menu::window_title(&self.editor.project, &self.project_file);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Opens `id` in the help drawer and shows the tab its control is on.
    fn open_help(&mut self, id: &str) {
        self.help.open(id);
        self.show_help_tab();
    }

    /// Shows the tab of the entry in the drawer, so the control it describes is on screen.
    fn show_help_tab(&mut self) {
        if let Some(tab) = self.help.current().and_then(tab_for_help_id) {
            self.tabs.select(tab);
        }
    }

    /// Applies a request from the help drawer. Returns true when it should start audio (a "Try
    /// this" note is about to play).
    fn apply_help(&mut self, action: HelpAction) -> bool {
        let now = self.host.current_time();
        let track = self.editor.project.selected_track_id().to_owned();
        match action {
            HelpAction::Open(id) => self.open_help(&id),
            HelpAction::Back => {
                self.help.back();
                self.show_help_tab();
            }
            HelpAction::Forward => {
                self.help.forward();
                self.show_help_tab();
            }
            HelpAction::Close => self.help.close(),
            HelpAction::SaveScroll(id, y) => self.help.save_scroll(&id, y),
            HelpAction::SelectPreset(id) => {
                self.presets.select(&id, &mut self.editor.patch);
            }
            HelpAction::TrySetUp { entry_id, index } => {
                let Some(t) = self.help_content.entry(&entry_id).and_then(|e| e.front.try_this.get(index))
                else {
                    return false;
                };
                let changes = t.changes();
                let note = t.note;
                self.try_this.set_up((&entry_id, index), &changes, note, &mut self.editor.patch, &track, now);
                return note.is_some();
            }
            HelpAction::TryToggle => {
                self.try_this.toggle(&mut self.editor.patch, now);
                return true;
            }
            HelpAction::TryPlay => {
                self.try_this.play(now);
                return true;
            }
            HelpAction::TryUndo => self.try_this.undo(&mut self.editor.patch, now),
        }
        false
    }

    /// `?` opens help for the focused control, or the index; Esc closes the drawer. Both are left
    /// alone while text is being typed. Runs before the keyboard player takes unclaimed keys.
    fn help_keys(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Questionmark)) {
            let id = kit::focused_help_id(ctx).unwrap_or(INDEX_ID);
            self.open_help(id);
        }
        if self.help.is_open() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.help.close();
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
        let now = self.host.current_time();
        self.try_this.sync(self.editor.project.selected_track_id(), now);
        let project = self.editor.project.project();
        self.engines.sync(project, self.editor.project.selected_track_id(), &self.editor.patch);
        self.seq.update(project, &self.engines.slots());
        self.seq.set_metronome(self.transport.metronome());
        self.seq.pump();
        self.transport.pump();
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
        self.persistence.flush(&self.editor.project, Instant::now());
        self.engines.dispose();
    }
}

impl SynthLabApp {
    /// One frame of the whole app.
    pub fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let now = self.host.current_time();
        let help_was_open = self.help.is_open();
        let focused = ctx.memory(egui::Memory::focused);
        kit::set_described_help(&ctx, self.help.current().filter(|id| *id != INDEX_ID));
        let mut events = self.player.handle(&ctx, &mut self.app, now);
        self.try_this.tick(now);
        let mut gesture = self.player.take_first_gesture();
        // Preset loads land in the patch store; `sync_audio` below records them and loads the engine.
        let _ = self.preset_menu.handle_dropped_files(&ctx, &mut self.presets, &mut self.editor.patch);
        self.project_menu.handle_dropped_files(&ctx, &mut self.editor.project, &mut self.project_file);

        let model = self.shell_model();
        let (voices, lfo_phase) = self
            .engines
            .selected_mut()
            .map_or_else(|| (Vec::new(), 0.0), |e| (e.voice_states(), e.lfo_phase()));
        let params = self.editor.patch.patch().params;
        let notes = self.notes.borrow();
        let transport_model = TransportModel::from_stores(&self.transport, &self.editor.project);
        let mut slots = Slots {
            app: &mut self.app,
            presets: &mut self.presets,
            preset_menu: &mut self.preset_menu,
            editor: &mut self.editor,
            piano: &mut self.piano,
            playhead: self.transport.is_running().then(|| self.transport.position()),
            transport: transport_model,
            composer: ComposerOutput::default(),
            project_file: &mut self.project_file,
            project_menu: &mut self.project_menu,
            persistence: &mut self.persistence,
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
            help: DrawerModel {
                content: &self.help_content,
                help: &self.help,
                try_this: &self.try_this,
                presets: &[],
            },
            help_actions: Vec::new(),
            panel: PanelOutput::default(),
            zone_actions: Vec::new(),
            reset_clip: false,
        };
        slots.keyboard.octave = slots.app.kbd_octave();
        slots.keyboard.velocity = slots.app.kbd_velocity();
        slots.keyboard.live = slots.app.keyboard_live();
        drop(notes);
        let actions = shell::show(ui, &model, &mut slots);
        let Slots { panel, zone_actions, reset_clip, help_actions, composer, .. } = slots;
        self.help_keys(&ctx);
        gesture |= self.apply_composer(&ctx, composer, now, &mut events);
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
        for action in help_actions {
            gesture |= self.apply_help(action);
        }
        if let Some(id) = kit::take_help_request(&ctx) {
            self.open_help(id);
        }
        if reset_clip {
            self.host.reset_clip();
        }
        if gesture {
            self.start_audio();
        }
        self.sync_audio();
        events.extend(self.try_this.take_events());
        events.extend(self.transport.take_events());
        self.dispatch(events);
        self.save_settings();
        self.sync_project(&ctx);
        self.return_help_focus(&ctx, help_was_open, focused);
    }
}

/// What the composer zones (track list, piano roll, transport bar) asked for this frame.
#[derive(Default)]
struct ComposerOutput {
    tracks: Vec<TrackAction>,
    piano: Vec<PianoRollAction>,
    transport: Vec<TransportAction>,
}

/// What the shell's zones draw from this frame, and what they asked for.
struct Slots<'a> {
    app: &'a mut AppStore,
    presets: &'a mut PresetStore,
    preset_menu: &'a mut PresetMenu,
    editor: &'a mut Editor,
    piano: &'a mut PianoRollState,
    /// The transport position while it runs, for the piano roll's playhead.
    playhead: Option<f64>,
    transport: TransportModel,
    composer: ComposerOutput,
    project_file: &'a mut ProjectFileStore,
    project_menu: &'a mut ProjectMenu,
    persistence: &'a mut Persistence,
    host: &'a Host,
    audio_error: Option<&'a str>,
    params: PatchParams,
    voices: &'a [VoiceState],
    lfo_phase: f64,
    keyboard: KeyboardZoneModel,
    /// The drawer's model; its presets are filled in from `presets` when it is drawn.
    help: DrawerModel<'a>,
    help_actions: Vec<HelpAction>,
    panel: PanelOutput,
    zone_actions: Vec<KeyboardZoneAction>,
    reset_clip: bool,
}

impl ShellSlots for Slots<'_> {
    fn top_bar(&mut self, ui: &mut Ui) {
        self.project_menu.show(ui, &mut self.editor.project, self.project_file, self.persistence);
        let _ = self.preset_menu.show(ui, self.presets, &mut self.editor.patch);
        self.composer.transport.extend(transport::transport_bar(ui, &self.transport));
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
            let project = self.editor.project.project();
            let selected = self.editor.project.selected_track_id().to_owned();
            self.composer.tracks.extend(tracks::track_list(ui, project, &selected));
            let model = PianoRollModel { playhead_tick: self.playhead };
            self.composer.piano.extend(piano_roll::piano_roll(ui, self.editor, self.piano, &model));
            return;
        }
        let mut plots =
            Plots { voices: self.voices, lfo_phase: self.lfo_phase, sample_rate: self.host.sample_rate() };
        let out = synth::tab_body(ui, tab, &self.params, &mut plots);
        self.panel.edits.extend(out.edits);
        self.panel.gesture_ended |= out.gesture_ended;
    }

    fn help_drawer(&mut self, ui: &mut Ui) {
        let model = DrawerModel { presets: self.presets.factory(), ..self.help };
        self.help_actions.extend(help::drawer(ui, &model));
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
    fn the_project_is_autosaved_and_comes_back_on_the_next_run() {
        let dir = temp_dir("app-autosave");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().editor.project.set_tempo(97.0);
        h.run_steps(2);
        assert!(h.state().title.starts_with('\u{2022}'));
        let app = h.state_mut();
        app.persistence.flush(&app.editor.project, Instant::now());
        drop(h);
        let h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        assert_eq!(h.state().editor.project.project().tempo, 97.0);
        assert!(!h.state().editor.history.can_undo());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_menu_new_project_asks_before_discarding_unsaved_changes() {
        let dir = temp_dir("app-new");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().editor.project.set_tempo(97.0);
        h.state_mut().apply(&egui::Context::default(), ShellAction::Menu(MenuCommand::NewProject));
        h.run_steps(2);
        assert_eq!(h.state().editor.project.project().tempo, 97.0);
        h.get_by_label("Start new project").click();
        h.run_steps(2);
        assert_eq!(h.state().editor.project.project().tempo, Project::default().tempo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_composition_tab_shows_the_tracks_piano_roll_and_transport() {
        let dir = temp_dir("app-composer");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().tabs.select(TabId::Composition);
        h.run_steps(3);
        h.get_by_label("Transport");
        h.get_by_label(piano_roll::STATUS_LABEL);
        assert_eq!(h.state().editor.project.project().tracks.len(), 1);
        h.get_by_label("Add track").click();
        h.run_steps(2);
        assert_eq!(h.state().editor.project.project().tracks.len(), 2);
        // The driver sees every track's engine slot.
        h.run_steps(1);
        assert_eq!(h.state().engines.slots().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn space_plays_and_stops_the_song() {
        let dir = temp_dir("app-transport");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.input_mut().focused = true;
        h.run_steps(2);
        key(&mut h, egui::Key::Space, true);
        key(&mut h, egui::Key::Space, false);
        assert!(h.state().transport.is_running());
        key(&mut h, egui::Key::Space, true);
        key(&mut h, egui::Key::Space, false);
        assert!(!h.state().transport.is_running());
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

    #[test]
    fn question_mark_opens_help_for_the_focused_control_and_esc_closes_it() {
        let dir = temp_dir("app-help-keys");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        key(&mut h, egui::Key::Questionmark, true);
        assert_eq!(h.state().help.current(), Some(INDEX_ID));
        h.get_by_role_and_label(egui::accesskit::Role::Heading, "Help index");
        key(&mut h, egui::Key::Escape, true);
        assert!(!h.state().help.is_open());

        h.state_mut().tabs.select(TabId::Shape);
        h.run_steps(2);
        h.get_by_label("Cutoff").focus();
        h.run_steps(2);
        key(&mut h, egui::Key::Questionmark, true);
        assert_eq!(h.state().help.current(), Some("filter-cutoff"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn help_outlines_the_described_control_and_esc_returns_focus_to_it() {
        let dir = temp_dir("app-help-focus");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().tabs.select(TabId::Shape);
        h.run_steps(2);
        h.get_by_label("Cutoff").focus();
        h.run_steps(2);
        key(&mut h, egui::Key::Questionmark, true);
        assert_eq!(h.state().help.current(), Some("filter-cutoff"));
        assert!(kit::is_described(&h.ctx, "filter-cutoff"));
        assert!(!kit::is_described(&h.ctx, "filter-resonance"));
        key(&mut h, egui::Key::Escape, true);
        assert!(!h.state().help.is_open());
        h.run_steps(2);
        assert!(h.get_by_label("Cutoff").is_focused());
        assert!(!kit::is_described(&h.ctx, "filter-cutoff"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_an_entry_shows_the_tab_its_control_is_on() {
        let dir = temp_dir("app-help-tab");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        assert_eq!(h.state().tabs.tab(), TabId::Sound);
        h.state_mut().apply(&egui::Context::default(), ShellAction::Menu(MenuCommand::ToggleHelp));
        h.run_steps(2);
        assert_eq!(h.state().help.current(), Some(INDEX_ID));
        h.get_by_label("Delay feedback").click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state().help.current(), Some("delay-feedback"));
        assert_eq!(h.state().tabs.tab(), TabId::Effects);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn try_this_sets_up_the_experiment_plays_its_note_and_undo_restores_the_patch() {
        let dir = temp_dir("app-try-this");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        let before = h.state().editor.patch.patch().clone();
        h.state_mut().open_help("filter");
        h.run_steps(2);
        h.get_all_by_label("Set it up").next().unwrap().click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state().editor.patch.patch().params.filter_cutoff, 500.0);
        let engine_cutoff = h.state_mut().engines.selected_mut().unwrap().patch().params.filter_cutoff;
        assert_eq!(engine_cutoff, 500.0);
        assert_eq!(h.state().notes.borrow().held().collect::<Vec<_>>(), vec![45]);
        h.get_by_label("Undo").click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state().editor.patch.patch(), &before);
        assert_eq!(h.state().notes.borrow().held_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
