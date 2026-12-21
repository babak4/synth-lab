//! Project store (ports `src/state/project-store.ts`, plan T5.1): the document being edited. Tracks,
//! tempo, signature, length, loop and which track is selected. The synth panel keeps editing the
//! patch store; [`PatchProjectBinding`] makes that patch the selected track's.
//!
//! Edits go through `synth_core::project_ops`. Two counters replace the TS object identities:
//! `revision()` moves on any change (selection included) and `project_revision()` only when the
//! document itself changes, which is what autosave, undo and "unsaved changes" follow.

use synth_core::contracts::{Patch, Project, TimeSignature, Track};
use synth_core::project_ops as ops;

use crate::PatchStore;
use crate::truncate_utf16;

pub const TEMPO_MIN: f64 = 40.0;
pub const TEMPO_MAX: f64 = 240.0;
pub const MAX_LENGTH_BARS: u32 = 64;
/// Longest track name, in UTF-16 code units.
pub const TRACK_NAME_MAX: usize = 40;

#[derive(Debug, Clone)]
pub struct ProjectStore {
    project: Project,
    selected_track_id: String,
    load_generation: u64,
    revision: u64,
    project_revision: u64,
}

impl Default for ProjectStore {
    fn default() -> Self {
        Self::new(Project::default())
    }
}

