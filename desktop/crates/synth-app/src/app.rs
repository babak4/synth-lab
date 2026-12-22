//! The running app (ports `src/app/runtime.ts` and the wiring in `App.tsx`, plan R5.7): the stores,
//! the audio host and one engine per track, the keyboard player, and the shell's zones filled with
//! the synth panel, plots, presets, visualisers and keyboard.
//!
//! Each frame: the keyboard player reads the note keys before any widget, the shell draws, the
//! player then takes the arrows and Esc no widget claimed, panel and preset edits go to the
//! [`Editor`], and note events go to the bus (the notes store listens) and, through the note
//! router, to the engines. A note key or an on-screen key starts audio when it is off, as a key
//! press did in the browser.
//!
//! No frame is drawn while the window is minimised or covered, so what must go on then is in
//! [`SynthLabApp::background`] (eframe's `logic`); the sequencer is fed by its own thread.
//!
//! Help (R6): the drawer draws from the embedded help content and the help and "Try this" stores.
//! `?` opens help for the focused control (or the index), a help button opens its entry, and Esc
//! closes the drawer before the keyboard player sees it, so closing help does not also silence the
//! synth. Opening an entry shows the tab its control is on. "Try this" demo notes go to the bus and
//! the selected engine like any other note.
//!
//! Menus (R8): on macOS they are in the system menu bar (`menu.rs`) instead of in the window.
//!
//! Files (R8): the File menu and the project and preset menus share the native panels in
//! `panels.rs` where there are any, and typed paths elsewhere. Files that Finder or the command line
//! ask for are opened by `open_files.rs`.

#[cfg(test)]
mod accessibility;
mod menu;
mod open_files;
mod panels;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Ui};
use synth_audio::{Controller, Feeder, Host, SeqTransport};
use synth_content::HelpContent;
use synth_core::contracts::{
    AppEvent, AudioHost, EventBus, HostError, MeterReading, NoteSource, Project, Seconds, SynthEngine,
    VoiceState,
};
use synth_core::params::{ParamId, PatchParams, SectionId};
use synth_core::pitch::mtof;
use synth_core::tabs::{TabId, tab_for_help_id};
use synth_state::{
    AppStore, AudioState, Editor, HelpStore, INDEX_ID, NotesStore, Persistence, PresetStore,
    ProjectFileStore, SaveStatus, TabStore, TransportStore, TryThisStore,
};
use synth_ui::composer::piano_roll::{self, PianoRollAction, PianoRollModel, PianoRollState};
use synth_ui::composer::tracks::{self, TrackAction};
use synth_ui::composer::transport::{self, TransportAction, TransportModel};
use synth_ui::help::{self, DrawerModel, HelpAction};
use synth_ui::keyboard::{self, KeyboardPlayer, KeyboardZoneAction, KeyboardZoneModel};
use synth_ui::kit::{self, Slider};
use synth_ui::panels::PanelPurpose;
use synth_ui::presets::PresetMenu;
use synth_ui::project_menu::{self, ProjectCommand, ProjectMenu};
use synth_ui::shell::{self, AudioStatus, MenuCommand, ShellAction, ShellModel, ShellSlots};
use synth_ui::synth::{self, PanelOutput, SectionExtras};
use synth_ui::visualisers::{self, EnvKind, OutputInput};

use crate::note_router::NoteRouter;
use crate::settings::{self, Settings};
use crate::track_engines::TrackEngines;
use menu::NativeMenu;
use open_files::OpenSource;
use panels::{EditedMark, FileChooser, PanelAnswer};

