//! Autosave (ports `src/state/persistence.ts`, plan T5.7, PRD 6.5): the project is written to a file
//! a moment after it changes, and read back on startup. Knob drags change the project many times a
//! second, so writes are debounced (500 ms), with a maximum wait (5 s) so a long drag still saves,
//! and flushed when the app quits.
//!
//! The JS app wrote to `IndexedDB` on timers. Here the caller passes the time in: call
//! [`Persistence::update`] every frame (or when [`Persistence::next_deadline`] is due) and
//! [`Persistence::flush`] on quit. Restore never fails: an unreadable file is copied to
//! `project.backup.json`, a fresh project is started, and a notice says so. If the file cannot be
//! read at all (permissions, an I/O error), nothing is written for the rest of the session, so
//! what is in it is not lost.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use synth_core::project_file::{ProjectFileError, parse_project_data};

use crate::{ProjectStore, write_atomic};

pub const PROJECT_FILE: &str = "project.json";
pub const PROJECT_BACKUP_FILE: &str = "project.backup.json";
pub const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(500);
pub const AUTOSAVE_MAX_WAIT: Duration = Duration::from_secs(5);

const STORAGE_UNAVAILABLE: &str = "The autosave folder cannot be read, so this project is not saved automatically. Use Save file\u{2026} to keep a copy.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SaveStatus {
    #[default]
    Idle,
    /// A change is waiting to be written.
    Saving,
    Saved,
    /// The last write failed; the next change tries again.
    Error,
}

#[derive(Debug, Clone)]
pub struct Persistence {
    dir: PathBuf,
    debounce: Duration,
    max_wait: Duration,
    status: SaveStatus,
    saved_at: Option<Instant>,
    notice: Option<String>,
    dirty: bool,
    debounce_at: Option<Instant>,
    max_wait_at: Option<Instant>,
    /// The project revision last seen while following; `None` when not following.
    following: Option<u64>,
    /// The saved file could not be read, so it must not be written over.
    blocked: bool,
    revision: u64,
}

