//! "Try this" experiments (ports `src/state/try-this.ts`, plan T4.3): apply a patch diff, play a
//! demo note, and compare before and after.
//!
//!   A = the learner's patch before "Set it up"      B = the same patch with the experiment applied
//!
//! Set up applies B. A/B swaps between them (keeping any edits made to the side being left). Undo
//! puts back exactly A. Demo notes never overlap or stick: a new one first ends the previous.
//!
//! The A and B slots are patches of ONE track. When another track is selected ([`TryThisStore::sync`])
//! the experiment simply ends: A/B and Undo would otherwise load the first track's patch into the
//! new track's editor. The change itself stays undoable with the app's own undo.
//!
//! The TS store ended the demo note with a timer. Here the caller passes the audio time to each call
//! and to [`TryThisStore::tick`], which ends the note once [`DEMO_NOTE_SECONDS`] have passed. Note
//! events are queued and handed out by [`TryThisStore::take_events`].

use synth_core::contracts::{AppEvent, NoteSource, Patch, Seconds};
use synth_core::params::{ParamId, ParamValue};

use crate::PatchStore;

pub const DEMO_NOTE_SECONDS: Seconds = Seconds(1.4);

/// Which side of the comparison is loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AbSide {
    /// The learner's sound from before.
    A,
    /// The experiment.
    #[default]
    B,
}

#[derive(Debug, Clone)]
struct Slots {
    a: Patch,
    b: Patch,
    track_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct TryThisStore {
    /// `(entry id, index)` of the experiment that is set up.
    active: Option<(String, usize)>,
    showing: AbSide,
    slots: Option<Slots>,
    note: Option<u8>,
    /// The demo note sounding and when it ends.
    sounding: Option<(u8, Seconds)>,
    events: Vec<AppEvent>,
    revision: u64,
}

impl TryThisStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// The experiment that is set up, as `(entry id, index)`.
    pub fn active(&self) -> Option<(&str, usize)> {
        self.active.as_ref().map(|(id, i)| (id.as_str(), *i))
    }

    pub fn is_active(&self, entry_id: &str, index: usize) -> bool {
        self.active() == Some((entry_id, index))
    }