/// How often a hidden window is asked to run `logic` while something is going on.
const HIDDEN_TICK: Duration = Duration::from_millis(100);
/// How often frames are drawn while a file panel is on screen, so its answer is seen and the
/// app behind it goes on.
const PANEL_TICK: Duration = Duration::from_millis(16);
/// A meter peak below this (-90 dBFS) is silence to the visualisers.
const SILENT_PEAK: f32 = 3.2e-5;
/// How long the visualisers are still drawn after the last sound, in seconds: the meter holds its
/// peak for 1.2 s and then falls 60 dB at 24 dB a second.
const SETTLE_SECONDS: f64 = 4.0;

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
    /// Shows native file panels; without one the menus take typed paths.
    chooser: Option<Box<dyn FileChooser>>,
    /// The file panel on screen: what it is for, and its answer to come.
    panel: Option<(PanelPurpose, PanelAnswer)>,
    /// Where files the system asks for come from.
    open_source: Option<OpenSource>,
    /// The file asked for and not yet opened.
    open_request: Option<PathBuf>,
    /// The window's own "document edited" mark; without one the title has a dot.
    edited_mark: Option<EditedMark>,
    /// What `edited_mark` was last told.
    edited: Option<bool>,
    /// The system's menu bar; without one the window has its own.
    menu: Option<Box<dyn NativeMenu>>,
    /// Commands chosen in it, not yet applied.
    menu_commands: Vec<MenuCommand>,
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
    router: NoteRouter,
    transport: TransportStore,
    /// The app's handle on the transport driver the transport store owns.
    seq: SeqTransport,
    /// The thread that keeps the sequencer fed; stopped when the app is dropped.
    _feeder: Feeder,
    piano: PianoRollState,
    /// Why audio could not start, shown in the top bar until it starts.
    audio_error: Option<String>,
    master_db: Option<f64>,
    /// The output is held at silence.
    muted: bool,
    /// The egui time up to which the visualisers have something to show.
    draw_until: f64,
    /// What `settings.json` holds.
    stored: Settings,
    /// The last write of it failed, and was reported.
    settings_failed: bool,
}

