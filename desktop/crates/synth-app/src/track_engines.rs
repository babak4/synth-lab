//! One engine per project track, kept in step with the project (ports `TrackEngines` and
//! `SelectedEngine` in `src/app/runtime.ts`, plan R5.7).
//!
//! Each [`TrackEngines::sync`] adds an engine for a new track and drops the engine of a removed
//! one, pushes volume, mute and solo to the mixer, loads a track's patch into its engine when it
//! changed in the project (undo, a project load), and keeps the selected track's engine bound to
//! the patch being edited with an [`EngineBinding`], so a knob turn is one smoothed `set_param`.

use std::sync::Arc;

use synth_audio::{Controller, RealEngine, RealTrackMixer};
use synth_core::contracts::{Patch, Project, SynthEngine, TrackMixer, TrackSlot};
use synth_state::{EngineBinding, PatchStore};

use crate::note_router::Engines;

#[derive(Debug)]
struct Entry {
    id: String,
    /// The patch last loaded from the project, to spot changes made outside the editor.
    loaded: Patch,
    volume_db: f64,
    mute: bool,
    solo: bool,
}

#[derive(Debug)]
pub struct TrackEngines {
    controller: Arc<Controller>,
    mixer: RealTrackMixer,
    tracks: Vec<Entry>,
    /// The selected track and the binding of its engine to the editor's patch.
    selected: Option<(String, EngineBinding)>,
    tempo: Option<f64>,
}

impl TrackEngines {
    pub fn new(controller: Arc<Controller>) -> Self {
        TrackEngines {
            controller,
            mixer: RealTrackMixer::new(),
            tracks: Vec::new(),
            selected: None,
            tempo: None,
        }
    }

    /// Brings the engines in line with `project`. `patch` is the editor's patch, which belongs to
    /// the track `selected`.
    pub fn sync(&mut self, project: &Project, selected: &str, patch: &PatchStore) {
        self.remove_gone(project);
        for track in &project.tracks {
            let index = if let Some(i) = self.tracks.iter().position(|e| e.id == track.id) {
                i
            } else {
                let Some(engine) = RealEngine::new(&self.controller, track.patch.clone()) else {
                    // Every slot is taken (MAX_TRACKS); the track stays silent.
                    continue;
                };
                self.mixer.add_track(&track.id, engine);
                self.tracks.push(Entry {
                    id: track.id.clone(),
                    loaded: track.patch.clone(),
                    volume_db: 0.0,
                    mute: false,
                    solo: false,
                });
                self.tracks.len() - 1
            };
            let entry = &mut self.tracks[index];
            if entry.volume_db != track.volume_db {
                entry.volume_db = track.volume_db;
                self.mixer.set_volume_db(&track.id, track.volume_db);
            }
            if entry.mute != track.mute {
                entry.mute = track.mute;
                self.mixer.set_mute(&track.id, track.mute);
            }
            if entry.solo != track.solo {
                entry.solo = track.solo;
                self.mixer.set_solo(&track.id, track.solo);
            }
            if track.id != selected && entry.loaded != track.patch {
                entry.loaded.clone_from(&track.patch);
                if let Some(engine) = self.mixer.engine_mut(&track.id) {
                    engine.load_patch(&track.patch);
                }
            }
        }
        self.bind_selected(selected, patch);
        if self.tempo != Some(project.tempo) {
            self.tempo = Some(project.tempo);
            for entry in &self.tracks {
                if let Some(engine) = self.mixer.engine_mut(&entry.id) {
                    engine.set_tempo(project.tempo);
                }
            }
        }
    }

    fn remove_gone(&mut self, project: &Project) {
        let mixer = &mut self.mixer;
        self.tracks.retain(|e| {
            let keep = project.tracks.iter().any(|t| t.id == e.id);
            if !keep && let Some(mut engine) = mixer.remove_track(&e.id) {
                engine.dispose();
            }
            keep
        });
    }

    fn bind_selected(&mut self, selected: &str, patch: &PatchStore) {
        let Some(engine) = self.mixer.engine_mut(selected) else {
            self.selected = None;
            return;
        };
        match &mut self.selected {
            Some((id, binding)) if id == selected => {
                binding.sync(patch, engine);
            }
            _ => self.selected = Some((selected.to_owned(), EngineBinding::bind(patch, engine))),
        }
        if let Some(entry) = self.tracks.iter_mut().find(|e| e.id == selected) {
            entry.loaded.clone_from(patch.patch());
        }
    }

