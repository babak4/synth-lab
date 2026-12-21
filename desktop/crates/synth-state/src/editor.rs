//! The patch, project and history stores wired together (the TS app did this with store
//! subscriptions in `app/runtime.ts`, `bindPatchToProject` and `createHistoryStore`).
//!
//! Edit `patch` or `project` directly, then call [`Editor::sync`]: the patch edit lands in the
//! selected track, a track switch loads that track's patch, and the history records the change.
//! The engine is kept in step separately, with an [`EngineBinding`](crate::EngineBinding) on `patch`.

use synth_core::contracts::Project;
use synth_core::history::History;

use crate::{HistoryStore, PatchProjectBinding, PatchStore, ProjectStore};

#[derive(Debug)]
pub struct Editor {
    /// The sound being edited: always the selected track's patch after `sync`.
    pub patch: PatchStore,
    pub project: ProjectStore,
    pub history: HistoryStore,
    binding: PatchProjectBinding,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new(Project::default())
    }
}

impl Editor {
    pub fn new(project: Project) -> Self {
        let project = ProjectStore::new(project);
        let history = HistoryStore::new(&project);
        Self::assemble(project, history)
    }

    /// Uses `history` for undo; tests pass one with a controllable clock.
    pub fn with_history(project: Project, history: History<Project>) -> Self {
        let project = ProjectStore::new(project);
        let history = HistoryStore::with_history(history, &project);
        Self::assemble(project, history)
    }

    fn assemble(project: ProjectStore, history: HistoryStore) -> Self {
        let mut patch = PatchStore::default();
        let binding = PatchProjectBinding::bind(&mut patch, &project);
        Editor { patch, project, history, binding }
    }

    /// Brings the stores in line after an edit. Returns true when the editor switched to another
    /// track's patch (the TS `onTrackSwitch`).
    pub fn sync(&mut self) -> bool {
        let switched = self.binding.sync(&mut self.patch, &mut self.project);
        self.history.observe(&self.project);
        switched
    }

    pub fn undo(&mut self) -> bool {
        self.sync();
        let done = self.history.undo(&mut self.project);
        self.sync();
        done
    }

    pub fn redo(&mut self) -> bool {
        self.sync();
        let done = self.history.redo(&mut self.project);
        self.sync();
        done
    }