/// Whether `project` is as New project makes it. A new track has a new id every time, so that is
/// not compared.
fn is_fresh(project: &Project) -> bool {
    let mut fresh = Project::default();
    if let (Some(new), Some(old)) = (fresh.tracks.first_mut(), project.tracks.first()) {
        new.id.clone_from(&old.id);
    }
    *project == fresh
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
        let mut editor = Editor::default();
        let restored = persistence.restore(&mut editor.project, Instant::now());
        editor.sync(); // loads the restored patch; undo starts empty
        persistence.start(&editor.project);
        let mut project_file = ProjectFileStore::new(&editor.project);
        // Nothing stored (an older version's data): only a fresh project is sure to hold no work.
        if restored && saved.unsaved_changes.unwrap_or_else(|| !is_fresh(editor.project.project())) {
            project_file.mark_unsaved();
        }
        let mut bus = EventBus::new();
        let notes = Rc::new(RefCell::new(NotesStore::new()));
        // The subscriptions live as long as the bus.
        NotesStore::subscribe(&notes, &mut bus);
        let controller = Controller::new();
        let seq = SeqTransport::new(std::sync::Arc::clone(&controller));
        let mut transport = TransportStore::new();
        let _ = transport.attach_driver(Box::new(seq.clone()));
        let feeder = seq.spawn_feeder();
        let tabs = TabStore::new(saved.tab.as_deref());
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
            chooser: None,
            panel: None,
            open_source: None,
            open_request: None,
            edited_mark: None,
            edited: None,
            menu: None,
            menu_commands: Vec::new(),
            help_content: HelpContent::embedded(),
            help: HelpStore::new(),
            try_this: TryThisStore::new(),
            help_opener: None,
            player: KeyboardPlayer::new(),
            bus,
            notes,
            host: Host::new(std::sync::Arc::clone(&controller)),
            engines: TrackEngines::new(controller),
            router: NoteRouter::default(),
            transport,
            seq,
            _feeder: feeder,
            piano: PianoRollState::default(),
            audio_error: None,
            master_db: None,
            muted: false,
            draw_until: 0.0,
            stored: saved,
            settings_failed: false,
        };
        app.sync_audio();
        app
    }

    fn apply(&mut self, ctx: &egui::Context, action: ShellAction) {
        match action {
            // A file panel is modal: the File menu waits for its answer.
            ShellAction::Menu(
                MenuCommand::NewProject
                | MenuCommand::OpenProject
                | MenuCommand::SaveProject
                | MenuCommand::SaveProjectAs
                | MenuCommand::ImportPreset
                | MenuCommand::ExportPreset,
            ) if self.panel.is_some() => {}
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
            native_menu: self.menu.is_some(),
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

    /// Autosaves the project when its timer is due, stores whether it is saved to a file, and
    /// keeps the window title and the edited mark in step.
    fn sync_project(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.persistence.update(&self.editor.project, now);
        if let Some(deadline) = self.persistence.next_deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(now));
        }
        self.save_settings();
        let unsaved = self.project_file.has_unsaved_changes(&self.editor.project);
        if let Some(mark) = &mut self.edited_mark
            && self.edited != Some(unsaved)
        {
            mark(unsaved);
            self.edited = Some(unsaved);
        }
        let dot = self.edited_mark.is_none();
        let title = project_menu::window_title(&self.editor.project, &self.project_file, dot);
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

    /// Holds the output at silence whatever the master volume says, for measurements (plan R8.4).
    /// Call it before audio starts, so the device opens silent.
    pub fn keep_muted(&mut self) {
        self.muted = true;
        self.sync_audio();
    }

    /// Opens the output device (the top-bar button, or the first note played).
    pub fn start_audio(&mut self) {
        if self.app.audio() != AudioState::Off {
            return;
        }
        self.app.set_audio(AudioState::Starting);
        let result = self.host.start();
        self.audio_started(result);
    }

    /// What opening the device came to.
    fn audio_started(&mut self, result: Result<(), HostError>) {
        match result {
            Ok(()) => {
                self.app.set_audio(AudioState::On);
                self.audio_error = None;
            }
            Err(e) => {
                self.transport.stop();
                self.app.set_audio(AudioState::Off);
                self.audio_error = Some(e.to_string());
            }
        }
    }

    fn stop_audio(&mut self) {
        let now = self.host.current_time();
        self.dispatch(vec![AppEvent::Panic { audio_time: now }]);
        // As the web app does when audio goes off. Its events reach the bus on the next frame.
        self.transport.stop();
        if let Err(e) = self.host.stop() {
            self.audio_error = Some(e.to_string());
        }
        self.app.set_audio(AudioState::Off);
    }

    /// Something is about to be seen or heard: draw until it has come to rest.
    fn stir(&mut self, ctx: &egui::Context) {
        self.draw_until = ctx.input(|i| i.time) + SETTLE_SECONDS;
        if self.app.audio() == AudioState::On {
            ctx.request_repaint();
        }
    }

    /// Takes the meter's reading, and says whether the visualisers have anything to animate. Audio
    /// on is not enough to draw for (plan R8.4): silent ones look the same every frame, and the LFO
    /// plot's marker holds still until something sounds.
    fn animate(&mut self, ctx: &egui::Context, voices: &[VoiceState]) -> (MeterReading, bool) {
        let meter = self.host.meter();
        let sounding = meter.peak > SILENT_PEAK
            || !voices.is_empty()
            || self.notes.borrow().held_count() > 0
            || self.transport.is_running()
            || self.try_this.sounding();
        if sounding {
            self.stir(ctx);
        }
        let animate = self.app.audio() == AudioState::On && ctx.input(|i| i.time) < self.draw_until;
        (meter, animate)
    }

    /// Unlatches the meter's clip indicator.
    fn reset_clip(&mut self, ctx: &egui::Context) {
        self.host.reset_clip();
        // The meter shows it on a later frame.
        self.stir(ctx);
    }

    /// Sends the frame's note events, with those of "Try this" and the transport. A note sent now
    /// is heard, and published, only after this frame; audio just switched on or off changes what
    /// the top bar, drawn as `shown`, says.
    fn send_frame_events(&mut self, ctx: &egui::Context, mut events: Vec<AppEvent>, shown: AudioStatus) {
        events.extend(self.try_this.take_events());
        events.extend(self.transport.take_events());
        if !events.is_empty() || (self.app.audio() == AudioState::On) != (shown == AudioStatus::On) {
            self.stir(ctx);
            ctx.request_repaint();
        }
        self.dispatch(events);
    }

    /// Sends note events to the bus and, through the router, to the engines.
    fn dispatch(&mut self, events: Vec<AppEvent>) {
        self.router.forget_missing(&mut self.engines);
        let selected = self.engines.selected_id().map(str::to_owned);
        for event in events {
            self.router.route(&event, selected.as_deref(), &mut self.engines);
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
        let db = if self.muted { f64::NEG_INFINITY } else { self.app.master_volume_db() };
        if self.master_db != Some(db) {
            self.master_db = Some(db);
            self.host.set_master_volume_db(db);
        }
    }

    /// Writes `settings.json` when what it holds has changed. It is written as things change, not
    /// on quit, so a crash loses none of it.
    fn save_settings(&mut self) {
        let Some(dir) = &self.data_dir else { return };
        let mut unsaved = Some(self.project_file.has_unsaved_changes(&self.editor.project));
        if unsaved == Some(false) && self.stored.unsaved_changes != unsaved {
            // "Saved" may only be stored once the autosave holds the project it is said of.
            self.persistence.flush(&self.editor.project, Instant::now());
            if self.persistence.status() == SaveStatus::Error {
                unsaved = self.stored.unsaved_changes;
            }
        }
        let settings = Settings { tab: Some(self.tabs.saved_value().to_owned()), unsaved_changes: unsaved };
        if settings == self.stored {
            return;
        }
        // A failed write is tried again next time.
        match settings.save(dir) {
            Ok(()) => {
                self.stored = settings;
                self.settings_failed = false;
            }
            Err(e) if !self.settings_failed => {
                eprintln!("synth-lab: could not save settings: {e}");
                self.settings_failed = true;
            }
            Err(_) => {}
        }
    }
}

impl eframe::App for SynthLabApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.background(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
        // After the widgets, so the menu knows which text field has the keyboard now.
        self.sync_menu(ui.ctx());
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.take_menu_clicks(ctx, raw_input);
    }

    /// Also runs when macOS ends the app itself (Quit in the Dock, logging out): winit passes
    /// `applicationWillTerminate:` on as the event loop exiting, and eframe calls this.
    fn on_exit(&mut self) {
        self.save_settings();
        self.persistence.flush(&self.editor.project, Instant::now());
        self.engines.dispose();
    }
}

