//! The project menu (ports `src/ui/ProjectMenu.tsx`, plan R7.5 and T5.7): a Project button with a
//! panel for the project name, New project (asking first when there are changes not saved to a
//! file), Open, Save and Save as, and the autosave status beside it. The File menu's New, Open,
//! Save and Save as come here through [`ProjectMenu::command`].
//!
//! The project lives in [`ProjectStore`]; [`ProjectFileStore`] turns it into file text and back and
//! knows whether it is saved. This module holds what the menu is in the middle of and the file the
//! project was last opened from or saved to, which Save writes again.
//!
//! Every file the user asks to open (File > Open, the panel's Open button, a drop on the window,
//! Finder, the command line) goes through [`ProjectMenu::open_requested`], which asks first when
//! there are changes not saved to a file.
//!
//! Where the app has native panels ([`ProjectMenu::use_panels`]), Open and Save as ask for one
//! (see [`crate::panels`]); elsewhere they take a typed path. A `.synthlab.json` file dropped on
//! the window needs neither. The title is [`window_title`]; the file association comes with the
//! bundle (R8.1).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Align2, Context, EventFilter, Id, Key, Modifiers, RichText, TextEdit, Ui, Window, vec2};
use synth_state::project_file_store::PROJECT_NAME_MAX;
use synth_state::{
    Message, MessageKind, Persistence, ProjectFileStore, ProjectStore, SaveStatus, write_atomic,
};

use crate::kit;
use crate::panels::{PanelPurpose, PanelRequest, PanelSlot};
use crate::presets::expand_home;
use crate::theme;

/// The accessible name of the Project button and its panel.
pub const PROJECT_BUTTON_LABEL: &str = "Project";
/// The accessible name of the project name field.
pub const PROJECT_NAME_LABEL: &str = "Project name";
/// The widest the autosave notice is shown; the rest of it shows on hover.
const NOTICE_WIDTH: f32 = 80.0;
/// The accessible name of the autosave status by the button.
pub const AUTOSAVE_STATUS_LABEL: &str = "Autosave status";
/// The accessible name of the path field in Open.
pub const OPEN_FIELD_LABEL: &str = "Open a project file";
/// The accessible name of the path field in Save as.
pub const SAVE_FIELD_LABEL: &str = "Save project to file";
/// The accessible name of the button that lets a file replace unsaved changes.
pub const DISCARD_AND_OPEN_LABEL: &str = "Discard and open";

const FIELD_WIDTH: f32 = 320.0;

/// The File menu's project items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectCommand {
    New,
    Open,
    Save,
    SaveAs,
}

/// What became of a file asked to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requested {
    Opened,
    /// There are changes not saved to a file, so the Project panel asks first.
    Asked,
    /// It could not be read or is not a project; the Project panel says why.
    Failed,
}

