//! The one undo/redo of the app (ports `src/state/history-store.ts`, plan T5.4, T5.3b): sound edits
//! and note edits share one chronological stack, so Cmd+Z always undoes whatever the user did last.
//!
//! It edits the project (`History<Project>` from `synth_core::history`). The patch editor writes into
//! the selected track's patch, so [`HistoryStore::observe`] compares each track's patch with the one
//! it saw last and records every change, whoever made it: knob drags, typed values, preset loads,
//! "Set it up". A drag coalesces into one step. Note edits (piano roll, later) are executed through
//! [`HistoryStore::history_mut`] directly.
//!
//! Every step names the track it belongs to, so it is applied to that track even while another one
//! is selected, and undoing it selects that track so the change is visible. History ends when the
//! whole project is replaced (`load_generation` moves). Removing a track drops only its own steps.

use synth_core::contracts::{Patch, Project};
use synth_core::history::{Command, History, HistoryOptions, HistorySnapshot};
use synth_core::project_ops as ops;

use crate::ProjectStore;

pub struct HistoryStore {
    history: History<Project>,
    /// Each track's patch as last observed.
    seen: Vec<(String, Patch)>,
    seen_project_revision: u64,
    seen_generation: u64,
}

impl std::fmt::Debug for HistoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryStore").field("history", &self.history).finish_non_exhaustive()
    }
}

impl HistoryStore {
    /// A history with the default limit (200 steps) and coalescing window, timed by the wall clock.
    pub fn new(project: &ProjectStore) -> Self {
        Self::with_history(History::new(HistoryOptions::default()), project)
    }

    /// Uses `history`; tests pass one built with `History::with_clock`.
    pub fn with_history(history: History<Project>, project: &ProjectStore) -> Self {
        let mut store =
            HistoryStore { history, seen: Vec::new(), seen_project_revision: 0, seen_generation: 0 };
        store.catch_up(project);
        store
    }

    pub fn history(&self) -> &History<Project> {
        &self.history
    }

    /// For edits that execute their own commands (the piano roll). Call [`Self::observe`] afterwards.
    pub fn history_mut(&mut self) -> &mut History<Project> {
        &mut self.history
    }

    /// What the Undo and Redo menu items show.
    pub fn snapshot(&self) -> HistorySnapshot {
        self.history.snapshot()
    }

    pub fn can_undo(&self) -> bool {
        self.snapshot().can_undo
    }

    pub fn can_redo(&self) -> bool {
        self.snapshot().can_redo
    }

    /// Changes whenever the stacks do.
    pub fn revision(&self) -> u64 {
        self.history.revision()
    }

    /// A gesture (drag, key hold) ended: the next change starts a new undo step.
    pub fn end_gesture(&mut self) {
        self.history.end_gesture();
    }

    /// Records every track whose patch changed since the last call.
    pub fn observe(&mut self, project: &ProjectStore) {
        if project.load_generation() != self.seen_generation {
            self.history.clear();
            self.catch_up(project);
            return;
        }
        if project.project_revision() == self.seen_project_revision {
            return;
        }
        let tracks = &project.project().tracks;
        // A removed track takes only its own steps with it; the other tracks' steps still apply.
        let gone: Vec<String> = self
            .seen
            .iter()
            .filter(|(id, _)| !tracks.iter().any(|t| t.id == *id))
            .map(|(id, _)| id.clone())
            .collect();
        if !gone.is_empty() {
            self.history.remove_where(|cmd| cmd.target().is_some_and(|t| gone.iter().any(|g| g == t)));
        }
        for track in tracks {
            let Some((_, old)) = self.seen.iter().find(|(id, _)| *id == track.id) else { continue };
            if *old != track.patch {
                self.history.record(patch_command(&track.id, old.clone(), track.patch.clone()));
            }
        }
        self.catch_up(project);
    }

    /// Undoes the latest step and selects the track it happened on. False when there was nothing.
    pub fn undo(&mut self, project: &mut ProjectStore) -> bool {
        self.apply(project, true)
    }

    /// Redoes the latest undone step and selects its track. False when there was nothing.
    pub fn redo(&mut self, project: &mut ProjectStore) -> bool {
        self.apply(project, false)
    }

    fn apply(&mut self, project: &mut ProjectStore, undo: bool) -> bool {
        self.observe(project);
        let possible = if undo { self.can_undo() } else { self.can_redo() };
        if !possible {
            return false;
        }
        let history = &mut self.history;
        let target = project.edit(|p| {
            let applied = if undo { history.undo(p) } else { history.redo(p) };
            applied.and_then(|a| a.target.map(str::to_owned))
        });
        if let Some(target) = target {
            project.select_track(&target);
        }
        // What undo and redo wrote must not be recorded a second time.
        self.catch_up(project);
        true
    }

    fn catch_up(&mut self, project: &ProjectStore) {
        self.seen = project.project().tracks.iter().map(|t| (t.id.clone(), t.patch.clone())).collect();
        self.seen_project_revision = project.project_revision();
        self.seen_generation = project.load_generation();
    }
}

/// The step for one track's patch going from `old` to `new`.
fn patch_command(track_id: &str, old: Patch, new: Patch) -> Command<Project> {
    let changed = old.params.diff(&new.params);
    let (label, coalesce_key) = match changed.as_slice() {
        [(id, _)] => (format!("Change {}", id.def().label), Some(format!("param:{track_id}:{id}"))),
        _ if new.name != old.name => (format!("Load \u{201c}{}\u{201d}", new.name), None),
        [] => ("Rename patch".to_owned(), None),
        _ => (format!("Change {} settings", changed.len()), None),
    };
    let (undo_id, redo_id) = (track_id.to_owned(), track_id.to_owned());
    let cmd = Command::from_fns(
        label,
        move |p: &mut Project| {
            ops::update_track(p, &undo_id, |t| t.patch.clone_from(&old));
        },
        move |p: &mut Project| {
            ops::update_track(p, &redo_id, |t| t.patch.clone_from(&new));
        },
    )
    .with_target(track_id);
    match coalesce_key {
        Some(key) => cmd.coalesce(key),
        None => cmd,
    }
}