impl SynthLabApp {
    /// What must go on while no frame is drawn. eframe calls this before every frame too, so
    /// everything here is safe to do twice.
    fn background(&mut self, ctx: &egui::Context) {
        self.apply_menu(ctx);
        self.drive_open_requests(ctx);
        let now = self.host.current_time();
        // The ui input is that of the last frame when hidden; the window state is current.
        let away = ctx.input(|i| !i.raw.focused || i.viewport().visible() == Some(false));
        let mut events = Vec::new();
        if away {
            // The key-up would not be seen until the window is back.
            events = self.player.release_all(now);
            for PianoRollAction::Audition { pitch, on } in self.piano.release_all() {
                events.push(self.audition(pitch, on, now));
            }
        }
        self.try_this.tick(now);
        self.sync_audio();
        events.extend(self.try_this.take_events());
        events.extend(self.transport.take_events());
        self.dispatch(events);
        self.sync_project(ctx);
        self.sync_menu(ctx);
        self.keep_ticking(ctx);
    }

    /// A hidden window only runs `logic` when a repaint is asked for: the song end and the demo
    /// note of "Try this" need one. A file panel on screen needs frames too.
    fn keep_ticking(&self, ctx: &egui::Context) {
        if self.panel.is_some() {
            ctx.request_repaint_after(PANEL_TICK);
        }
        if self.transport.is_running() || self.try_this.sounding() {
            ctx.request_repaint_after(HIDDEN_TICK);
        }
    }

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
        let (meter, animate) = self.animate(&ctx, &voices);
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
            meter,
            animate,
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
            self.reset_clip(&ctx);
        }
        self.drive_panels(&ctx);
        if gesture {
            self.start_audio();
        }
        self.sync_audio();
        self.send_frame_events(&ctx, events, model.audio);
        self.sync_project(&ctx);
        self.keep_ticking(&ctx);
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
    /// Read before drawing, as the read takes the peak.
    meter: MeterReading,
    /// Whether to go on drawing the output strip's frames.
    animate: bool,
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
        // Each group moves to the next row as a whole when the window has no room for it.
        kit::unbroken(ui, "project", |ui| {
            self.project_menu.show(ui, &mut self.editor.project, self.project_file, self.persistence);
        });
        kit::unbroken(ui, "preset", |ui| {
            let _ = self.preset_menu.show(ui, self.presets, &mut self.editor.patch);
        });
        kit::unbroken(ui, "transport", |ui| {
            self.composer.transport.extend(transport::transport_bar(ui, &self.transport));
        });
        kit::unbroken(ui, "master", |ui| {
            let mut db = self.app.master_volume_db();
            if ui.add(Slider::new(ParamId::MasterVolume, &mut db)).changed() {
                self.app.set_global(ParamId::MasterVolume, db);
            }
        });
    }

    fn audio_problem(&mut self, ui: &mut Ui) {
        if let Some(error) = self.audio_error {
            let colour = synth_ui::theme::palette(ui.ctx()).danger;
            let text = egui::RichText::new(error).small().color(colour);
            let width = ui.available_width();
            let shown = kit::short_label(ui, text, width);
            kit::live_polite(ui, &shown);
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
            meter: self.meter,
            held_hz,
            a4: self.params.master_tune,
            animate: self.animate,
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
    //! The helpers are shared with the tests of `panels.rs`.
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use synth_audio::graph::AudioGraph;
    use synth_core::contracts::{EventKind, HostError, Project, TransportState};

    use super::*;

    pub(super) fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synth-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// No test may open an audio device: marking audio as on makes `start_audio` return at once.
    /// Tests that need sound rendered connect a graph to the host's controller instead.
    pub(super) fn harness(mut app: SynthLabApp) -> Harness<'static, SynthLabApp> {
        app.app.set_audio(AudioState::On);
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
    fn a_muted_app_renders_silence_whatever_the_volume() {
        let dir = temp_dir("app-muted");
        let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
        app.keep_muted();
        let mut h = harness(app);
        let mut g = h.state().host.controller().connect(48_000.0);
        h.state_mut().app.set_global(ParamId::MasterVolume, 0.0);
        h.run_steps(2);
        note(&mut h, 60, true);
        let mut buf = vec![1.0f32; 512];
        for _ in 0..50 {
            g.render(&mut buf, 2);
            assert!(buf.iter().all(|&s| s == 0.0));
        }
        assert_eq!(voices(&h, &selected(&h)), 1, "the note plays, unheard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan R8.4: left alone with audio off, the app draws nothing.
    #[test]
    fn an_untouched_app_asks_for_no_more_frames() {
        let dir = temp_dir("app-idle");
        let mut h = Harness::builder().with_size(shell::DEFAULT_WINDOW_SIZE).build_ui_state(
            |ui, app: &mut SynthLabApp| app.frame(ui),
            SynthLabApp::with_data_dir(Some(dir.clone())),
        );
        for tab in synth_core::tabs::TABS {
            h.state_mut().tabs.select(tab);
            h.run_steps(8);
            let delay = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert_eq!(delay, Duration::MAX, "{tab:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How soon the frame just drawn asked for another: zero is the full frame rate, and
    /// `Duration::MAX` is never.
    fn next_frame(h: &Harness<'_, SynthLabApp>) -> Duration {
        h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    /// Past the time the visualisers take to come to rest (each step is a quarter of a second).
    const REST_STEPS: usize = 24;

    /// Plan R8.4: audio on with nothing playing draws nothing either.
    #[test]
    fn with_audio_on_and_silent_the_app_stops_drawing() {
        let (mut h, mut g, dir) = rendering("app-idle-audio");
        render(&mut g, 0.1);
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_is_drawn_until_it_has_died_away() {
        let (mut h, mut g, dir) = rendering("app-idle-note");
        key(&mut h, egui::Key::Z, true);
        render(&mut g, 0.2);
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::ZERO, "a held note is drawn however long it is held");
        key(&mut h, egui::Key::Z, false);
        assert_eq!(next_frame(&h), Duration::ZERO, "the release is drawn");
        render(&mut g, 5.0);
        h.run_steps(2);
        assert_eq!(next_frame(&h), Duration::ZERO, "the meter is still falling");
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tab is remembered between runs, so its LFO marker must not keep a silent app busy.
    #[test]
    fn the_lfo_marker_moves_only_while_something_sounds() {
        let (mut h, mut g, dir) = rendering("app-idle-lfo");
        h.state_mut().tabs.select(TabId::Modulation);
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::MAX);
        key(&mut h, egui::Key::Z, true);
        render(&mut g, 0.2);
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::ZERO);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty project plays in silence, but its playhead moves.
    #[test]
    fn play_with_audio_on_keeps_the_app_drawing() {
        let (mut h, _g, dir) = rendering("app-idle-play");
        key(&mut h, egui::Key::Space, true);
        assert!(h.state().transport.is_running());
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::ZERO);
        key(&mut h, egui::Key::Space, false);
        key(&mut h, egui::Key::Space, true);
        assert!(!h.state().transport.is_running());
        h.run_steps(REST_STEPS);
        assert_eq!(next_frame(&h), Duration::MAX);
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

    /// The app with a graph connected in place of a device, ready to render.
    fn rendering(tag: &str) -> (Harness<'static, SynthLabApp>, AudioGraph, PathBuf) {
        let dir = temp_dir(tag);
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        let graph = h.state().host.controller().connect(48_000.0);
        h.input_mut().focused = true;
        h.run_steps(2);
        (h, graph, dir)
    }

    fn render(graph: &mut AudioGraph, seconds: f64) {
        let mut buf = vec![0.0f32; 512];
        for _ in 0..(seconds * 48_000.0 / 256.0) as usize {
            graph.render(&mut buf, 2);
        }
    }

    fn selected(h: &Harness<'_, SynthLabApp>) -> String {
        h.state().editor.project.selected_track_id().to_owned()
    }

    /// How many voices the track's engine has sounding.
    fn voices(h: &Harness<'_, SynthLabApp>, track: &str) -> usize {
        let slots = h.state().engines.slots();
        let slot = slots.iter().find(|s| s.0 == track).unwrap().1;
        h.state().host.controller().voice_states(slot).len()
    }

    /// Adds a track, which also selects it.
    fn add_track(h: &mut Harness<'_, SynthLabApp>) -> String {
        h.state_mut().editor.project.add_track();
        h.run_steps(2);
        selected(h)
    }

    fn note(h: &mut Harness<'_, SynthLabApp>, pitch: u8, on: bool) {
        let (source, audio_time, track_id) = (NoteSource::Keyboard, Seconds(0.0), None);
        let event = if on {
            AppEvent::NoteOn { pitch, velocity: 100, source, audio_time, track_id }
        } else {
            AppEvent::NoteOff { pitch, source, audio_time, track_id }
        };
        h.state_mut().dispatch(vec![event]);
    }

    fn pedal(h: &mut Harness<'_, SynthLabApp>, down: bool) {
        let event = AppEvent::Sustain { down, source: NoteSource::Keyboard, audio_time: Seconds(0.0) };
        h.state_mut().dispatch(vec![event]);
    }

    #[test]
    fn a_key_held_across_a_track_switch_is_released_on_the_track_it_started_on() {
        let (mut h, mut g, dir) = rendering("app-switch-key");
        let first = selected(&h);
        key(&mut h, egui::Key::Z, true);
        render(&mut g, 0.2);
        assert_eq!(voices(&h, &first), 1);
        add_track(&mut h);
        key(&mut h, egui::Key::Z, false);
        render(&mut g, 5.0);
        assert_eq!(voices(&h, &first), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sustain_follows_a_track_switch_and_lifting_it_releases_both_tracks() {
        let (mut h, mut g, dir) = rendering("app-switch-sustain");
        let first = selected(&h);
        pedal(&mut h, true);
        note(&mut h, 60, true);
        render(&mut g, 0.1);
        let second = add_track(&mut h);
        note(&mut h, 60, false);
        note(&mut h, 64, true);
        note(&mut h, 64, false);
        render(&mut g, 0.3);
        assert_eq!(voices(&h, &second), 1, "the pedal holds notes on the new track too");
        pedal(&mut h, false);
        render(&mut g, 5.0);
        assert_eq!((voices(&h, &first), voices(&h, &second)), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn esc_after_a_track_switch_silences_every_track_and_lifts_the_pedal() {
        let (mut h, mut g, dir) = rendering("app-switch-esc");
        let first = selected(&h);
        pedal(&mut h, true);
        key(&mut h, egui::Key::Z, true);
        render(&mut g, 0.2);
        add_track(&mut h);
        key(&mut h, egui::Key::Escape, true);
        render(&mut g, 1.0);
        assert_eq!(voices(&h, &first), 0);
        // The first track's pedal was lifted with the panic: a new note there is not held.
        h.state_mut().editor.project.select_track(&first);
        h.run_steps(2);
        note(&mut h, 60, true);
        note(&mut h, 60, false);
        render(&mut g, 5.0);
        assert_eq!(voices(&h, &first), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_and_sustain_of_a_removed_track_are_forgotten() {
        let (mut h, mut g, dir) = rendering("app-switch-removed");
        let first = selected(&h);
        let second = add_track(&mut h);
        pedal(&mut h, true);
        note(&mut h, 60, true);
        render(&mut g, 0.1);
        h.state_mut().editor.project.remove_track(&second);
        h.run_steps(2);
        note(&mut h, 60, false);
        note(&mut h, 60, true);
        note(&mut h, 60, false);
        pedal(&mut h, false);
        render(&mut g, 5.0);
        assert_eq!(voices(&h, &first), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retriggering_a_held_note_on_another_track_releases_the_first() {
        let (mut h, mut g, dir) = rendering("app-switch-retrigger");
        let first = selected(&h);
        note(&mut h, 60, true);
        render(&mut g, 0.1);
        let second = add_track(&mut h);
        note(&mut h, 60, true);
        render(&mut g, 5.0);
        assert_eq!((voices(&h, &first), voices(&h, &second)), (0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Quitting from the Dock or logging out gives no frame after the last edit, only `on_exit`.
    #[test]
    fn exit_saves_the_last_edit_without_waiting_for_the_autosave_timer() {
        let dir = temp_dir("app-exit-save");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().editor.project.set_tempo(97.0);
        eframe::App::on_exit(h.state_mut());
        assert_eq!(synth_state::persistence::read_saved(&dir).unwrap().tempo, 97.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_edit_after_a_restore_is_saved() {
        let dir = temp_dir("app-resave");
        for tempo in [97.0, 150.0] {
            let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
            h.run_steps(2);
            h.state_mut().editor.project.set_tempo(tempo);
            h.run_steps(2);
            let app = h.state_mut();
            app.persistence.flush(&app.editor.project, Instant::now());
        }
        let h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        assert_eq!(h.state().editor.project.project().tempo, 150.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The transport states the bus has carried.
    fn transport_log(h: &mut Harness<'_, SynthLabApp>) -> Rc<RefCell<Vec<TransportState>>> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&log);
        h.state_mut().bus.on(EventKind::Transport, move |e| {
            if let AppEvent::Transport { state } = e {
                sink.borrow_mut().push(*state);
            }
        });
        log
    }

    #[test]
    fn turning_audio_off_stops_the_transport() {
        let (mut h, _g, dir) = rendering("app-audio-off");
        let log = transport_log(&mut h);
        key(&mut h, egui::Key::Space, true);
        assert!(h.state().transport.is_running());
        h.state_mut().stop_audio();
        assert!(!h.state().transport.is_running());
        h.run_steps(2);
        assert_eq!(*log.borrow(), [TransportState::Playing, TransportState::Stopped]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_audio_start_stops_the_transport() {
        let (mut h, _g, dir) = rendering("app-audio-fail");
        let log = transport_log(&mut h);
        key(&mut h, egui::Key::Space, true);
        h.state_mut().audio_started(Err(HostError("no audio output device".into())));
        assert_eq!(h.state().app.audio(), AudioState::Off);
        assert!(!h.state().transport.is_running());
        // Not `run_steps`: a key or click could try the real device now that audio is off.
        h.step();
        assert_eq!(*log.borrow(), [TransportState::Playing, TransportState::Stopped]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One pass as eframe runs it for a minimised window: `logic` only, no ui.
    fn hidden_pass(h: &mut Harness<'_, SynthLabApp>) {
        let mut input = egui::RawInput { focused: false, ..egui::RawInput::default() };
        let viewport = input.viewports.entry(input.viewport_id).or_default();
        viewport.minimized = Some(true);
        viewport.focused = Some(false);
        let ctx = h.ctx.clone();
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run_logic(&input, |ctx| eframe::App::logic(h.state_mut(), ctx, &mut frame));
    }

    #[test]
    fn a_hidden_window_still_autosaves() {
        let dir = temp_dir("app-hidden-save");
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().editor.project.set_tempo(97.0);
        hidden_pass(&mut h);
        std::thread::sleep(synth_state::persistence::AUTOSAVE_DEBOUNCE);
        hidden_pass(&mut h);
        assert_eq!(synth_state::persistence::read_saved(&dir).unwrap().tempo, 97.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn minimising_the_window_releases_a_held_key() {
        let (mut h, mut g, dir) = rendering("app-hidden-key");
        let first = selected(&h);
        key(&mut h, egui::Key::Z, true);
        render(&mut g, 0.2);
        hidden_pass(&mut h);
        render(&mut g, 5.0);
        assert_eq!(voices(&h, &first), 0);
        assert_eq!(h.state().notes.borrow().held_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
