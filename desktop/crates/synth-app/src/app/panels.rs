//! Native open and save panels and the document-edited dot (plan R8). The menus in `synth-ui`
//! ask for a panel with a [`PanelRequest`]; a [`FileChooser`] shows it and the app polls the
//! answer once per frame, so frames keep running while the panel is open. Without a chooser
//! (Linux, tests) the menus show their typed-path dialogs.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use eframe::egui;
use synth_core::project_file::PROJECT_FILE_EXTENSION;
use synth_ui::panels::{PanelPurpose, PanelRequest};
use synth_ui::project_menu::Requested;

use super::SynthLabApp;

/// The path chosen in a panel, once there is one; `None` when it was cancelled.
pub type PanelAnswer = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

/// Shows open and save panels.
pub trait FileChooser {
    /// Shows the panel and returns at once.
    fn show(&mut self, request: &PanelRequest) -> PanelAnswer;
}

/// Sets the close button's "document edited" dot.
pub type EditedMark = Box<dyn FnMut(bool)>;

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
impl SynthLabApp {
    /// Has the menus ask `chooser` for files instead of typed paths.
    pub fn use_file_chooser(&mut self, chooser: Box<dyn FileChooser>) {
        self.chooser = Some(chooser);
        self.project_menu.use_panels();
        self.preset_menu.use_panels();
    }

    /// Shows unsaved changes with `mark` instead of a dot in the window title.
    pub fn use_edited_mark(&mut self, mark: EditedMark) {
        self.edited_mark = Some(mark);
        self.edited = None;
    }
}

impl SynthLabApp {
    /// Uses the macOS panels, attached to the app's window, and its "document edited" dot.
    #[cfg(target_os = "macos")]
    pub fn attach_window(&mut self, cc: &eframe::CreationContext<'_>) {
        use winit::platform::macos::WindowExtMacOS;

        let Some(window) = cc.winit_window() else { return };
        self.use_file_chooser(Box::new(macos::NativeChooser::new(window.clone())));
        let window = window.clone();
        self.use_edited_mark(Box::new(move |edited| window.set_document_edited(edited)));
    }

    /// Applies the answer of the panel on screen, then shows the one a menu asked for this frame.
    /// There is one panel at a time: a request made while one is open is dropped.
    pub(super) fn drive_panels(&mut self, ctx: &egui::Context) {
        if let Some((_, answer)) = &mut self.panel
            && let Poll::Ready(path) = answer.as_mut().poll(&mut Context::from_waker(Waker::noop()))
            && let Some((purpose, _)) = self.panel.take()
            && let Some(path) = path
        {
            self.panel_chose(ctx, &purpose, &path);
            // The zones were drawn before the file was applied.
            ctx.request_repaint();
        }
        let project = self.project_menu.take_panel_request();
        let preset = self.preset_menu.take_panel_request(&self.presets);
        if self.panel.is_none()
            && let Some(request) = project.or(preset)
        {
            self.show_panel(ctx, request);
        }
    }

    fn show_panel(&mut self, ctx: &egui::Context, request: PanelRequest) {
        let Some(chooser) = &mut self.chooser else { return };
        let answer = chooser.show(&request);
        self.panel = Some((request.purpose, answer));
        ctx.request_repaint();
    }

    /// Saves the project to the file chosen in a save panel, under a project file name. The panel
    /// only asked about replacing the name it was given, so when the corrected name is taken it is
    /// shown again with that name; choosing it then saves.
    fn save_chosen(&mut self, ctx: &egui::Context, chosen: &Path) {
        let path = project_path(chosen);
        if path != chosen && path.exists() {
            self.show_panel(
                ctx,
                PanelRequest {
                    purpose: PanelPurpose::SaveProject,
                    directory: path.parent().map(Path::to_path_buf),
                    file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                },
            );
        } else {
            self.project_menu.save_file(&path, &self.editor.project, &mut self.project_file);
        }
    }