    pub fn showing(&self) -> AbSide {
        self.showing
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies experiment `(entry id, index)` to the patch of track `track_id` and plays its note.
    pub fn set_up(
        &mut self,
        (entry_id, index): (&str, usize),
        changes: &[(ParamId, ParamValue)],
        note: Option<u8>,
        patch: &mut PatchStore,
        track_id: &str,
        now: Seconds,
    ) {
        self.stop_note(now);
        // A second experiment starts from the learner's real patch, not the previous demo.
        let base = self.slots.take().map_or_else(|| patch.patch().clone(), |s| s.a);
        let mut after = base.clone();
        for &(id, value) in changes {
            // The validator checks every value against the registry; global ones are not in a patch.
            let _ = after.params.set(id, value);
        }
        patch.load_patch(&after);
        self.slots = Some(Slots { a: base, b: after, track_id: track_id.to_owned() });
        self.note = note;
        self.active = Some((entry_id.to_owned(), index));
        self.showing = AbSide::B;
        self.bump();
        self.play_note(now);
    }

    /// Swaps between A and B, keeping edits made to the side being left, and replays the note.
    pub fn toggle(&mut self, patch: &mut PatchStore, now: Seconds) {
        let Some(slots) = &mut self.slots else { return };
        let next = match self.showing {
            AbSide::A => {
                slots.a = patch.patch().clone();
                AbSide::B
            }
            AbSide::B => {
                slots.b = patch.patch().clone();
                AbSide::A
            }
        };
        patch.load_patch(match next {
            AbSide::A => &slots.a,
            AbSide::B => &slots.b,
        });
        self.showing = next;
        self.bump();
        self.play_note(now);
    }

    /// Puts back exactly the patch from before and ends the experiment.
    pub fn undo(&mut self, patch: &mut PatchStore, now: Seconds) {
        self.stop_note(now);
        if let Some(slots) = self.slots.take() {
            patch.load_patch(&slots.a);
            self.end();
        }
    }

    /// Plays the demo note again.
    pub fn play(&mut self, now: Seconds) {
        self.play_note(now);
    }

    /// Whether the demo note is sounding (so [`tick`](Self::tick) is still needed to end it).
    pub fn sounding(&self) -> bool {
        self.sounding.is_some()
    }

    /// Ends the demo note once it has sounded for [`DEMO_NOTE_SECONDS`].
    pub fn tick(&mut self, now: Seconds) {
        if self.sounding.is_some_and(|(_, until)| now >= until) {
            self.stop_note(now);
        }
    }

    /// Ends the experiment when a track other than the one it was set up on is selected.
    pub fn sync(&mut self, selected_track_id: &str, now: Seconds) {
        if self.slots.as_ref().is_some_and(|s| s.track_id != selected_track_id) {
            self.stop_note(now);
            self.slots = None;
            self.end();
        }
    }

    /// Note events to emit on the bus (and route to the engine), oldest first.
    pub fn take_events(&mut self) -> Vec<AppEvent> {
        std::mem::take(&mut self.events)
    }

    fn end(&mut self) {
        self.active = None;
        self.showing = AbSide::B;
        self.bump();
    }

    fn stop_note(&mut self, now: Seconds) {
        if let Some((pitch, _)) = self.sounding.take() {
            self.events.push(AppEvent::NoteOff {
                pitch,
                source: NoteSource::Audition,
                audio_time: now,
                track_id: None,
            });
        }
    }

    fn play_note(&mut self, now: Seconds) {
        self.stop_note(now);
        let Some(pitch) = self.note else { return };
        self.events.push(AppEvent::NoteOn {
            pitch,
            velocity: 100,
            source: NoteSource::Audition,
            audio_time: now,
            track_id: None,
        });
        self.sounding = Some((pitch, now + DEMO_NOTE_SECONDS));
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use synth_core::params::ParamValue::{Bool, Enum, Number};

    use super::*;
    use crate::Editor;

    const TRACK: &str = "t1";

    fn at(x: f64) -> Seconds {
        Seconds(x)
    }

    fn exp() -> Vec<(ParamId, ParamValue)> {
        vec![(ParamId::FilterCutoff, Number(500.0)), (ParamId::LfoSync, Bool(true))]
    }

    fn log(store: &mut TryThisStore) -> Vec<String> {
        store
            .take_events()
            .into_iter()
            .map(|e| match e {
                AppEvent::NoteOn { pitch, source, .. } => format!("on {pitch} {source:?}"),
                AppEvent::NoteOff { pitch, .. } => format!("off {pitch}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn get(patch: &PatchStore, id: ParamId) -> Option<ParamValue> {
        patch.patch().params.get(id)
    }

    #[test]
    fn set_up_changes_only_the_listed_parameters_and_plays_the_demo_note() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        patch.set_param(ParamId::OscAWaveform, Enum("square")).unwrap();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        assert_eq!(get(&patch, ParamId::FilterCutoff), Some(Number(500.0)));
        assert_eq!(get(&patch, ParamId::LfoSync), Some(Bool(true)));
        assert_eq!(get(&patch, ParamId::OscAWaveform), Some(Enum("square")));
        assert_eq!(log(&mut s), ["on 60 Audition"]);
        assert_eq!(s.active(), Some(("filter", 0)));
        assert_eq!(s.showing(), AbSide::B);
    }

    #[test]
    fn ends_the_demo_note_by_itself_and_never_leaves_a_note_stuck() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        s.tick(at(1.0));
        assert_eq!(log(&mut s), ["on 60 Audition"]);
        s.tick(DEMO_NOTE_SECONDS);
        assert_eq!(log(&mut s), ["off 60"]);
        s.play(at(2.0));
        s.play(at(2.1)); // a second play first ends the first note
        assert_eq!(log(&mut s), ["on 60 Audition", "off 60", "on 60 Audition"]);
        s.tick(at(2.1) + DEMO_NOTE_SECONDS);
        assert_eq!(log(&mut s), ["off 60"]);
    }

    #[test]
    fn an_experiment_with_no_note_changes_the_sound_silently() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        s.set_up(("x", 0), &exp(), None, &mut patch, TRACK, at(0.0));
        assert_eq!(log(&mut s), Vec::<String>::new());
        assert_eq!(get(&patch, ParamId::FilterCutoff), Some(Number(500.0)));
    }

    #[test]
    fn ab_toggles_between_before_and_after_replaying_the_note_each_time() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        s.toggle(&mut patch, at(0.1));
        assert_eq!(get(&patch, ParamId::FilterCutoff), Some(Number(8000.0)));
        assert_eq!(s.showing(), AbSide::A);
        s.toggle(&mut patch, at(0.2));
        assert_eq!(get(&patch, ParamId::FilterCutoff), Some(Number(500.0)));
        let events = log(&mut s);
        assert_eq!(events.iter().filter(|l| l.starts_with("on")).count(), 3);
        for pair in events.windows(2) {
            if pair[1].starts_with("on") {
                assert!(pair[0].starts_with("off"), "{events:?}");
            }
        }
    }

    #[test]
    fn keeps_edits_made_on_one_side_when_switching_away_and_back() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        patch.set_param(ParamId::FilterCutoff, Number(777.0)).unwrap();
        s.toggle(&mut patch, at(0.0));
        s.toggle(&mut patch, at(0.0));
        assert_eq!(get(&patch, ParamId::FilterCutoff), Some(Number(777.0)));
    }

