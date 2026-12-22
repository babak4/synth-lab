//! Project files the system asks for (plan R8): from Finder (a double click, "Open With", a drop
//! on the Dock icon) and paths on the command line. On macOS the former arrive as Apple events,
//! which `synth-macos` collects. They open as a file chosen in Open does, except that changes not
//! saved to a file are asked about first (`ProjectMenu::open_requested`).

use std::path::PathBuf;

use eframe::egui;
use synth_ui::project_menu::Requested;

use super::SynthLabApp;

/// The files asked for since the last call.
pub type OpenSource = Box<dyn FnMut() -> Vec<PathBuf>>;

impl SynthLabApp {
    /// Asks for files to be opened. There is one project, so the last one wins.
    pub fn open_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        if let Some(path) = paths.into_iter().last() {
            self.open_request = Some(path);
        }
    }

    /// Takes files to open from `source` every frame.
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    pub fn use_open_source(&mut self, source: OpenSource) {
        self.open_source = Some(source);
    }

    /// Takes the files the system asked for, and has a new request draw a frame.
    #[cfg(target_os = "macos")]
    pub fn listen_for_documents(&mut self, documents: synth_macos::OpenDocuments, ctx: &egui::Context) {
        let ctx = ctx.clone();
        documents.wake_with(move || ctx.request_repaint());
        self.use_open_source(Box::new(move || documents.take()));
    }

    /// Opens what was asked for. It waits while a file panel is on screen, as the File menu does:
    /// the panel's answer is about the project behind it.
    pub(super) fn drive_open_requests(&mut self, ctx: &egui::Context) {
        let asked = self.open_source.as_mut().map_or_default(|source| source());
        self.open_files(asked);
        if self.panel.is_some() {
            return;
        }
        let Some(path) = self.open_request.take() else { return };
        // The project, the question or the error must be seen.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        let outcome =
            self.project_menu.open_requested(&path, &mut self.editor.project, &mut self.project_file);
        let did = match outcome {
            Requested::Opened => "opened",
            Requested::Asked => "asking before discarding changes to open",
            Requested::Failed => "could not open",
        };
        eprintln!("synth-lab: {did} {}", path.display());
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Instant;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use synth_core::contracts::Project;
    use synth_core::project_file::serialise_project;
    use synth_ui::panels::PanelPurpose;
    use synth_ui::project_menu::DISCARD_AND_OPEN_LABEL;
    use synth_ui::shell;

    use super::super::{AudioState, SynthLabApp, tests};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = tests::temp_dir(tag);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn project_at(dir: &Path, name: &str, tempo: f64) -> PathBuf {
        let path = dir.join(name);
        let project = Project { tempo, ..Project::default() };
        std::fs::write(&path, serialise_project(&project, "2026-05-05T10:00:00.000Z")).unwrap();
        path
    }

    /// As eframe runs the app, `logic` before each frame. Audio counts as on, so that no test
    /// opens a device.
    fn harness(mut app: SynthLabApp) -> Harness<'static, SynthLabApp> {
        app.app.set_audio(AudioState::On);
        Harness::builder().with_size(shell::DEFAULT_WINDOW_SIZE).build_ui_state(
            |ui, app: &mut SynthLabApp| {
                app.background(&ui.ctx().clone());
                app.frame(ui);
            },
            app,
        )
    }

    fn tempo(h: &Harness<'_, SynthLabApp>) -> f64 {
        h.state().editor.project.project().tempo
    }

    #[test]
    fn a_file_requested_at_launch_wins_over_the_restored_autosave() {
        let dir = temp_dir("app-open-launch");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        {
            let mut before = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
            before.run_steps(2);
            before.state_mut().editor.project.set_tempo(97.0);
            eframe::App::on_exit(before.state_mut());
        }
        let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
        app.open_files([path.clone()]);
        let mut h = harness(app);
        h.run_steps(3);
        assert_eq!(tempo(&h), 72.0);
        assert_eq!(h.state().project_menu.file(), Some(path.as_path()));
        // It is the working copy from now on.
        let app = h.state_mut();
        app.persistence.flush(&app.editor.project, Instant::now());
        assert_eq!(synth_state::persistence::read_saved(&dir).unwrap().tempo, 72.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_requested_while_running_asks_before_discarding_changes() {
        let dir = temp_dir("app-open-running");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let requests = Rc::new(RefCell::new(Vec::new()));
        let source = Rc::clone(&requests);
        let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
        app.use_open_source(Box::new(move || std::mem::take(&mut *source.borrow_mut())));
        let mut h = harness(app);
        h.run_steps(2);
        h.state_mut().editor.project.set_tempo(99.0);
        requests.borrow_mut().push(path.clone());
        h.run_steps(3);
        assert_eq!(tempo(&h), 99.0);
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(3);
        assert_eq!(tempo(&h), 72.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn of_several_files_requested_together_the_last_one_opens() {
        let dir = temp_dir("app-open-several");
        let paths =
            [project_at(&dir, "one.synthlab.json", 61.0), project_at(&dir, "two.synthlab.json", 62.0)];
        let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
        app.open_files(paths.clone());
        let mut h = harness(app);
        h.run_steps(3);
        assert_eq!(tempo(&h), 62.0);
        assert_eq!(h.state().project_menu.file(), Some(paths[1].as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_requested_file_waits_for_the_file_panel_to_be_answered() {
        let dir = temp_dir("app-open-panel");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.run_steps(2);
        h.state_mut().panel = Some((PanelPurpose::OpenProject, Box::pin(std::future::pending())));
        h.state_mut().open_files([path]);
        h.run_steps(3);
        assert_eq!(tempo(&h), Project::default().tempo);
        // Cancelled.
        h.state_mut().panel = Some((PanelPurpose::OpenProject, Box::pin(std::future::ready(None))));
        h.run_steps(3);
        assert_eq!(tempo(&h), 72.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_requested_file_says_why() {
        let dir = temp_dir("app-open-unreadable");
        let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
        app.open_files([dir.join("gone.synthlab.json")]);
        let mut h = harness(app);
        h.run_steps(3);
        assert!(h.query_all_by_label_contains("Could not read").next().is_some());
        assert_eq!(h.state().project_menu.file(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