    /// A gesture (drag, key hold) ended: the next change starts a new undo step.
    pub fn end_gesture(&mut self) {
        self.sync();
        self.history.end_gesture();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use synth_core::contracts::{Patch, SynthEngine};
    use synth_core::history::HistoryOptions;
    use synth_core::mock::MockEngine;
    use synth_core::params::{ParamId, ParamValue};

    use super::*;
    use crate::EngineBinding;

    fn setup() -> (Editor, Rc<Cell<f64>>) {
        let clock = Rc::new(Cell::new(0.0));
        let c = Rc::clone(&clock);
        let history = History::with_clock(HistoryOptions::default(), Box::new(move || c.get()));
        (Editor::with_history(Project::default(), history), clock)
    }

    fn set(e: &mut Editor, id: ParamId, value: ParamValue) {
        e.patch.set_param(id, value).unwrap();
        e.sync();
    }

    fn cutoff(e: &mut Editor, hz: f64) {
        set(e, ParamId::FilterCutoff, ParamValue::Number(hz));
    }

    #[test]
    fn records_a_knob_change_undoes_it_exactly_and_redoes_it() {
        let (mut e, _) = setup();
        let before = e.patch.patch().clone();
        cutoff(&mut e, 1000.0);
        let s = e.history.snapshot();
        assert!(s.can_undo && !s.can_redo);
        assert_eq!(s.undo_label.as_deref(), Some("Change Cutoff"));
        assert!(e.undo());
        assert_eq!(*e.patch.patch(), before);
        let s = e.history.snapshot();
        assert!(!s.can_undo && s.can_redo);
        assert_eq!(s.redo_label.as_deref(), Some("Change Cutoff"));
        assert!(e.redo());
        assert_eq!(e.patch.patch().params.filter_cutoff, 1000.0);
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let (mut e, clock) = setup();
        let mut v = 1000.0;
        while v >= 200.0 {
            cutoff(&mut e, v);
            clock.set(clock.get() + 16.0);
            v -= 20.0;
        }
        assert_eq!(e.history.snapshot().undo_depth, 1);
        e.undo();
        assert_eq!(e.patch.patch().params.filter_cutoff, 8000.0);
    }

    #[test]
    fn changes_to_different_controls_are_separate_steps() {
        let (mut e, _) = setup();
        cutoff(&mut e, 1000.0);
        set(&mut e, ParamId::FilterResonance, ParamValue::Number(5.0));
        assert_eq!(e.history.snapshot().undo_depth, 2);
    }

    #[test]
    fn end_gesture_splits_two_drags_of_the_same_control() {
        let (mut e, _) = setup();
        cutoff(&mut e, 1000.0);
        e.end_gesture();
        cutoff(&mut e, 500.0);
        assert_eq!(e.history.snapshot().undo_depth, 2);
    }

    #[test]
    fn a_preset_load_or_multi_setting_change_is_one_step_with_a_sensible_label() {
        let (mut e, _) = setup();
        let mut bass = Patch::new("Plucked Bass");
        bass.params.set(ParamId::FilterCutoff, ParamValue::Number(180.0)).unwrap();
        bass.params.set(ParamId::FilterEnvAmount, ParamValue::Number(0.75)).unwrap();
        bass.params.set(ParamId::VoiceMode, ParamValue::Enum("mono")).unwrap();
        e.patch.load_patch(&bass);
        e.sync();
        assert_eq!(e.history.snapshot().undo_label.as_deref(), Some("Load \u{201c}Plucked Bass\u{201d}"));
        let mut next = e.patch.patch().clone();
        next.params.set(ParamId::LfoSync, ParamValue::Bool(true)).unwrap();
        next.params.set(ParamId::LfoDepth, ParamValue::Number(0.5)).unwrap();
        e.patch.load_patch(&next);
        e.sync();
        assert_eq!(e.history.snapshot().undo_label.as_deref(), Some("Change 2 settings"));
        e.undo();
        e.undo();
        assert_eq!(e.patch.patch().params.filter_cutoff, 8000.0);
        assert_eq!(e.patch.patch().name, "Init");
    }

    #[test]
    fn undo_does_not_record_itself_and_a_new_edit_after_undo_clears_redo() {
        let (mut e, _) = setup();
        cutoff(&mut e, 1000.0);
        e.undo();
        assert_eq!(e.history.snapshot().undo_depth, 0);
        cutoff(&mut e, 2000.0);
        assert!(!e.history.can_redo());
    }

    #[test]
    fn undo_reaches_the_engine() {
        let (mut e, _) = setup();
        let mut engine = MockEngine::default();
        let mut binding = EngineBinding::bind(&e.patch, &mut engine);
        cutoff(&mut e, 1000.0);
        binding.sync(&e.patch, &mut engine);
        assert_eq!(engine.patch().params.filter_cutoff, 1000.0);
        e.undo();
        binding.sync(&e.patch, &mut engine);
        assert_eq!(engine.patch().params.filter_cutoff, 8000.0);
    }

    #[test]
    fn ignores_no_op_writes() {
        let (mut e, _) = setup();
        cutoff(&mut e, 8000.0); // the default: no change
        assert!(!e.history.can_undo());
        assert!(!e.undo());
    }

    #[test]
    fn keeps_200_steps() {
        let (mut e, _) = setup();
        for i in 0..260 {
            cutoff(&mut e, 100.0 + f64::from(i));
            e.end_gesture();
        }
        assert_eq!(e.history.snapshot().undo_depth, 200);
    }

    // unified-history: steps belong to their track.

    #[test]
    fn undo_applies_to_the_track_it_was_recorded_on_and_selects_it() {
        let (mut e, _) = setup();
        let a = e.project.selected_track_id().to_owned();
        cutoff(&mut e, 500.0);
        e.project.add_track();
        e.sync();
        let b = e.project.selected_track_id().to_owned();
        assert_ne!(a, b);
        e.undo();
        assert_eq!(e.project.selected_track_id(), a);
        assert_eq!(e.patch.patch().params.filter_cutoff, 8000.0);
        assert_eq!(e.project.project().tracks[0].patch.params.filter_cutoff, 8000.0);
    }

    #[test]
    fn removing_a_track_drops_only_its_steps() {
        let (mut e, _) = setup();
        cutoff(&mut e, 500.0);
        e.project.add_track();
        e.sync();
        cutoff(&mut e, 900.0);
        assert_eq!(e.history.snapshot().undo_depth, 2);
        let b = e.project.selected_track_id().to_owned();
        e.project.remove_track(&b);
        e.sync();
        assert_eq!(e.history.snapshot().undo_depth, 1);
        e.undo();
        assert_eq!(e.patch.patch().params.filter_cutoff, 8000.0);
    }

    #[test]
    fn coalescing_is_per_track() {
        let (mut e, _) = setup();
        cutoff(&mut e, 1000.0);
        e.project.add_track();
        e.sync();
        cutoff(&mut e, 500.0);
        assert_eq!(e.history.snapshot().undo_depth, 2);
    }

    #[test]
    fn opening_a_project_ends_the_history() {
        let (mut e, _) = setup();
        cutoff(&mut e, 500.0);
        e.project.load_project(Project::default());
        e.sync();
        assert!(!e.history.can_undo());
        assert_eq!(e.patch.patch().params.filter_cutoff, 8000.0);
    }
}