    fn panel_chose(&mut self, ctx: &egui::Context, purpose: &PanelPurpose, path: &Path) {
        match purpose {
            PanelPurpose::OpenProject => {
                let outcome =
                    self.project_menu.open_requested(path, &mut self.editor.project, &mut self.project_file);
                if outcome == Requested::Asked {
                    // The question must be seen.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
            }
            PanelPurpose::SaveProject => self.save_chosen(ctx, path),
            PanelPurpose::ImportPreset => {
                self.preset_menu.import_file(path, &mut self.presets, &mut self.editor.patch);
            }
            PanelPurpose::ExportPreset(id) => {
                self.preset_menu.export_file(ctx, &self.presets, id, path);
            }
        }
    }
}

/// `path` with its name ending in `.synthlab.json`, which drag and drop and the file association
/// need. A save panel selects only the part before `.json`, so typing over the suggested name
/// loses `.synthlab`.
fn project_path(path: &Path) -> PathBuf {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else {
        return path.to_path_buf();
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(PROJECT_FILE_EXTENSION) {
        return path.to_path_buf();
    }
    let stem = [".json", ".synthlab"]
        .iter()
        .find(|suffix| lower.ends_with(**suffix))
        .map_or(&*name, |suffix| &name[..name.len() - suffix.len()]);
    path.with_file_name(format!("{stem}{PROJECT_FILE_EXTENSION}"))
}

#[cfg(target_os = "macos")]
mod macos {
    //! The `AppKit` panels, through `rfd`. Its async dialogs are sheets on the window, so the event
    //! loop keeps running behind them.

    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    use synth_ui::panels::{PanelPurpose, PanelRequest};
    use winit::window::Window;

    use super::{FileChooser, PanelAnswer};

    pub struct NativeChooser {
        window: Arc<Window>,
    }

    impl NativeChooser {
        pub fn new(window: Arc<Window>) -> Self {
            NativeChooser { window }
        }
    }

    impl FileChooser for NativeChooser {
        fn show(&mut self, request: &PanelRequest) -> PanelAnswer {
            let (title, kind) = match request.purpose {
                PanelPurpose::OpenProject => ("Open project", "Synth Lab project"),
                PanelPurpose::SaveProject => ("Save project as", "Synth Lab project"),
                PanelPurpose::ImportPreset => ("Import preset", "Preset"),
                PanelPurpose::ExportPreset(_) => ("Export preset", "Preset"),
            };
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_parent(&*self.window)
                .set_title(title)
                .add_filter(kind, &["json"]);
            if let Some(directory) = &request.directory {
                dialog = dialog.set_directory(directory);
            }
            if let Some(name) = &request.file_name {
                dialog = dialog.set_file_name(name);
            }
            // The panel is on screen once these return; the futures only carry the answer.
            let file: Pin<Box<dyn Future<Output = Option<rfd::FileHandle>>>> = match request.purpose {
                PanelPurpose::OpenProject | PanelPurpose::ImportPreset => Box::pin(dialog.pick_file()),
                PanelPurpose::SaveProject | PanelPurpose::ExportPreset(_) => Box::pin(dialog.save_file()),
            };
            Box::pin(async move { file.await.map(|f| f.path().to_path_buf()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use synth_core::contracts::Project;
    use synth_core::params::{ParamId, ParamValue};
    use synth_core::project_file::{parse_project_file, serialise_project};
    use synth_ui::project_menu::DISCARD_AND_OPEN_LABEL;
    use synth_ui::shell::{MenuCommand, ShellAction};

    use super::*;
    use crate::app::tests::{harness, temp_dir};

    /// Records the panels asked for; the test answers them.
    #[derive(Default)]
    struct Panels {
        shown: Vec<PanelRequest>,
        /// The user's choices, set by the test; `None` is Cancel.
        answers: Vec<Option<PathBuf>>,
    }

    struct FakeChooser(Rc<RefCell<Panels>>);

    impl FileChooser for FakeChooser {
        fn show(&mut self, request: &PanelRequest) -> PanelAnswer {
            self.0.borrow_mut().shown.push(request.clone());
            let panels = Rc::clone(&self.0);
            Box::pin(std::future::poll_fn(move |_| {
                panels.borrow_mut().answers.pop().map_or(Poll::Pending, Poll::Ready)
            }))
        }
    }

    struct Fixture {
        h: Harness<'static, SynthLabApp>,
        panels: Rc<RefCell<Panels>>,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let dir = temp_dir(tag);
            std::fs::create_dir_all(&dir).unwrap();
            let panels = Rc::new(RefCell::new(Panels::default()));
            let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
            app.use_file_chooser(Box::new(FakeChooser(Rc::clone(&panels))));
            let mut h = harness(app);
            h.run_steps(2);
            Fixture { h, panels, dir }
        }

        fn menu(&mut self, command: MenuCommand) {
            let ctx = self.h.ctx.clone();
            self.h.state_mut().apply(&ctx, ShellAction::Menu(command));
            self.h.run_steps(2);
        }

        fn answer(&mut self, path: Option<&Path>) {
            self.panels.borrow_mut().answers.push(path.map(Path::to_path_buf));
            self.h.run_steps(3);
        }

        fn shown(&self) -> usize {
            self.panels.borrow().shown.len()
        }

        fn last(&self) -> PanelRequest {
            self.panels.borrow().shown.last().expect("a panel was shown").clone()
        }

        fn set_tempo(&mut self, tempo: f64) {
            self.h.state_mut().editor.project.set_tempo(tempo);
            self.h.run_steps(2);
        }

        fn tempo(&self) -> f64 {
            self.h.state().editor.project.project().tempo
        }

        fn unsaved(&self) -> bool {
            let app = self.h.state();
            app.project_file.has_unsaved_changes(&app.editor.project)
        }

        fn project_file(&self, name: &str, tempo: f64) -> PathBuf {
            let path = self.dir.join(name);
            let project = Project { tempo, ..Project::default() };
            std::fs::write(&path, serialise_project(&project, "2026-05-05T10:00:00.000Z")).unwrap();
            path
        }
    }

    /// The tempo in the project file at `path`.
    fn saved_tempo(path: &Path) -> f64 {
        parse_project_file(&std::fs::read_to_string(path).unwrap()).unwrap().tempo
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn open_shows_one_panel_keeps_frames_running_and_opens_the_choice() {
        let mut f = Fixture::new("panel-open");
        let path = f.project_file("song.synthlab.json", 72.0);
        f.menu(MenuCommand::OpenProject);
        let request = f.last();
        assert_eq!(request.purpose, PanelPurpose::OpenProject);
        assert_eq!(request.file_name, None);
        assert_eq!(f.h.query_all_by_label(synth_ui::project_menu::OPEN_FIELD_LABEL).count(), 0);
        // Nothing waits for the panel: frames go on and ask for the next one.
        f.h.step();
        let delay = f.h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(delay <= Duration::from_millis(16), "{delay:?}");
        // Only one panel at a time.
        f.menu(MenuCommand::OpenProject);
        f.menu(MenuCommand::ImportPreset);
        f.menu(MenuCommand::SaveProjectAs);
        assert_eq!(f.shown(), 1);
        f.answer(Some(&path));
        assert_eq!(f.tempo(), 72.0);
        assert_eq!(f.h.state().project_menu.file(), Some(path.as_path()));
        assert!(!f.unsaved());
        // The dropped requests do not come back.
        assert_eq!(f.shown(), 1);
    }

    #[test]
    fn the_first_save_asks_for_a_file_and_the_next_writes_it_without_a_panel() {
        let mut f = Fixture::new("panel-save");
        f.set_tempo(101.0);
        f.menu(MenuCommand::SaveProject);
        let request = f.last();
        assert_eq!(request.purpose, PanelPurpose::SaveProject);
        let name = synth_core::project_file::project_file_name(&Project::default().name);
        assert_eq!(request.file_name.as_deref(), Some(name.as_str()));
        assert!(name.ends_with(".synthlab.json"));
        let path = f.dir.join("first.synthlab.json");
        f.answer(Some(&path));
        assert_eq!(saved_tempo(&path), 101.0);
        assert!(!f.unsaved());

        f.set_tempo(77.0);
        f.menu(MenuCommand::SaveProject);
        assert_eq!(f.shown(), 1);
        assert_eq!(saved_tempo(&path), 77.0);
        assert!(!f.unsaved());
    }

    #[test]
    fn save_as_asks_again_and_save_then_writes_the_new_file() {
        let mut f = Fixture::new("panel-save-as");
        let first = f.dir.join("first.synthlab.json");
        let second = f.dir.join("second.synthlab.json");
        f.menu(MenuCommand::SaveProject);
        f.answer(Some(&first));
        f.menu(MenuCommand::SaveProjectAs);
        assert_eq!(f.shown(), 2);
        assert_eq!(f.last().directory.as_deref(), Some(f.dir.as_path()));
        f.answer(Some(&second));
        f.set_tempo(88.0);
        f.menu(MenuCommand::SaveProject);
        assert_eq!(saved_tempo(&second), 88.0);
        assert_eq!(saved_tempo(&first), Project::default().tempo);
    }

    #[test]
    fn project_paths_end_in_the_project_suffix() {
        for (chosen, wanted) in [
            ("song.synthlab.json", "song.synthlab.json"),
            ("Song.SynthLab.JSON", "Song.SynthLab.JSON"),
            ("song.json", "song.synthlab.json"),
            ("song.JSON", "song.synthlab.json"),
            ("song.synthlab", "song.synthlab.json"),
            ("song", "song.synthlab.json"),
            ("my.song.json", "my.song.synthlab.json"),
            ("Été.json", "Été.synthlab.json"),
        ] {
            let dir = Path::new("/music");
            assert_eq!(project_path(&dir.join(chosen)), dir.join(wanted), "{chosen}");
        }
    }

    #[test]
    fn a_save_name_without_the_project_suffix_gets_it() {
        let mut f = Fixture::new("panel-suffix");
        f.set_tempo(99.0);
        f.menu(MenuCommand::SaveProjectAs);
        f.answer(Some(&f.dir.join("mysong.json")));
        let path = f.dir.join("mysong.synthlab.json");
        assert_eq!(saved_tempo(&path), 99.0);
        assert!(!f.dir.join("mysong.json").exists());
        assert_eq!(f.h.state().project_menu.file(), Some(path.as_path()));
        assert!(!f.unsaved());
        assert_eq!(f.shown(), 1);
    }

    #[test]
    fn a_corrected_name_that_exists_is_asked_about_before_it_is_replaced() {
        let mut f = Fixture::new("panel-suffix-taken");
        let taken = f.project_file("mysong.synthlab.json", 60.0);
        f.set_tempo(99.0);
        f.menu(MenuCommand::SaveProjectAs);
        f.answer(Some(&f.dir.join("mysong.json")));
        // Nothing written; the panel is back with the real name, so it can ask about replacing it.
        assert_eq!(saved_tempo(&taken), 60.0);
        assert!(!f.dir.join("mysong.json").exists());
        assert!(f.unsaved());
        assert_eq!(f.shown(), 2);
        let request = f.last();
        assert_eq!(request.purpose, PanelPurpose::SaveProject);
        assert_eq!(request.directory.as_deref(), Some(f.dir.as_path()));
        assert_eq!(request.file_name.as_deref(), Some("mysong.synthlab.json"));
        // Choosing that name replaces the file, without another panel.
        f.answer(Some(&taken));
        assert_eq!(saved_tempo(&taken), 99.0);
        assert!(!f.unsaved());
        assert_eq!(f.shown(), 2);
    }

    #[test]
    fn cancelling_a_panel_changes_nothing() {
        let mut f = Fixture::new("panel-cancel");
        f.set_tempo(99.0);
        let preset = f.h.state().presets.current_id().map(str::to_owned);
        for command in [
            MenuCommand::OpenProject,
            MenuCommand::SaveProject,
            MenuCommand::SaveProjectAs,
            MenuCommand::ImportPreset,
            MenuCommand::ExportPreset,
        ] {
            let before = f.shown();
            f.menu(command);
            assert_eq!(f.shown(), before + 1, "{command:?}");
            f.answer(None);
        }
        assert_eq!(f.tempo(), 99.0);
        assert!(f.unsaved());
        assert_eq!(f.h.state().project_menu.file(), None);
        assert_eq!(f.h.state().presets.current_id().map(str::to_owned), preset);
        assert!(!f.h.state().project_menu.is_open());
        // An export, written or not, says so.
        assert_eq!(f.h.query_all_by_label_contains("Exported").count(), 0);
        assert_eq!(f.h.query_all_by_label_contains("Could not write").count(), 0);
    }

    #[test]
    fn a_bad_file_changes_nothing_and_the_project_panel_says_why() {
        let mut f = Fixture::new("panel-bad");
        let bad = f.dir.join("bad.synthlab.json");
        std::fs::write(&bad, "{ not json").unwrap();
        f.set_tempo(99.0);
        f.menu(MenuCommand::OpenProject);
        f.answer(Some(&bad));
        f.h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        f.h.run_steps(3);
        assert_eq!(f.tempo(), 99.0);
        assert!(f.h.query_all_by_label_contains("Could not open this file").next().is_some());
    }

    /// Cmd+O, as the keyboard sends it where there is no native menu.
    fn cmd_o(f: &mut Fixture) {
        f.h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        f.h.run_steps(2);
    }

    fn asking_about(f: &Fixture, name: &str) -> bool {
        f.h.query_all_by_label_contains(&format!("open {name} from ")).next().is_some()
    }

    /// Tempo 99 and a turned cutoff, neither in a file.
    fn make_changes(f: &mut Fixture) {
        f.set_tempo(99.0);
        let app = f.h.state_mut();
        app.editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
        f.h.run_steps(2);
    }

    fn assert_kept(f: &Fixture) {
        assert_eq!(f.tempo(), 99.0);
        assert!(f.unsaved());
        assert_eq!(f.h.state().project_menu.file(), None);
        assert!(f.h.state().editor.history.can_undo());
    }

    #[test]
    fn cmd_o_asks_after_a_file_is_chosen_and_only_the_answer_opens_it() {
        let mut f = Fixture::new("panel-open-unsaved");
        let first = f.project_file("first.synthlab.json", 72.0);
        let second = f.project_file("second.synthlab.json", 61.0);
        make_changes(&mut f);
        cmd_o(&mut f);
        assert_eq!(f.last().purpose, PanelPurpose::OpenProject);
        assert!(!f.h.state().project_menu.is_asking(), "asked only once a file is chosen");
        f.answer(Some(&first));
        assert_kept(&f);
        assert!(asking_about(&f, "first.synthlab.json"));

        // Cmd+O again, cancelled or with the same file, confirms nothing.
        cmd_o(&mut f);
        assert_kept(&f);
        f.answer(None);
        assert_kept(&f);
        assert!(asking_about(&f, "first.synthlab.json"));
        cmd_o(&mut f);
        f.answer(Some(&first));
        assert_kept(&f);

        cmd_o(&mut f);
        f.answer(Some(&second));
        assert_kept(&f);
        assert!(asking_about(&f, "second.synthlab.json"));
        assert!(!asking_about(&f, "first.synthlab.json"));

        f.h.get_by_label("Cancel").click();
        f.h.run_steps(2);
        assert_kept(&f);
        assert!(!f.h.state().project_menu.is_asking());

        cmd_o(&mut f);
        f.answer(Some(&second));
        f.h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        f.h.run_steps(3);
        assert_eq!(f.tempo(), 61.0);
        assert_eq!(f.h.state().project_menu.file(), Some(second.as_path()));
        assert!(!f.unsaved());
    }

    /// The question must be seen, so a window minimised meanwhile comes back.
    #[test]
    fn a_chosen_file_that_is_asked_about_restores_the_window() {
        let mut f = Fixture::new("panel-restore");
        let path = f.project_file("song.synthlab.json", 72.0);
        let restore = egui::ViewportCommand::Minimized(false);
        for unsaved in [false, true] {
            if unsaved {
                f.set_tempo(99.0);
            }
            f.menu(MenuCommand::OpenProject);
            f.panels.borrow_mut().answers.push(Some(path.clone()));
            f.h.step();
            let sent = &f.h.output().viewport_output[&egui::ViewportId::ROOT].commands;
            assert_eq!(sent.contains(&restore), unsaved, "unsaved {unsaved}: {sent:?}");
            f.h.run_steps(2);
        }
    }

    #[test]
    fn the_project_panels_open_button_asks_too() {
        let mut f = Fixture::new("panel-button-unsaved");
        let path = f.project_file("song.synthlab.json", 72.0);
        make_changes(&mut f);
        f.h.get_by_label(synth_ui::project_menu::PROJECT_BUTTON_LABEL).click();
        f.h.run_steps(3);
        f.h.get_by_label("Open file\u{2026}").click();
        f.h.run_steps(2);
        f.answer(Some(&path));
        assert_kept(&f);
        assert!(asking_about(&f, "song.synthlab.json"));
    }

    #[test]
    fn a_save_that_fails_says_so_and_stays_unsaved() {
        let mut f = Fixture::new("panel-unwritable");
        f.set_tempo(99.0);
        f.menu(MenuCommand::SaveProject);
        let path = f.dir.join("no-such-folder").join("song.synthlab.json");
        f.answer(Some(&path));
        assert!(f.unsaved());
        assert!(f.h.query_all_by_label_contains("Could not write").next().is_some());
    }

    #[test]
    fn export_writes_the_preset_to_the_chosen_file_and_import_reads_it_back() {
        let mut f = Fixture::new("panel-presets");
        let preset = f.h.state().presets.factory()[1].clone();
        {
            let app = f.h.state_mut();
            app.presets.select(&preset.id, &mut app.editor.patch);
        }
        f.h.run_steps(2);
        f.menu(MenuCommand::ExportPreset);
        let request = f.last();
        assert_eq!(request.purpose, PanelPurpose::ExportPreset(preset.id.clone()));
        assert_eq!(request.file_name, Some(format!("{}.json", preset.name)));
        let path = f.dir.join("exported.json");
        f.answer(Some(&path));
        assert!(std::fs::read_to_string(&path).unwrap().contains(&preset.name));

        assert_eq!(f.h.state().presets.user().len(), 0);
        f.menu(MenuCommand::ImportPreset);
        assert_eq!(f.last().purpose, PanelPurpose::ImportPreset);
        f.answer(Some(&path));
        assert_eq!(f.h.state().presets.user().len(), 1);
    }

    #[test]
    fn the_buttons_in_the_window_use_the_panels_too() {
        let mut f = Fixture::new("panel-buttons");
        f.h.get_by_label("Import\u{2026}").click();
        f.h.run_steps(2);
        assert_eq!(f.last().purpose, PanelPurpose::ImportPreset);
        f.answer(None);
        f.h.get_by_label(synth_ui::project_menu::PROJECT_BUTTON_LABEL).click();
        f.h.run_steps(3);
        f.h.get_by_label("Open file\u{2026}").click();
        f.h.run_steps(2);
        assert_eq!(f.last().purpose, PanelPurpose::OpenProject);
    }

    #[test]
    fn a_native_edited_mark_follows_the_unsaved_state_in_place_of_the_title_dot() {
        let mut f = Fixture::new("panel-mark");
        let marks = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&marks);
        f.h.state_mut().use_edited_mark(Box::new(move |edited| sink.borrow_mut().push(edited)));
        f.h.run_steps(2);
        f.set_tempo(99.0);
        assert!(!f.h.state().title.starts_with('\u{2022}'));
        f.menu(MenuCommand::SaveProject);
        f.answer(Some(&f.dir.join("mark.synthlab.json")));
        // Told once per change.
        assert_eq!(*marks.borrow(), [false, true, false]);
    }
}
