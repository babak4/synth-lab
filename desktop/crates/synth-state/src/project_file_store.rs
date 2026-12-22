//! New, open, save to a file and rename (ports `src/state/project-file-store.ts`, plan T5.7). Tracks
//! the project as last opened, created or saved to a file (the baseline); anything since is
//! "unsaved", which is what New project asks about and what the title bar's edited dot shows.
//! Autosave ([`Persistence`](crate::Persistence)) is separate: it keeps the working copy, not a file.
//! The app stores whether that copy has unsaved changes and says so again after a restart
//! ([`ProjectFileStore::mark_unsaved`]).
//!
//! Reading and writing the file itself is the caller's (native dialogs); this store turns text into
//! a project and back.

use synth_core::contracts::Project;
use synth_core::project_file::{parse_project_file, project_file_name, serialise_project};

use crate::{Message, ProjectStore, truncate_utf16};

/// Longest project name, in UTF-16 code units.
pub const PROJECT_NAME_MAX: usize = 80;

#[derive(Debug, Clone)]
pub struct ProjectFileStore {
    /// `project_revision` of the project as last opened, created or saved; `None` when no
    /// revision of it is in a file.
    baseline: Option<u64>,
    message: Option<Message>,
    revision: u64,
}

impl ProjectFileStore {
    /// Starts clean: the project as it is now is the baseline.
    pub fn new(project: &ProjectStore) -> Self {
        ProjectFileStore { baseline: Some(project.project_revision()), message: None, revision: 0 }
    }

    /// True when the project changed since it was last opened, created or saved to a file.
    pub fn has_unsaved_changes(&self, project: &ProjectStore) -> bool {
        self.baseline != Some(project.project_revision())
    }

    /// Counts the project as it is now as not saved to a file: it was restored with changes that
    /// never were.
    pub fn mark_unsaved(&mut self) {
        self.baseline = None;
    }

    pub fn message(&self) -> Option<&Message> {
        self.message.as_ref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn new_project(&mut self, project: &mut ProjectStore) {
        project.load_project(Project::default());
        self.mark_clean(project, Message::info("Started a new project."));
    }

    /// Validates and opens the text of a project file. A bad file changes nothing.
    pub fn open_text(&mut self, project: &mut ProjectStore, text: &str) -> bool {
        match parse_project_file(text) {
            Ok(p) => {
                let name = p.name.clone();
                project.load_project(p);
                self.mark_clean(project, Message::info(format!("Opened \u{201c}{name}\u{201d}.")));
                true
            }
            Err(e) => {
                self.message =
                    Some(Message::error(format!("Could not open this file: {e}. Nothing was changed.")));
                self.bump();
                false
            }
        }
    }

    /// The file name and text to write for the current project; the project then counts as saved.
    /// `saved_at` is an ISO 8601 timestamp such as `2026-05-05T10:00:00.000Z`.
    pub fn save_to_file(&mut self, project: &ProjectStore, saved_at: &str) -> (String, String) {
        let filename = project_file_name(&project.project().name);
        let text = serialise_project(project.project(), saved_at);
        self.mark_clean(project, Message::info(format!("Saved as {filename}.")));
        (filename, text)
    }

    /// Renames the project (trimmed, at most 80 characters). An empty name is refused.
    pub fn rename(&mut self, project: &mut ProjectStore, name: &str) {
        let name = truncate_utf16(name.trim(), PROJECT_NAME_MAX);
        if name.is_empty() {
            self.message = Some(Message::error("The project needs a name."));
            self.bump();
            return;
        }
        if name != project.project().name {
            project.edit(|p| p.name = name);
        }
    }

    fn mark_clean(&mut self, project: &ProjectStore, message: Message) {
        self.baseline = Some(project.project_revision());
        self.message = Some(message);
        self.bump();
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MessageKind;

    const AT: &str = "2026-05-05T10:00:00.000Z";

    fn setup() -> (ProjectStore, ProjectFileStore) {
        let project = ProjectStore::default();
        let files = ProjectFileStore::new(&project);
        (project, files)
    }

    #[test]
    fn starts_clean_and_an_edit_makes_the_project_unsaved() {
        let (mut project, files) = setup();
        assert!(!files.has_unsaved_changes(&project));
        project.set_tempo(100.0);
        assert!(files.has_unsaved_changes(&project));
    }

    #[test]
    fn a_project_marked_unsaved_stays_so_until_saved() {
        let (project, mut files) = setup();
        files.mark_unsaved();
        assert!(files.has_unsaved_changes(&project));
        files.save_to_file(&project, AT);
        assert!(!files.has_unsaved_changes(&project));
    }

    #[test]
    fn saving_marks_the_project_clean_and_returns_the_file_text_and_name() {
        let (mut project, mut files) = setup();
        files.rename(&mut project, "Morning");
        project.set_tempo(100.0);
        let (filename, text) = files.save_to_file(&project, AT);
        assert_eq!(filename, "morning.synthlab.json");
        assert_eq!(text, serialise_project(project.project(), AT));
        assert!(!files.has_unsaved_changes(&project));
        assert_eq!(files.message(), Some(&Message::info("Saved as morning.synthlab.json.")));
    }

    #[test]
    fn opening_a_valid_file_replaces_the_project_and_is_clean() {
        let (mut project, mut files) = setup();
        let incoming = Project { name: "Opened".into(), tempo: 72.0, ..Project::default() };
        assert!(files.open_text(&mut project, &serialise_project(&incoming, AT)));
        assert_eq!(project.project().name, "Opened");
        assert_eq!(project.project().tempo, 72.0);
        assert!(!files.has_unsaved_changes(&project));
        assert_eq!(files.message().unwrap().text, "Opened \u{201c}Opened\u{201d}.");
    }

    #[test]
    fn opening_an_invalid_file_says_why_and_changes_nothing() {
        let (mut project, mut files) = setup();
        project.set_tempo(150.0);
        let before = (project.project().clone(), project.project_revision());
        assert!(!files.open_text(&mut project, r#"{"format":"#));
        assert_eq!((project.project().clone(), project.project_revision()), before);
        let m = files.message().unwrap();
        assert_eq!(m.kind, MessageKind::Error);
        assert!(m.text.contains("Could not open this file: the file is not valid JSON"), "{}", m.text);
        assert!(m.text.contains("Nothing was changed."));
    }

    #[test]
    fn a_file_with_a_bad_field_is_refused_with_the_field_named() {
        let (mut project, mut files) = setup();
        let before = project.project_revision();
        let bad = Project { tempo: 9999.0, ..Project::default() };
        assert!(!files.open_text(&mut project, &serialise_project(&bad, AT)));
        assert_eq!(project.project_revision(), before);
        assert!(files.message().unwrap().text.contains("tempo"));
    }

    #[test]
    fn new_project_resets_to_a_fresh_clean_project() {
        let (mut project, mut files) = setup();
        project.add_track();
        files.new_project(&mut project);
        assert_eq!(project.project().tracks.len(), 1);
        assert!(!files.has_unsaved_changes(&project));
    }

    #[test]
    fn rename_trims_ignores_empty_names_and_counts_as_an_edit() {
        let (mut project, mut files) = setup();
        files.rename(&mut project, "  Lead line  ");
        assert_eq!(project.project().name, "Lead line");
        files.rename(&mut project, "   ");
        assert_eq!(project.project().name, "Lead line");
        assert_eq!(files.message().unwrap().kind, MessageKind::Error);
        assert!(files.has_unsaved_changes(&project));
    }
}
