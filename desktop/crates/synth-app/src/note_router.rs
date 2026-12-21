//! Routes note events to engines (ports `src/app/note-router.ts`, plan R5.7). The keyboard player
//! and the on-screen keyboard only emit events; this decides who plays them and leaves the very
//! same events for the notes store and, later, the recorder.
//!
//! A new note plays on the selected track's engine, but its release goes to the track it started
//! on, however the selection has moved since. Sustain likewise reaches every track that was given
//! the pedal, and panic reaches every track.
//!
//! Events from the sequencer are NOT routed: it schedules its own engines, sample-accurately.

use std::collections::HashMap;

use synth_core::contracts::{AppEvent, NoteSource, SynthEngine};

/// The engines the router plays, by track id.
pub trait Engines {
    fn track_ids(&self) -> Vec<String>;
    /// `None` for a track that no longer exists.
    fn engine(&mut self, track_id: &str) -> Option<&mut dyn SynthEngine>;
}

/// Remembers which track each sounding note and the pedal went to.
#[derive(Debug, Default)]
pub struct NoteRouter {
    /// The track each held (source, pitch) started on.
    notes: HashMap<(NoteSource, u8), String>,
    /// The tracks given sustain-down and not yet sustain-up.
    sustained: Vec<String>,
    pedal: bool,
}

impl NoteRouter {
    /// Plays one bus event; new notes go to the `selected` track. Returns true when an engine was
    /// told something.
    pub fn route(&mut self, event: &AppEvent, selected: Option<&str>, engines: &mut impl Engines) -> bool {
        match *event {
            AppEvent::NoteOn { source, .. }
            | AppEvent::NoteOff { source, .. }
            | AppEvent::Sustain { source, .. }
                if source == NoteSource::Sequencer =>
            {
                false
            }
            AppEvent::NoteOn { pitch, velocity, source, .. } => {
                let key = (source, pitch);
                let mut told = false;
                if self.notes.get(&key).is_some_and(|t| Some(t.as_str()) != selected) {
                    told = self.release(key, engines);
                }
                let Some(track) = selected else { return told };
                let Some(engine) = engines.engine(track) else { return told };
                if self.pedal && !self.sustained.iter().any(|t| t == track) {
                    engine.set_sustain(true, None);
                    self.sustained.push(track.to_owned());
                }
                engine.note_on(pitch, velocity, None);
                self.notes.insert(key, track.to_owned());
                true
            }
            AppEvent::NoteOff { pitch, source, .. } => self.release((source, pitch), engines),
            AppEvent::Sustain { down: true, .. } => {
                self.pedal = true;
                let Some(track) = selected else { return false };
                let Some(engine) = engines.engine(track) else { return false };
                engine.set_sustain(true, None);
                if !self.sustained.iter().any(|t| t == track) {
                    self.sustained.push(track.to_owned());
                }
                true
            }
            AppEvent::Sustain { down: false, .. } => {
                self.pedal = false;
                let mut told = false;
                for track in std::mem::take(&mut self.sustained) {
                    if let Some(engine) = engines.engine(&track) {
                        engine.set_sustain(false, None);
                        told = true;
                    }
                }
                told
            }
            AppEvent::Panic { .. } => {
                let mut told = false;
                for track in engines.track_ids() {
                    if let Some(engine) = engines.engine(&track) {
                        engine.all_notes_off();
                        // The pedal is forgotten below, so lift it or it would stay down.
                        if self.sustained.contains(&track) {
                            engine.set_sustain(false, None);
                        }
                        told = true;
                    }
                }
                *self = Self::default();
                told
            }
            _ => false,
        }
    }

    /// Drops what was remembered about tracks that no longer exist.
    pub fn forget_missing(&mut self, engines: &mut impl Engines) {
        self.notes.retain(|_, track| engines.engine(track).is_some());
        self.sustained.retain(|track| engines.engine(track).is_some());
    }

    fn release(&mut self, key: (NoteSource, u8), engines: &mut impl Engines) -> bool {
        let Some(track) = self.notes.remove(&key) else { return false };
        let Some(engine) = engines.engine(&track) else { return false };
        engine.note_off(key.1, None);
        true
    }
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::{Patch, Seconds};
    use synth_core::mock::{MockCall, MockEngine};

    use super::*;