impl Persistence {
    /// Autosaves into `dir` (created on the first write) with the standard timings.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::with_timing(dir, AUTOSAVE_DEBOUNCE, AUTOSAVE_MAX_WAIT)
    }

    pub fn with_timing(dir: impl Into<PathBuf>, debounce: Duration, max_wait: Duration) -> Self {
        Persistence {
            dir: dir.into(),
            debounce,
            max_wait,
            status: SaveStatus::Idle,
            saved_at: None,
            notice: None,
            dirty: false,
            debounce_at: None,
            max_wait_at: None,
            following: None,
            blocked: false,
            revision: 0,
        }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(PROJECT_FILE)
    }

    pub fn backup_path(&self) -> PathBuf {
        self.dir.join(PROJECT_BACKUP_FILE)
    }

    pub fn status(&self) -> SaveStatus {
        self.status
    }

    /// When the last write finished.
    pub fn saved_at(&self) -> Option<Instant> {
        self.saved_at
    }

    /// Set when the saved project could not be restored or the folder is unusable.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn dismiss_notice(&mut self) {
        if self.notice.take().is_some() {
            self.bump();
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Loads the saved project into `project`. Call once, before anything depends on the tracks.
    /// True when a saved project was loaded; otherwise `project` is left as it was.
    pub fn restore(&mut self, project: &mut ProjectStore, now: Instant) -> bool {
        let path = self.path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return false, // first run: keep the fresh project
            Err(_) => {
                self.blocked = true;
                self.status = SaveStatus::Error;
                self.notice = Some(STORAGE_UNAVAILABLE.to_owned());
                self.bump();
                return false;
            }
        };
        // Bytes that are not UTF-8 are not JSON either, so they are backed up like any corrupt file.
        let parsed = serde_json::from_slice(&bytes)
            .map_err(|_| ProjectFileError::NotJson)
            .and_then(parse_project_data);
        match parsed {
            Ok(p) => {
                project.load_project(p);
                // What is on disk is what is in the store: not a change to write back.
                if self.following.is_some() {
                    self.following = Some(project.project_revision());
                }
                true
            }
            Err(error) => {
                // Unreadable (corrupt, or from a newer version). Keep the bytes, then start fresh.
                let kept = std::fs::copy(&path, self.backup_path()).is_ok();
                let outcome = if kept {
                    "A new project was started, and the unreadable copy was kept as a backup."
                } else {
                    "A new project was started. The unreadable copy could not be kept."
                };
                self.notice = Some(format!("Your saved project could not be read ({error}). {outcome}"));
                self.bump();
                // The fresh project is already in the store; saving it replaces the unreadable copy.
                self.dirty = true;
                self.save(project, now);
                false
            }
        }
    }

    /// Starts following `project`: later changes are saved.
    pub fn start(&mut self, project: &ProjectStore) {
        if self.following.is_none() {
            self.following = Some(project.project_revision());
        }
    }

    /// Stops following the project. Pending changes are dropped unless flushed first.
    pub fn stop(&mut self) {
        self.following = None;
        self.debounce_at = None;
        self.max_wait_at = None;
    }

    /// Notices changes and writes when a timer is due. Call every frame.
    pub fn update(&mut self, project: &ProjectStore, now: Instant) {
        let Some(seen) = self.following else { return };
        if self.blocked {
            return;
        }
        if project.project_revision() != seen {
            self.following = Some(project.project_revision());
            self.dirty = true;
            self.debounce_at = Some(now + self.debounce);
            self.max_wait_at.get_or_insert(now + self.max_wait);
            self.set_status(SaveStatus::Saving);
        }
        if self.next_deadline().is_some_and(|t| t <= now) {
            self.save(project, now);
        }
    }

    /// When `update` next needs to run to write on time (for `request_repaint_after`).
    pub fn next_deadline(&self) -> Option<Instant> {
        match (self.debounce_at, self.max_wait_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Writes any pending change now (on quit).
    pub fn flush(&mut self, project: &ProjectStore, now: Instant) {
        self.update(project, now);
        if self.dirty || self.next_deadline().is_some() {
            self.save(project, now);
        }
    }

    fn save(&mut self, project: &ProjectStore, now: Instant) {
        self.debounce_at = None;
        self.max_wait_at = None;
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if self.write(project).is_ok() {
            self.saved_at = Some(now);
            self.status = SaveStatus::Saved;
            self.bump();
        } else {
            self.dirty = true; // try again on the next change, or on flush
            self.set_status(SaveStatus::Error);
        }
    }

    fn write(&self, project: &ProjectStore) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(project.project()).expect("projects serialise");
        write_atomic(&self.path(), json.as_bytes())
    }

    fn set_status(&mut self, status: SaveStatus) {
        if self.status != status {
            self.status = status;
            self.bump();
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Reads a project saved by [`Persistence`], for tests and tools.
pub fn read_saved(dir: &Path) -> Option<synth_core::contracts::Project> {
    let text = std::fs::read_to_string(dir.join(PROJECT_FILE)).ok()?;
    synth_core::contracts::Project::from_json(&text).ok()
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::Project;
    use synth_core::params::{ParamId, ParamValue};

    use super::*;
    use crate::test_util::TempDir;
    use crate::{PatchProjectBinding, PatchStore};

    const MS: Duration = Duration::from_millis(1);

    fn setup(tag: &str) -> (TempDir, Persistence, ProjectStore, Instant) {
        let d = TempDir::new(tag);
        let p = Persistence::new(d.path().join("autosave"));
        (d, p, ProjectStore::default(), Instant::now())
    }

    fn saved(p: &Persistence) -> Option<Project> {
        read_saved(p.path().parent().unwrap())
    }

    fn saved_project() -> Project {
        Project { name: "Saved song".into(), tempo: 133.0, ..Project::default() }
    }

    #[test]
    fn debounces_a_burst_of_changes_into_one_write_after_the_pause() {
        let (_d, mut p, mut project, mut now) = setup("debounce");
        p.start(&project);
        for bpm in 100..110 {
            project.set_tempo(f64::from(bpm));
            p.update(&project, now);
            now += 50 * MS; // a knob drag: changes faster than the debounce
            p.update(&project, now);
        }
        assert!(saved(&p).is_none());
        assert_eq!(p.status(), SaveStatus::Saving);
        now += AUTOSAVE_DEBOUNCE;
        p.update(&project, now);
        assert_eq!(saved(&p).unwrap().tempo, 109.0);
        assert_eq!(p.status(), SaveStatus::Saved);
        assert_eq!(p.saved_at(), Some(now));
        assert_eq!(p.next_deadline(), None);
    }

    #[test]
    fn still_saves_during_a_long_continuous_drag() {
        let d = TempDir::new("max-wait");
        let mut p = Persistence::with_timing(d.path(), AUTOSAVE_DEBOUNCE, Duration::from_secs(2));
        let mut project = ProjectStore::default();
        let mut now = Instant::now();
        p.start(&project);
        for i in 0..40 {
            project.set_tempo(f64::from(60 + i));
            p.update(&project, now);
            now += 100 * MS; // never pauses long enough for the debounce
        }
        assert!(saved(&p).is_some());
    }

    #[test]
    fn writes_what_is_in_the_store_when_it_fires() {
        let (_d, mut p, mut project, now) = setup("latest");
        p.start(&project);
        project.set_tempo(99.0);
        p.update(&project, now);
        project.set_tempo(101.0);
        p.update(&project, now + AUTOSAVE_DEBOUNCE);
        p.update(&project, now + 2 * AUTOSAVE_DEBOUNCE);
        assert_eq!(saved(&p).unwrap().tempo, 101.0);
    }

    #[test]
    fn a_patch_edit_reaches_the_saved_project_through_the_bound_track() {
        let (_d, mut p, mut project, now) = setup("patch");
        let mut patch = PatchStore::default();
        let mut binding = PatchProjectBinding::bind(&mut patch, &project);
        p.start(&project);
        patch.set_param(ParamId::FilterCutoff, ParamValue::Number(640.0)).unwrap();
        binding.sync(&mut patch, &mut project);
        p.update(&project, now);
        p.update(&project, now + AUTOSAVE_DEBOUNCE);
        assert_eq!(saved(&p).unwrap().tracks[0].patch.params.filter_cutoff, 640.0);
    }

    #[test]
    fn flush_writes_at_once() {
        let (_d, mut p, mut project, now) = setup("flush");
        p.start(&project);
        project.set_tempo(88.0);
        p.flush(&project, now);
        assert_eq!(saved(&p).unwrap().tempo, 88.0);
    }

    #[test]
    fn does_not_write_when_nothing_changed() {
        let (_d, mut p, mut project, now) = setup("unchanged");
        p.start(&project);
        let id = project.selected_track_id().to_owned();
        project.select_track(&id); // no project change
        project.add_track();
        let first = project.project().tracks[0].id.clone();
        p.update(&project, now);
        p.flush(&project, now);
        let rev = p.revision();
        project.select_track(&first); // selection only
        p.update(&project, now);
        p.flush(&project, now + AUTOSAVE_MAX_WAIT);
        assert_eq!(p.revision(), rev);
    }

    #[test]
    fn reports_error_when_the_write_fails_and_retries_on_the_next_change() {
        let d = TempDir::new("write-fail");
        let blocker = d.path().join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let mut p = Persistence::new(blocker.join("autosave"));
        let mut project = ProjectStore::default();
        let now = Instant::now();
        p.start(&project);
        project.set_tempo(90.0);
        p.update(&project, now);
        p.update(&project, now + AUTOSAVE_DEBOUNCE);
        assert_eq!(p.status(), SaveStatus::Error);

        std::fs::remove_file(&blocker).unwrap();
        project.set_tempo(91.0);
        p.update(&project, now + AUTOSAVE_DEBOUNCE);
        p.update(&project, now + 2 * AUTOSAVE_DEBOUNCE);
        assert_eq!(p.status(), SaveStatus::Saved);
        assert_eq!(saved(&p).unwrap().tempo, 91.0);
    }

    #[test]
    fn stop_stops_following_the_project() {
        let (_d, mut p, mut project, now) = setup("stop");
        p.start(&project);
        p.stop();
        project.set_tempo(50.0);
        p.update(&project, now);
        p.update(&project, now + 10 * AUTOSAVE_DEBOUNCE);
        assert!(saved(&p).is_none());
    }

    // Restore.

    fn write_raw(p: &Persistence, text: &str) {
        std::fs::create_dir_all(p.path().parent().unwrap()).unwrap();
        std::fs::write(p.path(), text).unwrap();
    }

    #[test]
    fn loads_the_saved_project_into_the_store() {
        let (_d, mut p, mut project, now) = setup("restore");
        write_raw(&p, &serde_json::to_string(&saved_project()).unwrap());
        p.restore(&mut project, now);
        assert_eq!(project.project().name, "Saved song");
        assert_eq!(project.project().tempo, 133.0);
        assert_eq!(p.notice(), None);
        // Restoring is not an edit: nothing to write back.
        p.start(&project);
        p.flush(&project, now);
        assert_eq!(p.saved_at(), None);
    }

    #[test]
    fn keeps_the_fresh_project_on_a_first_run() {
        let (_d, mut p, mut project, now) = setup("first-run");
        let before = project.project_revision();
        p.restore(&mut project, now);
        assert_eq!(project.project_revision(), before);
        assert_eq!(p.notice(), None);
    }

    #[test]
    fn corrupt_data_keeps_a_backup_starts_fresh_shows_a_notice_and_replaces_the_bad_copy() {
        let (_d, mut p, mut project, now) = setup("corrupt");
        let bad = r#"{"schemaVersion":1,"name":42}"#;
        write_raw(&p, bad);
        p.restore(&mut project, now);
        assert_eq!(project.project().name, "Untitled");
        let notice = p.notice().unwrap();
        assert!(notice.starts_with("Your saved project could not be read ("), "{notice}");
        assert!(notice.contains("kept as a backup"), "{notice}");
        assert_eq!(std::fs::read_to_string(p.backup_path()).unwrap(), bad);
        assert_eq!(saved(&p).unwrap().name, "Untitled");
    }

    #[test]
    fn a_file_that_is_not_json_or_from_a_future_version_is_unreadable() {
        let (_d, mut p, mut project, now) = setup("future");
        write_raw(&p, "junk");
        p.restore(&mut project, now);
        assert!(p.notice().unwrap().contains("not valid JSON"));
        p.dismiss_notice();
        assert_eq!(p.notice(), None);

        let mut future = serde_json::to_value(saved_project()).unwrap();
        future["schemaVersion"] = 9.into();
        write_raw(&p, &future.to_string());
        let mut project = ProjectStore::default();
        p.restore(&mut project, now);
        assert_eq!(project.project().name, "Untitled");
        assert!(p.notice().unwrap().contains("could not be read"));
    }

    #[test]
    fn an_unreadable_folder_does_not_fail() {
        let d = TempDir::new("unreadable");
        let not_a_dir = d.path().join("file");
        std::fs::write(&not_a_dir, "x").unwrap();
        let mut p = Persistence::new(&not_a_dir);
        let mut project = ProjectStore::default();
        p.restore(&mut project, Instant::now());
        assert_eq!(p.status(), SaveStatus::Error);
        assert!(p.notice().unwrap().contains("cannot be read"));
        project.set_tempo(100.0); // still editable
        assert_eq!(project.project().tempo, 100.0);
    }

    #[test]
    fn says_when_the_backup_could_not_be_kept() {
        let (_d, mut p, mut project, now) = setup("no-backup");
        write_raw(&p, "not a project");
        std::fs::create_dir_all(p.backup_path()).unwrap(); // a folder where the backup should go
        p.restore(&mut project, now);
        assert!(p.notice().unwrap().contains("could not be kept"));
    }

    #[test]
    fn restoring_into_one_store_and_following_another_leaves_no_false_match() {
        let (_d, mut p, mut restored, now) = setup("two-stores");
        write_raw(&p, &serde_json::to_string(&saved_project()).unwrap());
        p.restore(&mut restored, now);
        let mut project = ProjectStore::new(restored.project().clone());
        p.start(&project);
        project.set_tempo(150.0); // its revision now equals the restored store's
        p.flush(&project, now);
        assert_eq!(saved(&p).unwrap().tempo, 150.0);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_backed_up_like_any_corrupt_file() {
        let (_d, mut p, mut project, now) = setup("not-utf8");
        let bad = b"{\"name\":\"\xff\"}";
        std::fs::create_dir_all(p.path().parent().unwrap()).unwrap();
        std::fs::write(p.path(), bad).unwrap();
        p.restore(&mut project, now);
        assert!(p.notice().unwrap().contains("not valid JSON"), "{:?}", p.notice());
        assert_eq!(std::fs::read(p.backup_path()).unwrap(), bad);
        assert_eq!(saved(&p).unwrap().name, "Untitled");
    }

    #[test]
    fn a_file_that_could_not_be_read_is_never_written_over() {
        let (_d, mut p, mut project, now) = setup("read-error");
        std::fs::create_dir_all(p.path()).unwrap(); // a folder where the file should be
        p.restore(&mut project, now);
        p.start(&project);
        project.set_tempo(97.0);
        p.update(&project, now);
        assert_eq!(p.status(), SaveStatus::Error);
        assert_eq!(p.next_deadline(), None);
        assert!(p.notice().unwrap().contains("not saved automatically"));
        // The error passes (the file is readable again): it still holds what it held.
        std::fs::remove_dir(p.path()).unwrap();
        std::fs::write(p.path(), "the unread project").unwrap();
        p.update(&project, now + AUTOSAVE_MAX_WAIT);
        p.flush(&project, now + AUTOSAVE_MAX_WAIT);
        assert_eq!(std::fs::read_to_string(p.path()).unwrap(), "the unread project");
        assert_eq!(p.status(), SaveStatus::Error);
    }
}