impl ProjectStore {
    pub fn new(initial: Project) -> Self {
        let selected_track_id = initial.tracks[0].id.clone();
        ProjectStore {
            project: initial,
            selected_track_id,
            load_generation: 0,
            revision: 0,
            project_revision: 0,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn selected_track_id(&self) -> &str {
        &self.selected_track_id
    }

    pub fn selected_track(&self) -> &Track {
        self.project.tracks.iter().find(|t| t.id == self.selected_track_id).unwrap_or(&self.project.tracks[0])
    }

    /// Moves every time the whole document is replaced (open, new, restore); undo history ends there.
    pub fn load_generation(&self) -> u64 {
        self.load_generation
    }

    /// Moves on any change, selection included.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Moves only when the document changes (what autosave and "unsaved changes" follow).
    pub fn project_revision(&self) -> u64 {
        self.project_revision
    }

    pub fn set_tempo(&mut self, bpm: f64) {
        let rounded = js_round(bpm);
        let tempo = if rounded.is_nan() { TEMPO_MIN } else { rounded.clamp(TEMPO_MIN, TEMPO_MAX) };
        if tempo != self.project.tempo {
            self.edit(|p| p.tempo = tempo);
        }
    }

    pub fn set_time_signature(&mut self, sig: TimeSignature) {
        if sig != self.project.time_signature {
            self.edit(|p| p.time_signature = sig);
        }
    }

    /// Sets the song length (1 to 64 bars) and keeps the loop inside it: the loop shrinks, or grows
    /// along when it covered the whole song.
    pub fn set_length_bars(&mut self, bars: i64) {
        let length = u32::try_from(bars.clamp(1, i64::from(MAX_LENGTH_BARS))).unwrap_or(1);
        let p = &self.project;
        if length == p.length_bars {
            return;
        }
        let was_whole = p.loop_region.start_bar == 0 && p.loop_region.end_bar == p.length_bars;
        let end_bar = if was_whole { length } else { p.loop_region.end_bar.min(length) };
        let start_bar = p.loop_region.start_bar.min(end_bar - 1);
        self.edit(|p| {
            p.length_bars = length;
            p.loop_region.start_bar = start_bar;
            p.loop_region.end_bar = end_bar;
        });
    }

    /// Changes any part of the loop region; the result always satisfies start < end <= length.
    pub fn set_loop(&mut self, enabled: Option<bool>, start_bar: Option<i64>, end_bar: Option<i64>) {
        let p = &self.project;
        let l = p.loop_region;
        let end = end_bar.unwrap_or(i64::from(l.end_bar)).max(1).min(i64::from(p.length_bars));
        let start = start_bar.unwrap_or(i64::from(l.start_bar)).max(0).min(end - 1);
        let next = synth_core::contracts::LoopRegion {
            enabled: enabled.unwrap_or(l.enabled),
            start_bar: u32::try_from(start).unwrap_or(0),
            end_bar: u32::try_from(end).unwrap_or(1),
        };
        if next != l {
            self.edit(|p| p.loop_region = next);
        }
    }

    pub fn select_track(&mut self, id: &str) {
        if id != self.selected_track_id && self.project.tracks.iter().any(|t| t.id == id) {
            id.clone_into(&mut self.selected_track_id);
            self.bump();
        }
    }

    /// Adds a track with the Init sound and selects it. Refused at the track limit.
    pub fn add_track(&mut self) {
        if ops::add_track(&mut self.project, None) {
            let id = self.project.tracks.last().map(|t| t.id.clone());
            self.committed(id);
        }
    }

    /// Copies a track right after itself and selects the copy.
    pub fn duplicate_track(&mut self, id: &str) {
        let Some(i) = self.index_of(id) else { return };
        if ops::duplicate_track(&mut self.project, id) {
            let copy = self.project.tracks[i + 1].id.clone();
            self.committed(Some(copy));
        }
    }

    /// Removes a track. When it was selected, its neighbour is selected: the one that takes its
    /// place, else the previous one.
    pub fn remove_track(&mut self, id: &str) {
        let Some(i) = self.index_of(id) else { return };
        if ops::remove_track(&mut self.project, id) {
            let next = (id == self.selected_track_id)
                .then(|| self.project.tracks[i.min(self.project.tracks.len() - 1)].id.clone());
            self.committed(next);
        }
    }

    pub fn move_track(&mut self, id: &str, to_index: isize) {
        if ops::move_track(&mut self.project, id, to_index) {
            self.committed(None);
        }
    }

    pub fn set_track_patch(&mut self, id: &str, patch: Patch) {
        if self.track(id).is_some_and(|t| t.patch != patch) {
            self.update_track(id, |t| t.patch = patch);
        }
    }

    /// Track fader, clamped to -60 to +6 dB.
    pub fn set_track_volume(&mut self, id: &str, db: f64) {
        if db.is_nan() {
            return;
        }
        let db = db.clamp(-60.0, 6.0);
        if self.track(id).is_some_and(|t| t.volume_db != db) {
            self.update_track(id, |t| t.volume_db = db);
        }
    }

    pub fn set_track_mute(&mut self, id: &str, mute: bool) {
        if self.track(id).is_some_and(|t| t.mute != mute) {
            self.update_track(id, |t| t.mute = mute);
        }
    }

    pub fn set_track_solo(&mut self, id: &str, solo: bool) {
        if self.track(id).is_some_and(|t| t.solo != solo) {
            self.update_track(id, |t| t.solo = solo);
        }
    }

    /// Renames a track (trimmed, at most 40 characters). An empty name is ignored.
    pub fn rename_track(&mut self, id: &str, name: &str) {
        let name = truncate_utf16(name.trim(), TRACK_NAME_MAX);
        if !name.is_empty() && self.track(id).is_some_and(|t| t.name != name) {
            self.update_track(id, |t| t.name = name);
        }
    }

    /// Replaces the whole document (open, new project, restore) and selects its first track.
    pub fn load_project(&mut self, project: Project) {
        self.selected_track_id.clone_from(&project.tracks[0].id);
        self.project = project;
        self.load_generation += 1;
        self.project_revision = self.project_revision.wrapping_add(1);
        self.bump();
    }

    /// Any other edit of the document (undo and redo, renaming the project, note edits). The edit
    /// counts as a change; the selection moves to the first track if its track went away.
    pub fn edit<R>(&mut self, f: impl FnOnce(&mut Project) -> R) -> R {
        let out = f(&mut self.project);
        self.committed(None);
        out
    }

    fn update_track(&mut self, id: &str, change: impl FnOnce(&mut Track)) {
        if ops::update_track(&mut self.project, id, change) {
            self.committed(None);
        }
    }

    fn track(&self, id: &str) -> Option<&Track> {
        self.project.tracks.iter().find(|t| t.id == id)
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.project.tracks.iter().position(|t| t.id == id)
    }

    /// The document changed: select `select` (or keep the selection while its track exists).
    fn committed(&mut self, select: Option<String>) {
        let wanted = select.unwrap_or_else(|| self.selected_track_id.clone());
        self.selected_track_id =
            if self.track(&wanted).is_some() { wanted } else { self.project.tracks[0].id.clone() };
        self.project_revision = self.project_revision.wrapping_add(1);
        self.bump();
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// JavaScript's `Math.round` (halves round up, towards +infinity).
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// "Edit sound" (the TS `bindPatchToProject`): the patch store is the selected track's patch. Edits
/// flow into the project; selecting another track (or undoing a change on it) loads that track's
/// patch into the editor. Call [`PatchProjectBinding::sync`] after anything that may have changed
/// either store; [`Editor`](crate::Editor) does that for you.
#[derive(Debug, Clone)]
pub struct PatchProjectBinding {
    /// Patch-store revision, selected track and load generation at the last sync.
    patch_revision: u64,
    selected: String,
    generation: u64,
}

impl PatchProjectBinding {
    /// Loads the selected track's patch into the editor.
    pub fn bind(patch: &mut PatchStore, project: &ProjectStore) -> Self {
        patch.replace(project.selected_track().patch.clone());
        PatchProjectBinding {
            patch_revision: patch.revision(),
            selected: project.selected_track_id().to_owned(),
            generation: project.load_generation(),
        }
    }

    /// Reconciles the two stores. Returns true when the editor now shows a different track's
    /// patch, or the selection moved (the TS `onTrackSwitch`).
    pub fn sync(&mut self, patch: &mut PatchStore, project: &mut ProjectStore) -> bool {
        let same_document = project.load_generation() == self.generation;
        let switched = project.selected_track_id() != self.selected || !same_document;
        if patch.revision() != self.patch_revision && same_document {
            // An edit made before a switch still belongs to the track it was made on.
            let owner = if switched { self.selected.clone() } else { project.selected_track_id().to_owned() };
            project.set_track_patch(&owner, patch.patch().clone());
        }
        let loaded = patch.replace(project.selected_track().patch.clone());
        self.patch_revision = patch.revision();
        project.selected_track_id().clone_into(&mut self.selected);
        self.generation = project.load_generation();
        loaded || switched
    }
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::MAX_TRACKS;
    use synth_core::params::{ParamId, ParamValue};

    use super::*;

    fn ids(s: &ProjectStore) -> Vec<String> {
        s.project().tracks.iter().map(|t| t.id.clone()).collect()
    }

    #[test]
    fn starts_with_one_selected_track_and_clamps_the_tempo() {
        let mut s = ProjectStore::default();
        assert_eq!(s.project().tracks.len(), 1);
        assert_eq!(s.selected_track_id(), s.project().tracks[0].id);
        s.set_tempo(999.0);
        assert_eq!(s.project().tempo, 240.0);
        s.set_tempo(3.0);
        assert_eq!(s.project().tempo, 40.0);
        s.set_tempo(f64::NAN);
        assert_eq!(s.project().tempo, 40.0);
        s.set_tempo(97.6);
        assert_eq!(s.project().tempo, 98.0);
    }

    #[test]
    fn adding_selects_the_new_track_up_to_the_maximum() {
        let mut s = ProjectStore::default();
        for _ in 0..12 {
            s.add_track();
        }
        assert_eq!(s.project().tracks.len(), MAX_TRACKS);
        assert_eq!(s.selected_track_id(), s.project().tracks.last().unwrap().id);
    }

    #[test]
    fn duplicating_selects_the_copy_and_deleting_the_selected_track_selects_its_neighbour() {
        let mut s = ProjectStore::default();
        s.add_track();
        s.add_track();
        let [a, b, c] = <[String; 3]>::try_from(ids(&s)).unwrap();
        s.duplicate_track(&a);
        let copy = s.project().tracks[1].id.clone();
        assert_ne!(copy, a);
        assert_eq!(s.selected_track_id(), copy);
        s.remove_track(&copy);
        assert_eq!(s.selected_track_id(), b);
        s.select_track(&c);
        s.remove_track(&c);
        assert_eq!(s.selected_track_id(), b); // the last one goes: fall back to the previous
        s.remove_track(&b);
        s.remove_track(&a);
        assert_eq!(s.project().tracks.len(), 1);
    }

    #[test]
    fn deleting_an_unselected_track_keeps_the_selection() {
        let mut s = ProjectStore::default();
        s.add_track();
        let [a, b] = <[String; 2]>::try_from(ids(&s)).unwrap();
        s.select_track(&a);
        s.remove_track(&b);
        assert_eq!(s.selected_track_id(), a);
    }

    #[test]
    fn keeps_the_loop_inside_the_song_when_the_length_changes() {
        let mut s = ProjectStore::default();
        s.set_length_bars(16);
        assert_eq!((s.project().loop_region.start_bar, s.project().loop_region.end_bar), (0, 16));
        s.set_loop(None, Some(4), Some(8));
        s.set_length_bars(6);
        assert_eq!((s.project().loop_region.start_bar, s.project().loop_region.end_bar), (4, 6));
        s.set_loop(None, Some(9), Some(3));
        let l = s.project().loop_region;
        assert!(l.start_bar < l.end_bar);
        assert!(l.end_bar <= 6);
        s.project().validate().unwrap();
    }

    #[test]
    fn track_fader_mute_solo_and_rename() {
        let mut s = ProjectStore::default();
        let id = s.selected_track_id().to_owned();
        s.set_track_volume(&id, -200.0);
        s.set_track_mute(&id, true);
        s.set_track_solo(&id, true);
        s.rename_track(&id, "  Bass  ");
        s.rename_track(&id, "   ");
        let t = s.selected_track();
        assert_eq!((t.volume_db, t.mute, t.solo, t.name.as_str()), (-60.0, true, true, "Bass"));
    }

    #[test]
    fn selection_moves_revision_but_not_project_revision() {
        let mut s = ProjectStore::default();
        s.add_track();
        let (rev, doc) = (s.revision(), s.project_revision());
        let first = s.project().tracks[0].id.clone();
        s.select_track(&first);
        assert_eq!(s.project_revision(), doc);
        assert_eq!(s.revision(), rev + 1);
        s.select_track(&first);
        s.set_track_mute(&first, false); // already unmuted
        assert_eq!(s.revision(), rev + 1);
    }

    // bindPatchToProject (edit sound)

    struct Setup {
        project: ProjectStore,
        patch: PatchStore,
        binding: PatchProjectBinding,
        switches: usize,
    }

    impl Setup {
        fn new() -> Self {
            let project = ProjectStore::default();
            let mut patch = PatchStore::default();
            let binding = PatchProjectBinding::bind(&mut patch, &project);
            Setup { project, patch, binding, switches: 0 }
        }

        fn sync(&mut self) {
            if self.binding.sync(&mut self.patch, &mut self.project) {
                self.switches += 1;
            }
        }

        fn set_cutoff(&mut self, hz: f64) {
            self.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(hz)).unwrap();
            self.sync();
        }

        fn cutoff(&self) -> f64 {
            self.patch.patch().params.filter_cutoff
        }
    }

    #[test]
    fn edits_go_to_the_selected_track_only() {
        let mut s = Setup::new();
        s.project.add_track();
        s.sync();
        let [a, b] = <[String; 2]>::try_from(ids(&s.project)).unwrap();
        s.set_cutoff(1234.0);
        let cutoff_of = |s: &Setup, id: &str| {
            s.project.project().tracks.iter().find(|t| t.id == id).unwrap().patch.params.filter_cutoff
        };
        assert_eq!(cutoff_of(&s, &b), 1234.0);
        assert_eq!(cutoff_of(&s, &a), 8000.0);
    }

    #[test]
    fn selecting_another_track_swaps_the_editor_patch_and_keeps_each_sound() {
        let mut s = Setup::new();
        let a = s.project.selected_track_id().to_owned();
        s.set_cutoff(500.0);
        s.project.add_track();
        s.sync();
        assert_eq!(s.cutoff(), 8000.0); // a fresh track
        assert_eq!(s.switches, 1);
        s.set_cutoff(900.0);
        s.project.select_track(&a);
        s.sync();
        assert_eq!(s.cutoff(), 500.0);
        let b = s.project.project().tracks[1].id.clone();
        s.project.select_track(&b);
        s.sync();
        assert_eq!(s.cutoff(), 900.0);
        assert_eq!(s.switches, 3);
    }

    #[test]
    fn an_edit_made_just_before_a_switch_stays_on_its_own_track() {
        let mut s = Setup::new();
        let a = s.project.selected_track_id().to_owned();
        s.project.add_track();
        s.sync();
        s.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(321.0)).unwrap();
        s.project.select_track(&a); // no sync in between
        s.sync();
        assert_eq!(s.cutoff(), 8000.0);
        assert_eq!(s.project.project().tracks[1].patch.params.filter_cutoff, 321.0);
    }

    #[test]
    fn deleting_the_selected_track_loads_the_neighbour_and_duplicates_start_with_the_same_sound() {
        let mut s = Setup::new();
        s.set_cutoff(700.0);
        let id = s.project.selected_track_id().to_owned();
        s.project.duplicate_track(&id);
        s.sync();
        assert_eq!(s.cutoff(), 700.0);
        s.set_cutoff(300.0);
        let id = s.project.selected_track_id().to_owned();
        s.project.remove_track(&id);
        s.sync();
        assert_eq!(s.cutoff(), 700.0);
    }

    #[test]
    fn opening_a_project_loads_its_first_track() {
        let mut s = Setup::new();
        s.set_cutoff(999.0);
        let mut p = Project::default();
        p.tracks[0].patch.params.filter_cutoff = 321.0;
        s.project.load_project(p);
        s.sync();
        assert_eq!(s.cutoff(), 321.0);
    }
}