    /// Mock engines by track id; `a` is the selected one unless a test says otherwise.
    struct Mocks(Vec<(&'static str, MockEngine)>);

    impl Mocks {
        fn new(ids: &[&'static str]) -> Self {
            Mocks(ids.iter().map(|&id| (id, MockEngine::new(Patch::default()))).collect())
        }

        fn mock(&self, id: &str) -> &MockEngine {
            &self.0.iter().find(|e| e.0 == id).unwrap().1
        }
    }

    impl Engines for Mocks {
        fn track_ids(&self) -> Vec<String> {
            self.0.iter().map(|e| e.0.to_owned()).collect()
        }

        fn engine(&mut self, track_id: &str) -> Option<&mut dyn SynthEngine> {
            let entry = self.0.iter_mut().find(|e| e.0 == track_id)?;
            Some(&mut entry.1)
        }
    }

    fn sustain(down: bool) -> AppEvent {
        AppEvent::Sustain { down, source: NoteSource::Keyboard, audio_time: Seconds(0.0) }
    }

    fn panic() -> AppEvent {
        AppEvent::Panic { audio_time: Seconds(0.0) }
    }

    fn pedal_calls(engine: &MockEngine) -> Vec<bool> {
        engine
            .calls
            .iter()
            .filter_map(|c| match c {
                MockCall::SetSustain { down, .. } => Some(*down),
                _ => None,
            })
            .collect()
    }

    fn on(pitch: u8, source: NoteSource) -> AppEvent {
        AppEvent::NoteOn { pitch, velocity: 90, source, audio_time: Seconds(0.0), track_id: None }
    }

    fn off(pitch: u8, source: NoteSource) -> AppEvent {
        AppEvent::NoteOff { pitch, source, audio_time: Seconds(0.0), track_id: None }
    }

    #[test]
    fn plays_keyboard_and_onscreen_notes_on_the_selected_engine() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a", "b"]));
        assert!(router.route(&on(60, NoteSource::Keyboard), Some("a"), &mut m));
        assert!(router.route(&on(64, NoteSource::Onscreen), Some("a"), &mut m));
        assert_eq!(m.mock("a").sounding_pitches(), vec![60, 64]);
        assert_eq!(m.mock("b").calls, []);
        router.route(&off(60, NoteSource::Keyboard), Some("a"), &mut m);
        assert_eq!(m.mock("a").sounding_pitches(), vec![64]);
    }

    #[test]
    fn releases_a_note_on_the_track_it_started_on() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a", "b"]));
        router.route(&on(60, NoteSource::Keyboard), Some("a"), &mut m);
        assert!(router.route(&off(60, NoteSource::Keyboard), Some("b"), &mut m));
        assert_eq!(m.mock("a").sounding_pitches(), Vec::<u8>::new());
        assert_eq!(m.mock("b").calls, []);
    }

    #[test]
    fn leaves_sequencer_notes_to_the_sequencer() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a"]));
        assert!(!router.route(&on(60, NoteSource::Sequencer), Some("a"), &mut m));
        assert!(!router.route(&off(60, NoteSource::Sequencer), Some("a"), &mut m));
        let sustain =
            AppEvent::Sustain { down: true, source: NoteSource::Sequencer, audio_time: Seconds(0.0) };
        assert!(!router.route(&sustain, Some("a"), &mut m));
        assert_eq!(m.mock("a").calls, []);
    }

    #[test]
    fn routes_sustain_and_panic() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a", "b"]));
        router.route(&sustain(true), Some("a"), &mut m);
        router.route(&on(60, NoteSource::Keyboard), Some("a"), &mut m);
        assert!(router.route(&panic(), Some("b"), &mut m));
        for id in ["a", "b"] {
            assert!(m.mock(id).calls.iter().any(|c| matches!(c, MockCall::AllNotesOff)));
        }
        assert_eq!(m.mock("a").sounding_pitches(), Vec::<u8>::new());
        assert_eq!(pedal_calls(m.mock("a")), [true, false]);
        assert_eq!(pedal_calls(m.mock("b")), [] as [bool; 0]);
        // Nothing is remembered: the key-up after Esc reaches no engine, and the pedal is up.
        assert!(!router.route(&off(60, NoteSource::Keyboard), Some("b"), &mut m));
        router.route(&on(62, NoteSource::Keyboard), Some("b"), &mut m);
        assert_eq!(pedal_calls(m.mock("b")), [] as [bool; 0]);
    }

    #[test]
    fn gives_the_pedal_to_a_track_played_while_it_is_down_and_lifts_it_everywhere() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a", "b", "c"]));
        router.route(&sustain(true), Some("a"), &mut m);
        router.route(&on(60, NoteSource::Keyboard), Some("b"), &mut m);
        router.route(&on(62, NoteSource::Keyboard), Some("b"), &mut m);
        assert!(router.route(&sustain(false), Some("c"), &mut m));
        assert_eq!(pedal_calls(m.mock("a")), [true, false]);
        assert_eq!(pedal_calls(m.mock("b")), [true, false]);
        assert_eq!(m.mock("c").calls, []);
    }

    #[test]
    fn ignores_tracks_that_no_longer_exist() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a", "b"]));
        router.route(&sustain(true), Some("a"), &mut m);
        router.route(&on(60, NoteSource::Keyboard), Some("a"), &mut m);
        m.0.remove(0);
        router.forget_missing(&mut m);
        assert!(!router.route(&off(60, NoteSource::Keyboard), Some("b"), &mut m));
        assert!(!router.route(&sustain(false), Some("b"), &mut m));
        assert_eq!(m.mock("b").calls, []);
    }

    #[test]
    fn ignores_events_that_are_not_notes() {
        let (mut router, mut m) = (NoteRouter::default(), Mocks::new(&["a"]));
        assert!(!router.route(&AppEvent::PatchLoad { track_id: None }, Some("a"), &mut m));
        assert_eq!(m.mock("a").calls, []);
    }
}