/// What the Project panel is asking before it discards changes not saved to a file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Question {
    New,
    Open(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Dialog {
    Open { path: String },
    SaveAs { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    TogglePanel,
    ClosePanel,
    Rename(String),
    Command(ProjectCommand),
    ConfirmNew,
    ConfirmOpen(PathBuf),
    CancelQuestion,
    DismissNotice,
    Submit,
    CancelDialog,
}

/// The project menu's UI state. Draw it with [`ProjectMenu::show`] in the top bar.
#[derive(Debug, Default)]
pub struct ProjectMenu {
    panel_open: bool,
    question: Option<Question>,
    /// The name as typed; an empty name is not committed and reverts when the field loses focus.
    name_draft: Option<String>,
    dialog: Option<Dialog>,
    focus_field: bool,
    /// Where the app has native panels, Open and Save as ask for one instead of showing `dialog`.
    panels: PanelSlot,
    /// The file the project was last opened from or saved to; Save writes it again.
    file: Option<PathBuf>,
    /// A message of the menu's own (a file that could not be read or written), shown until the
    /// file store's message changes.
    notice: Option<(Message, u64)>,
}

impl ProjectMenu {
    pub fn new() -> Self {
        Self::default()
    }

    /// The file Save writes to, once the project was opened from or saved to one.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Has Open and Save as ask for native panels, which the app shows.
    pub fn use_panels(&mut self) {
        self.panels.use_native();
    }

    /// The panel asked for since the last call.
    pub fn take_panel_request(&mut self) -> Option<PanelRequest> {
        self.panels.take()
    }

    /// Whether the panel or a dialog is open.
    pub fn is_open(&self) -> bool {
        self.panel_open || self.dialog.is_some()
    }

    /// Whether it is waiting for an answer before discarding unsaved changes.
    pub fn is_asking(&self) -> bool {
        self.question.is_some()
    }

    /// Runs a File menu item. New asks first when there are unsaved changes; Save without a file
    /// opens Save as.
    pub fn command(
        &mut self,
        command: ProjectCommand,
        project: &mut ProjectStore,
        file: &mut ProjectFileStore,
    ) {
        match command {
            // Only the question's own button discards: a second New asks again.
            ProjectCommand::New => {
                if file.has_unsaved_changes(project) {
                    self.panel_open = true;
                    self.question = Some(Question::New);
                } else {
                    self.start_new(project, file);
                }
            }
            ProjectCommand::Open => {
                let dir =
                    self.file.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(documents_dir);
                if self.panels.is_native() {
                    self.panels.ask(PanelRequest {
                        purpose: PanelPurpose::OpenProject,
                        directory: dir,
                        file_name: None,
                    });
                } else {
                    self.open_dialog(Dialog::Open {
                        path: dir.map_or_else(String::new, |d| path_text(&d) + "/"),
                    });
                }
            }
            ProjectCommand::Save => match self.file.clone() {
                Some(path) => {
                    self.save_file(&path, project, file);
                }
                None => self.command(ProjectCommand::SaveAs, project, file),
            },
            ProjectCommand::SaveAs => {
                let name = synth_core::project_file::project_file_name(&project.project().name);
                let dir =
                    self.file.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(documents_dir);
                if self.panels.is_native() {
                    self.panels.ask(PanelRequest {
                        purpose: PanelPurpose::SaveProject,
                        directory: dir,
                        file_name: Some(name),
                    });
                } else {
                    let path = dir.map_or_else(|| PathBuf::from(&name), |d| d.join(&name));
                    self.open_dialog(Dialog::SaveAs { path: path_text(&path) });
                }
            }
        }
    }

    fn start_new(&mut self, project: &mut ProjectStore, file: &mut ProjectFileStore) {
        self.question = None;
        self.file = None;
        self.notice = None;
        file.new_project(project);
    }

    /// Draws the button, the autosave status and the panel or dialog, and applies what the user did.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        project: &mut ProjectStore,
        file: &mut ProjectFileStore,
        persistence: &mut Persistence,
    ) {
        let mut actions = Vec::new();
        ui.horizontal(|ui| self.bar(ui, persistence, &mut actions));
        self.panel(ui.ctx(), project, file, &mut actions);
        self.dialog_window(ui.ctx(), &mut actions);
        for action in actions {
            self.apply(action, project, file, persistence);
        }
    }

    /// Opens any `.synthlab.json` file dropped on the window this frame, as
    /// [`ProjectMenu::open_requested`] does. Call it once per frame.
    pub fn handle_dropped_files(
        &mut self,
        ctx: &Context,
        project: &mut ProjectStore,
        file: &mut ProjectFileStore,
    ) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let location = f.path();
            let name = location.file_name().map_or_default(|n| n.to_string_lossy().to_lowercase());
            if !name.ends_with(".synthlab.json") {
                continue;
            }
            self.open_requested(location, project, file);
        }
    }

    /// Opens the project file at `path`; every way of opening one comes here. With changes not
    /// saved to a file, the Project panel asks first, as New project does: only the question's
    /// button then opens it, and a later file takes its place.
    pub fn open_requested(
        &mut self,
        path: &Path,
        project: &mut ProjectStore,
        file: &mut ProjectFileStore,
    ) -> Requested {
        if file.has_unsaved_changes(project) {
            // The question takes the typed-path dialog's place. Save as stays: saving answers it.
            if matches!(self.dialog, Some(Dialog::Open { .. })) {
                self.dialog = None;
            }
            self.panel_open = true;
            self.question = Some(Question::Open(path.to_path_buf()));
            return Requested::Asked;
        }
        self.question = None;
        if self.open_file(path, project, file) { Requested::Opened } else { Requested::Failed }
    }

    fn open_dialog(&mut self, dialog: Dialog) {
        self.dialog = Some(dialog);
        self.focus_field = true;
    }

    fn bar(&mut self, ui: &mut Ui, persistence: &Persistence, actions: &mut Vec<Action>) {
        // The status goes under the button, so the top bar fits on one row.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = theme::space::XS;
            self.status_lines(ui, persistence, actions);
        });
    }

    fn status_lines(&mut self, ui: &mut Ui, persistence: &Persistence, actions: &mut Vec<Action>) {
        let button = ui.selectable_label(self.panel_open, PROJECT_BUTTON_LABEL);
        if button.clicked() {
            actions.push(Action::TogglePanel);
        }
        let p = theme::palette(ui.ctx());
        let (text, colour) = match persistence.status() {
            SaveStatus::Idle => ("", p.text_muted),
            SaveStatus::Saving => ("Saving\u{2026}", p.text_muted),
            SaveStatus::Saved => ("Saved", p.text_muted),
            SaveStatus::Error => ("Could not save", p.danger),
        };
        kit::status_text(ui, AUTOSAVE_STATUS_LABEL, RichText::new(text).small().color(colour), None);
        if let Some(notice) = persistence.notice() {
            ui.horizontal(|ui| {
                let text = RichText::new(notice).small().color(p.danger);
                let shown = kit::short_label(ui, text, NOTICE_WIDTH);
                kit::live_polite(ui, &shown);
                if ui.small_button("\u{d7}").accessible_name("Dismiss project notice").clicked() {
                    actions.push(Action::DismissNotice);
                }
            });
        }
    }

    fn panel(
        &mut self,
        ctx: &Context,
        project: &ProjectStore,
        file: &ProjectFileStore,
        actions: &mut Vec<Action>,
    ) {
        if !self.panel_open {
            return;
        }
        let unsaved = file.has_unsaved_changes(project);
        let message = self.visible_message(file).cloned();
        Window::new(PROJECT_BUTTON_LABEL)
            .id(Id::unique("synth-ui::project_menu::panel"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::LEFT_TOP, vec2(16.0, 64.0))
            .show(ctx, |ui| {
                // Esc closes the panel and is taken, so the keyboard player does not also panic.
                if self.dialog.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    actions.push(Action::ClosePanel);
                }
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let mut text = self.name_draft.clone().unwrap_or_else(|| project.project().name.clone());
                    let field = ui
                        .add(
                            TextEdit::singleline(&mut text)
                                .id(Id::unique("synth-ui::project_menu::name"))
                                .char_limit(PROJECT_NAME_MAX)
                                .desired_width(220.0),
                        )
                        .accessible_name(PROJECT_NAME_LABEL);
                    if field.changed() {
                        actions.push(Action::Rename(text));
                    }
                    if field.lost_focus() {
                        self.name_draft = None;
                    }
                });
                ui.label(if unsaved {
                    "Changes not saved to a file"
                } else {
                    "No unsaved changes to a file"
                });
                ui.horizontal(|ui| {
                    if ui.button("New project").clicked() {
                        actions.push(Action::Command(ProjectCommand::New));
                    }
                    if ui.button("Open file\u{2026}").clicked() {
                        actions.push(Action::Command(ProjectCommand::Open));
                    }
                    if ui.button("Save file").clicked() {
                        actions.push(Action::Command(ProjectCommand::Save));
                    }
                    if ui.button("Save as\u{2026}").clicked() {
                        actions.push(Action::Command(ProjectCommand::SaveAs));
                    }
                });
                if let Some(question) = &self.question {
                    // Each question has its own widget ids, so that one replacing another does
                    // not inherit the keyboard focus, which Enter would then answer it with.
                    ui.push_id(question, |ui| question_group(ui, question, actions));
                }
                if let Some(m) = message {
                    let p = theme::palette(ui.ctx());
                    let colour = if m.kind == MessageKind::Error { p.danger } else { p.text_muted };
                    let shown = ui.label(RichText::new(m.text).color(colour));
                    kit::live_polite(ui, &shown);
                }
                if ui.button("Close").clicked() {
                    actions.push(Action::ClosePanel);
                }
            });
    }

    fn dialog_window(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let Some(dialog) = &mut self.dialog else { return };
        let (title, field_label, submit, text) = match dialog {
            Dialog::Open { path } => ("Open project", OPEN_FIELD_LABEL, "Open", path),
            Dialog::SaveAs { path } => ("Save project as", SAVE_FIELD_LABEL, "Save", path),
        };
        let field_id = Id::unique("synth-ui::project_menu::field");
        let focus_field = std::mem::take(&mut self.focus_field);
        Window::new(title)
            .id(Id::unique("synth-ui::project_menu::dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 64.0))
            .show(ctx, |ui| {
                let escape = ui.memory(|m| m.has_focus(field_id))
                    && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                ui.horizontal(|ui| {
                    ui.label("File");
                    let field = ui
                        .add(TextEdit::singleline(text).id(field_id).desired_width(FIELD_WIDTH).event_filter(
                            EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                escape: true,
                                ..Default::default()
                            },
                        ))
                        .accessible_name(field_label);
                    if focus_field {
                        field.request_focus();
                    }
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        actions.push(Action::Submit);
                    }
                });
                if submit == "Open" {
                    ui.label(
                        RichText::new("You can also drop a .synthlab.json file on the window.")
                            .small()
                            .weak(),
                    );
                }
                ui.horizontal(|ui| {
                    if ui.button(submit).clicked() {
                        actions.push(Action::Submit);
                    }
                    if ui.button("Cancel").clicked() || escape {
                        actions.push(Action::CancelDialog);
                    }
                });
            });
    }

    fn apply(
        &mut self,
        action: Action,
        project: &mut ProjectStore,
        file: &mut ProjectFileStore,
        persistence: &mut Persistence,
    ) {
        match action {
            Action::TogglePanel => {
                self.panel_open = !self.panel_open;
                self.question = None;
            }
            Action::ClosePanel => {
                self.panel_open = false;
                self.question = None;
            }
            Action::Rename(name) => {
                if !name.trim().is_empty() {
                    file.rename(project, &name);
                }
                self.name_draft = Some(name);
            }
            Action::Command(c) => self.command(c, project, file),
            Action::ConfirmNew => self.start_new(project, file),
            Action::ConfirmOpen(path) => {
                self.question = None;
                self.open_file(&path, project, file);
            }
            Action::CancelQuestion => self.question = None,
            Action::DismissNotice => persistence.dismiss_notice(),
            Action::CancelDialog => self.dialog = None,
            Action::Submit => self.submit(project, file),
        }
    }

    fn submit(&mut self, project: &mut ProjectStore, file: &mut ProjectFileStore) {
        let Some(dialog) = self.dialog.clone() else { return };
        let done = match dialog {
            Dialog::Open { path } => self.open_typed(&expand_home(&path), project, file),
            Dialog::SaveAs { path } => self.save_file(&expand_home(&path), project, file),
        };
        if done {
            self.dialog = None;
        }
    }

    /// Opens the path typed in Open. True when the dialog is done with. A path that names no file
    /// has nothing to ask about: the panel says so and the dialog keeps the text to correct.
    fn open_typed(&mut self, path: &Path, project: &mut ProjectStore, file: &mut ProjectFileStore) -> bool {
        if !path.is_file() {
            self.set_notice(file, read_error(path));
            self.panel_open = true;
            return false;
        }
        self.open_requested(path, project, file) != Requested::Failed
    }

    /// Opens the project file at `path` whatever is unsaved. A file that cannot be read or is not
    /// a project changes nothing, and the Project panel opens to say why.
    fn open_file(&mut self, path: &Path, project: &mut ProjectStore, file: &mut ProjectFileStore) -> bool {
        let opened = if let Ok(text) = std::fs::read_to_string(path) {
            self.notice = None;
            file.open_text(project, &text)
        } else {
            self.set_notice(file, read_error(path));
            false
        };
        if opened {
            self.file = Some(path.to_path_buf());
            self.question = None;
        } else {
            self.panel_open = true;
        }
        opened
    }

    /// Writes the project to `path`, whole or not at all. True when written; the project then
    /// counts as saved, and there is nothing left to ask about. When it cannot be written, the
    /// Project panel opens to say why.
    pub fn save_file(&mut self, path: &Path, project: &ProjectStore, file: &mut ProjectFileStore) -> bool {
        let saved_at = iso_timestamp(SystemTime::now());
        let text = synth_core::project_file::serialise_project(project.project(), &saved_at);
        // A link is followed, so that the rename replaces the file and not the link.
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        match write_atomic(&target, text.as_bytes()) {
            Ok(()) => {
                self.question = None;
                // Marks the project saved; the menu's notice names the real path.
                let _ = file.save_to_file(project, &saved_at);
                self.set_notice(file, Message::info(format!("Saved to {}.", path.display())));
                self.file = Some(path.to_path_buf());
                true
            }
            Err(e) => {
                self.set_notice(file, Message::error(format!("Could not write {} ({e}).", path.display())));
                self.panel_open = true;
                false
            }
        }
    }

    fn visible_message<'a>(&'a self, file: &'a ProjectFileStore) -> Option<&'a Message> {
        match &self.notice {
            Some((m, revision)) if *revision == file.revision() => Some(m),
            _ => file.message(),
        }
    }

    fn set_notice(&mut self, file: &ProjectFileStore, message: Message) {
        self.notice = Some((message, file.revision()));
    }
}