    /// Track id to engine slot for every track that has an engine (for the transport driver).
    pub fn slots(&self) -> Vec<(String, TrackSlot)> {
        self.mixer.slots()
    }

    /// The selected track, if it has an engine: where new notes go.
    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_ref().map(|(id, _)| id.as_str())
    }

    /// The selected track's engine: what the panel's plots follow.
    pub fn selected_mut(&mut self) -> Option<&mut RealEngine> {
        let id = self.selected.as_ref()?.0.clone();
        self.mixer.engine_mut(&id)
    }

    #[cfg(test)]
    fn engine_mut(&mut self, track_id: &str) -> Option<&mut RealEngine> {
        self.mixer.engine_mut(track_id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.tracks.len()
    }

    /// Silences and frees every engine (quitting).
    pub fn dispose(&mut self) {
        self.mixer.dispose();
        self.tracks.clear();
        self.selected = None;
    }
}

impl Engines for TrackEngines {
    fn track_ids(&self) -> Vec<String> {
        self.tracks.iter().map(|e| e.id.clone()).collect()
    }

    fn engine(&mut self, track_id: &str) -> Option<&mut dyn SynthEngine> {
        self.mixer.engine_mut(track_id).map(|e| e as &mut dyn SynthEngine)
    }
}

#[cfg(test)]
mod tests {
    use synth_core::params::{ParamId, ParamValue};
    use synth_state::Editor;

    use super::*;

    fn cutoff(engines: &mut TrackEngines, id: &str) -> f64 {
        engines.engine_mut(id).unwrap().patch().params.filter_cutoff
    }

    #[test]
    fn builds_one_engine_per_track_and_drops_removed_ones() {
        let mut editor = Editor::default();
        let mut engines = TrackEngines::new(Controller::new());
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(engines.len(), 1);
        editor.project.add_track();
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(engines.len(), 2);
        let first = editor.project.project().tracks[0].id.clone();
        editor.project.remove_track(&first);
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(engines.len(), 1);
        assert!(engines.engine_mut(&first).is_none());
    }

    #[test]
    fn slots_map_every_track_to_its_engine() {
        let mut editor = Editor::default();
        let mut engines = TrackEngines::new(Controller::new());
        editor.project.add_track();
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        let slots = engines.slots();
        let ids: Vec<_> = editor.project.project().tracks.iter().map(|t| t.id.clone()).collect();
        assert_eq!(slots.iter().map(|s| s.0.clone()).collect::<Vec<_>>(), ids);
        for (id, slot) in &slots {
            assert_eq!(engines.engine_mut(id).unwrap().slot(), *slot);
        }
    }

    #[test]
    fn edits_reach_the_selected_engine_and_a_track_switch_rebinds() {
        let mut editor = Editor::default();
        let mut engines = TrackEngines::new(Controller::new());
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        let first = editor.project.selected_track_id().to_owned();
        editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(cutoff(&mut engines, &first), 500.0);

        editor.project.add_track();
        editor.sync();
        let second = editor.project.selected_track_id().to_owned();
        assert_ne!(first, second, "a new track is selected");
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(900.0)).unwrap();
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(cutoff(&mut engines, &second), 900.0);
        assert_eq!(cutoff(&mut engines, &first), 500.0, "the other track keeps its sound");
        assert_eq!(engines.selected_mut().unwrap().slot(), engines.engine_mut(&second).unwrap().slot());
    }

    #[test]
    fn undo_on_an_unselected_track_reloads_its_engine() {
        let mut editor = Editor::default();
        let mut engines = TrackEngines::new(Controller::new());
        let first = editor.project.selected_track_id().to_owned();
        editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        let mut patch = editor.project.project().tracks[0].patch.clone();
        patch.params.set(ParamId::FilterCutoff, ParamValue::Number(700.0)).unwrap();
        editor.project.add_track();
        editor.sync();
        editor.project.set_track_patch(&first, patch);
        editor.sync();
        engines.sync(editor.project.project(), editor.project.selected_track_id(), &editor.patch);
        assert_eq!(cutoff(&mut engines, &first), 700.0);
    }
}
