//! Routes note events to an engine (ports `src/app/note-router.ts`, plan R5.7). The keyboard player
//! and the on-screen keyboard only emit events; this decides who plays them (the selected track's
//! engine) and leaves the very same events for the notes store and, later, the recorder.
//!
//! Events from the sequencer are NOT routed: it schedules its own engines, sample-accurately.

use synth_core::contracts::{AppEvent, NoteSource, SynthEngine};

/// Plays one bus event on `engine`. Returns true when the engine was told something.
pub fn route(event: &AppEvent, engine: &mut dyn SynthEngine) -> bool {
    match *event {
        AppEvent::NoteOn { source, .. }
        | AppEvent::NoteOff { source, .. }
        | AppEvent::Sustain { source, .. }
            if source == NoteSource::Sequencer =>
        {
            false
        }
        AppEvent::NoteOn { pitch, velocity, .. } => {
            engine.note_on(pitch, velocity, None);
            true
        }
        AppEvent::NoteOff { pitch, .. } => {
            engine.note_off(pitch, None);
            true
        }
        AppEvent::Sustain { down, .. } => {
            engine.set_sustain(down, None);
            true
        }
        AppEvent::Panic { .. } => {
            engine.all_notes_off();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::{Patch, Seconds};
    use synth_core::mock::{MockCall, MockEngine};

    use super::*;

    fn on(pitch: u8, source: NoteSource) -> AppEvent {
        AppEvent::NoteOn { pitch, velocity: 90, source, audio_time: Seconds(0.0), track_id: None }
    }

    fn off(pitch: u8, source: NoteSource) -> AppEvent {
        AppEvent::NoteOff { pitch, source, audio_time: Seconds(0.0), track_id: None }
    }

    #[test]
    fn plays_keyboard_and_onscreen_notes_on_the_engine() {
        let mut engine = MockEngine::new(Patch::default());
        assert!(route(&on(60, NoteSource::Keyboard), &mut engine));
        assert!(route(&on(64, NoteSource::Onscreen), &mut engine));
        assert_eq!(engine.sounding_pitches(), vec![60, 64]);
        route(&off(60, NoteSource::Keyboard), &mut engine);
        assert_eq!(engine.sounding_pitches(), vec![64]);
    }

    #[test]
    fn leaves_sequencer_notes_to_the_sequencer() {
        let mut engine = MockEngine::new(Patch::default());
        assert!(!route(&on(60, NoteSource::Sequencer), &mut engine));
        assert!(!route(&off(60, NoteSource::Sequencer), &mut engine));
        let sustain =
            AppEvent::Sustain { down: true, source: NoteSource::Sequencer, audio_time: Seconds(0.0) };
        assert!(!route(&sustain, &mut engine));
        assert_eq!(engine.calls, []);
    }

    #[test]
    fn routes_sustain_and_panic() {
        let mut engine = MockEngine::new(Patch::default());
        route(
            &AppEvent::Sustain { down: true, source: NoteSource::Keyboard, audio_time: Seconds(0.0) },
            &mut engine,
        );
        route(&on(60, NoteSource::Keyboard), &mut engine);
        route(&AppEvent::Panic { audio_time: Seconds(0.0) }, &mut engine);
        assert_eq!(engine.sounding_pitches(), Vec::<u8>::new());
        assert!(engine.calls.iter().any(|c| matches!(c, MockCall::SetSustain { down: true, .. })));
        assert!(engine.calls.iter().any(|c| matches!(c, MockCall::AllNotesOff)));
    }

    #[test]
    fn ignores_events_that_are_not_notes() {
        let mut engine = MockEngine::new(Patch::default());
        assert!(!route(&AppEvent::PatchLoad { track_id: None }, &mut engine));
        assert_eq!(engine.calls, []);
    }
}