/// The question before changes not saved to a file are discarded, with its two answers.
fn question_group(ui: &mut Ui, question: &Question, actions: &mut Vec<Action>) {
    let (text, answer, action) = match question {
        Question::New => (
            "Discard the changes that are not saved to a file?".to_owned(),
            "Start new project",
            Action::ConfirmNew,
        ),
        Question::Open(path) => (
            format!(
                "Discard the changes that are not saved to a file and open {}?",
                file_and_folder(path, std::env::var_os("HOME").as_deref().map(Path::new))
            ),
            DISCARD_AND_OPEN_LABEL,
            Action::ConfirmOpen(path.clone()),
        ),
    };
    ui.group(|ui| {
        ui.label(text);
        ui.horizontal(|ui| {
            if ui.button(answer).clicked() {
                actions.push(action);
            }
            if ui.button("Cancel").clicked() {
                actions.push(Action::CancelQuestion);
            }
        });
    });
}

/// `path` as "name from folder", so that files of the same name read differently. A folder under
/// `home` starts with `~`.
fn file_and_folder(path: &Path, home: Option<&Path>) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return name.into_owned();
    };
    let folder = match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    };
    format!("{name} from {folder}")
}

/// The window title: the project name. With `dot`, for windows that have no "document edited"
/// mark of their own, a leading dot shows changes not saved to a file.
pub fn window_title(project: &ProjectStore, file: &ProjectFileStore, dot: bool) -> String {
    let name = &project.project().name;
    if dot && file.has_unsaved_changes(project) {
        format!("\u{2022} {name} \u{2013} Synth Lab")
    } else {
        format!("{name} \u{2013} Synth Lab")
    }
}