    #[test]
    fn toggle_does_nothing_before_an_experiment_is_set_up() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        s.toggle(&mut patch, at(0.0));
        assert_eq!(log(&mut s), Vec::<String>::new());
        assert_eq!(patch.revision(), 0);
    }

    #[test]
    fn undo_restores_the_exact_patch_from_before_and_clears_the_experiment() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        patch.set_param(ParamId::MixOscB, Number(0.3)).unwrap();
        let before = patch.patch().clone();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        s.undo(&mut patch, at(0.5));
        assert_eq!(patch.patch(), &before);
        assert_eq!(s.active(), None);
        // and stops the demo note that was still sounding
        assert_eq!(log(&mut s).last().map(String::as_str), Some("off 60"));
        s.tick(at(10.0));
        assert_eq!(log(&mut s), Vec::<String>::new());
    }

    #[test]
    fn after_two_experiments_undo_returns_to_the_learners_own_patch() {
        let mut patch = PatchStore::default();
        let mut s = TryThisStore::new();
        let before = patch.patch().clone();
        s.set_up(("filter", 0), &exp(), Some(60), &mut patch, TRACK, at(0.0));
        s.set_up(
            ("filter", 1),
            &[(ParamId::FilterCutoff, Number(100.0))],
            Some(60),
            &mut patch,
            TRACK,
            at(0.0),
        );
        assert_eq!(get(&patch, ParamId::LfoSync), Some(Bool(false))); // the first demo's change is gone
        s.undo(&mut patch, at(0.0));
        assert_eq!(patch.patch(), &before);
    }

    #[test]
    fn selecting_another_track_ends_the_experiment() {
        let mut editor = Editor::default();
        let mut s = TryThisStore::new();
        let a = editor.project.selected_track_id().to_owned();
        s.set_up(("filter", 0), &exp(), Some(60), &mut editor.patch, &a, at(0.0));
        editor.sync();
        s.sync(editor.project.selected_track_id(), at(0.0));
        assert!(s.active().is_some(), "staying on the track keeps the experiment");

        editor.project.add_track(); // selects track B, which shows its own sound
        editor.sync();
        s.sync(editor.project.selected_track_id(), at(0.1));
        assert_eq!(get(&editor.patch, ParamId::FilterCutoff), Some(Number(8000.0)));
        assert_eq!(s.active(), None);
        assert_eq!(log(&mut s).last().map(String::as_str), Some("off 60"));

        editor.patch.set_param(ParamId::FilterCutoff, Number(1234.0)).unwrap(); // an edit on B
        s.undo(&mut editor.patch, at(0.2));
        s.toggle(&mut editor.patch, at(0.2));
        assert_eq!(get(&editor.patch, ParamId::FilterCutoff), Some(Number(1234.0))); // both no-ops
        editor.sync();

        editor.project.select_track(&a);
        editor.sync();
        assert_eq!(get(&editor.patch, ParamId::FilterCutoff), Some(Number(500.0))); // A keeps it
    }
}