fn read_error(path: &Path) -> Message {
    Message::error(format!("Could not read {}. Nothing was changed.", path.display()))
}

fn documents_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join("Documents"))
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `time` as an ISO 8601 UTC timestamp with milliseconds, like JavaScript's `toISOString()`.
pub fn iso_timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days.cast_signed() + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        since.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use egui::DroppedFile;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use synth_core::contracts::Project;

    use super::*;

    struct State {
        menu: ProjectMenu,
        project: ProjectStore,
        file: ProjectFileStore,
        persistence: Persistence,
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synth-ui-project-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn harness(dir: &Path) -> Harness<'static, State> {
        let project = ProjectStore::new(Project::default());
        let file = ProjectFileStore::new(&project);
        let state = State { menu: ProjectMenu::new(), project, file, persistence: Persistence::new(dir) };
        Harness::builder().with_size(vec2(1000.0, 600.0)).build_ui_state(
            |ui, s: &mut State| {
                s.menu.handle_dropped_files(ui.ctx(), &mut s.project, &mut s.file);
                s.menu.show(ui, &mut s.project, &mut s.file, &mut s.persistence);
            },
            state,
        )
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

    fn drop_on(h: &mut Harness<'static, State>, path: PathBuf) {
        h.input_mut().dropped_files.push(Arc::new(Dropped(path)));
        h.run_steps(3);
    }

    #[test]
    fn a_dropped_project_file_opens() {
        let dir = temp_dir("drop");
        let mut h = harness(&dir);
        let path = dir.join("song.synthlab.json");
        let project = Project { tempo: 72.0, ..Project::default() };
        let text = synth_core::project_file::serialise_project(&project, "2026-05-05T10:00:00.000Z");
        std::fs::write(&path, text).unwrap();
        drop_on(&mut h, path.clone());
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(!h.state().menu.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn question_shown(h: &Harness<'static, State>, name: &str) -> bool {
        h.query_all_by_label_contains(&format!("open {name} from ")).next().is_some()
    }

    /// Work at tempo 99 that is not in the file last saved to, `current.synthlab.json`.
    fn unsaved_work(dir: &Path) -> (Harness<'static, State>, PathBuf) {
        let mut h = harness(dir);
        let current = dir.join("current.synthlab.json");
        let s = h.state_mut();
        assert!(s.menu.save_file(&current, &s.project, &mut s.file));
        s.project.set_tempo(99.0);
        h.run_steps(2);
        (h, current)
    }

    /// Nothing was opened: the work, where Save writes it, and the history it belongs to remain.
    fn assert_kept(h: &Harness<'static, State>, current: &Path, generation: u64) {
        let s = h.state();
        assert_eq!(s.project.project().tempo, 99.0);
        assert_eq!(s.menu.file(), Some(current));
        assert_eq!(s.project.load_generation(), generation);
        assert!(s.file.has_unsaved_changes(&s.project));
    }

    #[test]
    fn a_dropped_file_asks_before_discarding_unsaved_changes() {
        let dir = temp_dir("drop-unsaved");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        drop_on(&mut h, path.clone());
        assert_kept(&h, &current, generation);
        assert!(question_shown(&h, "song.synthlab.json"));

        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert_kept(&h, &current, generation);
        assert!(!h.state().menu.is_asking());

        drop_on(&mut h, path.clone());
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(!h.state().menu.is_asking());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_again_never_confirms_and_a_later_file_replaces_the_pending_one() {
        let dir = temp_dir("drop-again");
        let first = project_at(&dir, "first.synthlab.json", 72.0);
        let second = project_at(&dir, "second.synthlab.json", 64.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        drop_on(&mut h, first.clone());
        drop_on(&mut h, first);
        assert_kept(&h, &current, generation);
        drop_on(&mut h, second.clone());
        assert_kept(&h, &current, generation);
        assert!(question_shown(&h, "second.synthlab.json"));
        assert!(!question_shown(&h, "first.synthlab.json"));
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 64.0);
        assert_eq!(h.state().menu.file(), Some(second.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_successful_save_withdraws_the_question_about_a_dropped_file() {
        let dir = temp_dir("drop-then-save");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        drop_on(&mut h, path);
        let s = h.state_mut();
        s.menu.command(ProjectCommand::Save, &mut s.project, &mut s.file);
        h.run_steps(2);
        assert!(!h.state().menu.is_asking());
        assert!(h.query_by_label(DISCARD_AND_OPEN_LABEL).is_none());
        assert_eq!(h.state().project.project().tempo, 99.0);
        assert_eq!(h.state().menu.file(), Some(current.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gives `button` the keyboard focus, as Tab does.
    fn focus(h: &mut Harness<'static, State>, button: &str) {
        h.get_by_label(button).focus();
        h.run_steps(2);
    }

    fn press_enter(h: &mut Harness<'static, State>) {
        h.key_press(Key::Enter);
        h.run_steps(3);
    }

    /// The questions' buttons are only safe to focus if a later question does not inherit it.
    #[test]
    fn enter_on_a_focused_answer_confirms_its_own_question() {
        let dir = temp_dir("focus-own");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, _) = unsaved_work(&dir);
        drop_on(&mut h, path);
        focus(&mut h, DISCARD_AND_OPEN_LABEL);
        press_enter(&mut h);
        assert_eq!(h.state().project.project().tempo, 72.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_replacing_the_new_project_question_does_not_take_its_focus() {
        let dir = temp_dir("focus-new-then-drop");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        let s = h.state_mut();
        s.menu.command(ProjectCommand::New, &mut s.project, &mut s.file);
        h.run_steps(3);
        focus(&mut h, "Start new project");
        drop_on(&mut h, path);
        press_enter(&mut h);
        assert_kept(&h, &current, generation);
        assert!(question_shown(&h, "song.synthlab.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_project_replacing_a_file_question_does_not_take_its_focus() {
        let dir = temp_dir("focus-drop-then-new");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        drop_on(&mut h, path);
        focus(&mut h, DISCARD_AND_OPEN_LABEL);
        let s = h.state_mut();
        s.menu.command(ProjectCommand::New, &mut s.project, &mut s.file);
        h.run_steps(3);
        press_enter(&mut h);
        assert_kept(&h, &current, generation);
        h.get_by_label("Start new project");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_later_file_does_not_take_the_focus_of_the_one_it_replaces() {
        let dir = temp_dir("focus-drop-then-drop");
        let first = project_at(&dir, "first.synthlab.json", 72.0);
        let second = project_at(&dir, "second.synthlab.json", 64.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        drop_on(&mut h, first);
        focus(&mut h, DISCARD_AND_OPEN_LABEL);
        drop_on(&mut h, second);
        press_enter(&mut h);
        assert_kept(&h, &current, generation);
        assert!(question_shown(&h, "second.synthlab.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_question_tells_apart_files_of_the_same_name() {
        let dir = temp_dir("same-name");
        let (mut h, _) = unsaved_work(&dir);
        for folder in ["monday", "tuesday"] {
            let folder = dir.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            drop_on(&mut h, project_at(&folder, "song.synthlab.json", 72.0));
            let shown = format!("open song.synthlab.json from {}?", folder.display());
            assert!(h.query_all_by_label_contains(&shown).next().is_some(), "{shown}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_under_home_is_named_from_the_tilde() {
        let home = Path::new("/Users/someone");
        for (path, shown) in [
            ("/Users/someone/Music/song.synthlab.json", "song.synthlab.json from ~/Music"),
            ("/Users/someone/song.synthlab.json", "song.synthlab.json from ~"),
            ("/Volumes/usb/song.synthlab.json", "song.synthlab.json from /Volumes/usb"),
            ("song.synthlab.json", "song.synthlab.json"),
        ] {
            assert_eq!(file_and_folder(Path::new(path), Some(home)), shown);
        }
    }

    #[test]
    fn a_file_gone_before_the_answer_keeps_the_work_and_says_so() {
        let dir = temp_dir("gone-before-answer");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        drop_on(&mut h, path.clone());
        std::fs::remove_file(&path).unwrap();
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(3);
        assert_kept(&h, &current, generation);
        assert!(h.query_all_by_label_contains("Could not read").next().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs File > Open without native panels, types `path` and presses Open.
    fn open_typed(h: &mut Harness<'static, State>, path: &Path) {
        let s = h.state_mut();
        s.menu.command(ProjectCommand::Open, &mut s.project, &mut s.file);
        s.menu.dialog = Some(Dialog::Open { path: path_text(path) });
        h.run_steps(2);
        h.get_by_label("Open").click();
        h.run_steps(3);
    }

    #[test]
    fn a_typed_path_asks_before_discarding_unsaved_changes() {
        let dir = temp_dir("typed-unsaved");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        open_typed(&mut h, &path);
        assert_kept(&h, &current, generation);
        assert!(h.state().menu.dialog.is_none(), "the question takes its place");
        assert!(question_shown(&h, "song.synthlab.json"));

        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert_kept(&h, &current, generation);
        assert!(!h.state().menu.is_asking());

        open_typed(&mut h, &path);
        open_typed(&mut h, &path);
        assert_kept(&h, &current, generation);
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_typed_path_opens_at_once_when_nothing_is_unsaved() {
        let dir = temp_dir("typed-clean");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let mut h = harness(&dir);
        open_typed(&mut h, &path);
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(!h.state().menu.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// There is nothing to discard anything for, and the text stays to be corrected.
    #[test]
    fn a_typed_path_that_names_no_file_asks_nothing_and_keeps_the_dialog() {
        let dir = temp_dir("typed-missing");
        let (mut h, current) = unsaved_work(&dir);
        let generation = h.state().project.load_generation();
        for path in [dir.join("gone.synthlab.json"), dir.clone()] {
            open_typed(&mut h, &path);
            assert_kept(&h, &current, generation);
            assert!(!h.state().menu.is_asking(), "{}", path.display());
            assert!(h.state().menu.dialog.is_some());
            assert!(h.query_all_by_label_contains("Could not read").next().is_some());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_unreadable_project_file_opens_the_panel_to_say_why() {
        let dir = temp_dir("drop-bad");
        let bad = dir.join("bad.synthlab.json");
        std::fs::write(&bad, "{ not json").unwrap();
        for (path, says) in
            [(bad, "Could not open this file"), (dir.join("gone.synthlab.json"), "Could not read")]
        {
            let mut h = harness(&dir);
            drop_on(&mut h, path.clone());
            assert_eq!(h.state().menu.file(), None);
            assert!(h.query_all_by_label_contains(says).next().is_some(), "{says}");

            // With unsaved changes the question comes first; the file is only read on its answer.
            let mut h = harness(&dir);
            h.state_mut().project.set_tempo(99.0);
            drop_on(&mut h, path);
            h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
            h.run_steps(2);
            assert_eq!(h.state().project.project().tempo, 99.0);
            assert_eq!(h.state().menu.file(), None);
            assert!(h.query_all_by_label_contains(says).next().is_some(), "{says}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn project_at(dir: &Path, name: &str, tempo: f64) -> PathBuf {
        let path = dir.join(name);
        let project = Project { tempo, ..Project::default() };
        let text = synth_core::project_file::serialise_project(&project, "2026-05-05T10:00:00.000Z");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn request(h: &mut Harness<'static, State>, path: &Path) -> Requested {
        let s = h.state_mut();
        let outcome = s.menu.open_requested(path, &mut s.project, &mut s.file);
        h.run_steps(3);
        outcome
    }

    #[test]
    fn a_requested_file_opens_at_once_when_nothing_is_unsaved() {
        let dir = temp_dir("request");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let mut h = harness(&dir);
        assert_eq!(request(&mut h, &path), Requested::Opened);
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(!h.state().menu.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_requested_file_asks_before_discarding_unsaved_changes() {
        let dir = temp_dir("request-unsaved");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(99.0);
        assert_eq!(request(&mut h, &path), Requested::Asked);
        assert_eq!(h.state().project.project().tempo, 99.0);
        assert!(h.query_all_by_label_contains("open song.synthlab.json from ").next().is_some());

        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 99.0);
        assert_eq!(h.state().menu.file(), None);
        assert!(h.query_by_label(DISCARD_AND_OPEN_LABEL).is_none());

        request(&mut h, &path);
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 72.0);
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(h.query_by_label(DISCARD_AND_OPEN_LABEL).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_requested_file_that_cannot_be_read_says_why_and_changes_nothing() {
        let dir = temp_dir("request-bad");
        let mut h = harness(&dir);
        assert_eq!(request(&mut h, &dir.join("gone.synthlab.json")), Requested::Failed);
        assert_eq!(h.state().menu.file(), None);
        assert!(h.query_all_by_label_contains("Could not read").next().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_project_replaces_the_question_about_a_requested_file() {
        let dir = temp_dir("request-then-new");
        let path = project_at(&dir, "song.synthlab.json", 72.0);
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(99.0);
        request(&mut h, &path);
        h.get_by_label("New project").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 99.0, "New asks about itself first");
        assert!(h.query_by_label(DISCARD_AND_OPEN_LABEL).is_none());
        h.get_by_label("Start new project").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, Project::default().tempo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_file_replaces_the_question_about_a_requested_one() {
        let dir = temp_dir("request-then-drop");
        let asked = project_at(&dir, "asked.synthlab.json", 72.0);
        let dropped = project_at(&dir, "dropped.synthlab.json", 64.0);
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(99.0);
        request(&mut h, &asked);
        drop_on(&mut h, dropped);
        assert_eq!(h.state().project.project().tempo, 99.0);
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 64.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_iso_timestamps_like_javascript() {
        assert_eq!(iso_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let t = UNIX_EPOCH + Duration::from_millis(1_778_000_000_123);
        assert_eq!(iso_timestamp(t), "2026-05-05T16:53:20.123Z");
        let leap = UNIX_EPOCH + Duration::from_hours(264_384);
        assert_eq!(iso_timestamp(leap), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn the_title_marks_unsaved_changes() {
        let mut project = ProjectStore::new(Project::default());
        let file = ProjectFileStore::new(&project);
        assert!(!window_title(&project, &file, true).starts_with('\u{2022}'));
        project.set_tempo(90.0);
        assert!(window_title(&project, &file, true).starts_with('\u{2022}'));
        assert!(!window_title(&project, &file, false).starts_with('\u{2022}'));
    }

    #[test]
    fn new_project_asks_first_when_there_are_unsaved_changes() {
        let dir = temp_dir("new");
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(90.0);
        h.get_by_label(PROJECT_BUTTON_LABEL).click();
        h.run_steps(2);
        h.run_steps(1);
        assert!(h.query_all_by_value("Changes not saved to a file").next().is_some());
        h.get_by_label("New project").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 90.0);
        h.get_by_label("Start new project").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, Project::default().tempo);
        assert!(!h.state().file.has_unsaved_changes(&h.state().project));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn command(h: &mut Harness<'_, State>, command: ProjectCommand) {
        let s = h.state_mut();
        s.menu.command(command, &mut s.project, &mut s.file);
    }

    #[test]
    fn a_second_new_while_the_question_shows_discards_nothing() {
        let dir = temp_dir("new-twice");
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(90.0);
        // Two in a row with no frame between, as two menu clicks while minimised.
        command(&mut h, ProjectCommand::New);
        command(&mut h, ProjectCommand::New);
        assert_eq!(h.state().project.project().tempo, 90.0);
        h.run_steps(2);
        command(&mut h, ProjectCommand::New);
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 90.0);
        assert!(h.state().menu.is_asking());
        h.get_by_label("Start new project").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, Project::default().tempo);
        assert!(!h.state().menu.is_asking());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_without_unsaved_changes_does_not_ask() {
        let dir = temp_dir("new-saved");
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(90.0);
        let path = dir.join("song.synthlab.json");
        {
            let s = h.state_mut();
            assert!(s.menu.save_file(&path, &s.project, &mut s.file));
        }
        command(&mut h, ProjectCommand::New);
        assert!(!h.state().menu.is_asking());
        assert_eq!(h.state().project.project().tempo, Project::default().tempo);
        assert_eq!(h.state().menu.file(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_successful_save_withdraws_the_question() {
        let dir = temp_dir("new-then-save");
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(90.0);
        command(&mut h, ProjectCommand::New);
        let path = dir.join("song.synthlab.json");
        {
            let s = h.state_mut();
            // A save that fails keeps it.
            assert!(!s.menu.save_file(&dir, &s.project, &mut s.file));
            assert!(s.menu.is_asking());
            assert!(s.menu.save_file(&path, &s.project, &mut s.file));
        }
        assert!(!h.state().menu.is_asking());
        h.run_steps(2);
        assert!(h.query_by_label("Start new project").is_none());
        assert_eq!(h.state().project.project().tempo, 90.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file is replaced, not written over, so a crash mid-save cannot leave half of it.
    #[test]
    fn saving_replaces_the_file_whole() {
        let dir = temp_dir("atomic");
        let mut h = harness(&dir);
        let path = dir.join("song.synthlab.json");
        let old = dir.join("old-contents");
        std::fs::write(&path, "old").unwrap();
        // A second name for the old file: writing in place would change it too.
        std::fs::hard_link(&path, &old).unwrap();
        {
            let s = h.state_mut();
            assert!(s.menu.save_file(&path, &s.project, &mut s.file));
        }
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old");
        assert!(std::fs::read_to_string(&path).unwrap().contains("tempo"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temporary file is left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_link_keeps_the_link() {
        let dir = temp_dir("link");
        let mut h = harness(&dir);
        let real = dir.join("real.synthlab.json");
        let link = dir.join("link.synthlab.json");
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        {
            let s = h.state_mut();
            assert!(s.menu.save_file(&link, &s.project, &mut s.file));
        }
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains("tempo"));
        assert_eq!(h.state().menu.file(), Some(link.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_as_writes_a_file_that_open_reads_back_and_save_reuses_it() {
        let dir = temp_dir("save");
        let mut h = harness(&dir);
        let path = dir.join("song.synthlab.json");
        {
            let s = h.state_mut();
            s.project.set_tempo(101.0);
            s.menu.command(ProjectCommand::SaveAs, &mut s.project, &mut s.file);
        }
        h.run_steps(2);
        h.get_by_label(SAVE_FIELD_LABEL);
        h.state_mut().menu.dialog = Some(Dialog::SaveAs { path: path_text(&path) });
        h.run_steps(1);
        h.get_by_label("Save").click();
        h.run_steps(2);
        assert!(path.exists());
        assert_eq!(h.state().menu.file(), Some(path.as_path()));
        assert!(!h.state().file.has_unsaved_changes(&h.state().project));

        // Save writes the same file again without asking.
        {
            let s = h.state_mut();
            s.project.set_tempo(77.0);
            s.menu.command(ProjectCommand::Save, &mut s.project, &mut s.file);
        }
        assert!(h.state().menu.dialog.is_none());
        assert!(std::fs::read_to_string(&path).unwrap().contains("77"));

        {
            let s = h.state_mut();
            s.file.new_project(&mut s.project);
            s.menu.command(ProjectCommand::Open, &mut s.project, &mut s.file);
            s.menu.dialog = Some(Dialog::Open { path: path_text(&path) });
        }
        h.run_steps(2);
        h.get_by_label("Open").click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 77.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_changes_nothing_and_says_so() {
        let dir = temp_dir("bad");
        let mut h = harness(&dir);
        let bad = dir.join("bad.synthlab.json");
        std::fs::write(&bad, "{ not json").unwrap();
        open_typed(&mut h, &bad);
        assert!(h.state().menu.dialog.is_some());
        assert_eq!(h.state().file.message().map(|m| m.kind), Some(MessageKind::Error));

        // With unsaved changes the question comes first, and its answer only says why.
        let mut h = harness(&dir);
        h.state_mut().project.set_tempo(99.0);
        open_typed(&mut h, &bad);
        h.get_by_label(DISCARD_AND_OPEN_LABEL).click();
        h.run_steps(2);
        assert_eq!(h.state().project.project().tempo, 99.0);
        assert_eq!(h.state().menu.file(), None);
        assert_eq!(h.state().file.message().map(|m| m.kind), Some(MessageKind::Error));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renaming_in_the_panel_renames_the_project() {
        let dir = temp_dir("rename");
        let mut h = harness(&dir);
        h.get_by_label(PROJECT_BUTTON_LABEL).click();
        h.run_steps(3);
        h.get_by_label(PROJECT_NAME_LABEL).focus();
        h.run_steps(1);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.get_by_label(PROJECT_NAME_LABEL).type_text("Night drive");
        h.run_steps(2);
        assert_eq!(h.state().project.project().name, "Night drive");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
