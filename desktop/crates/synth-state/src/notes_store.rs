//! Which notes are sounding right now, for display (ports `src/state/notes-store.ts`): key
//! highlights and the note-name readout. Driven only by bus events, so it works the same for the
//! laptop keyboard, the mouse and the sequencer.
//!
//! Feed it with [`NotesStore::handle`], or let [`NotesStore::subscribe`] do that from an `EventBus`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use synth_core::contracts::{AppEvent, EventBus, EventKind, Subscription};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotesStore {
    /// Pitches currently down, with a count per pitch (two sources can hold the same note).
    held: BTreeMap<u8, u32>,
    last: Option<u8>,
    sustain: bool,
    revision: u64,
}

impl NotesStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pitches currently down, lowest first.
    pub fn held(&self) -> impl Iterator<Item = u8> + '_ {
        self.held.keys().copied()
    }

    pub fn is_held(&self, pitch: u8) -> bool {
        self.held.contains_key(&pitch)
    }

    pub fn held_count(&self) -> usize {
        self.held.len()
    }

    /// Most recently struck pitch. It stays after release, so the readout does not blink out.
    pub fn last(&self) -> Option<u8> {
        self.last
    }

    pub fn sustain(&self) -> bool {
        self.sustain
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies one bus event. Other kinds of event are ignored.
    pub fn handle(&mut self, event: &AppEvent) {
        match *event {
            AppEvent::NoteOn { pitch, .. } => {
                *self.held.entry(pitch).or_insert(0) += 1;
                self.last = Some(pitch);
            }
            AppEvent::NoteOff { pitch, .. } => match self.held.get_mut(&pitch) {
                // A stray note-off (nothing held) changes nothing.
                None => return,
                Some(1) => {
                    self.held.remove(&pitch);
                }
                Some(n) => *n -= 1,
            },
            AppEvent::Sustain { down, .. } => self.sustain = down,
            AppEvent::Panic { .. } => {
                self.held.clear();
                self.sustain = false;
            }
            _ => return,
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Feeds `store` from `bus`. Pass the subscriptions to `EventBus::off` to stop listening.
    pub fn subscribe(store: &Rc<RefCell<NotesStore>>, bus: &mut EventBus) -> Vec<Subscription> {
        [EventKind::NoteOn, EventKind::NoteOff, EventKind::Sustain, EventKind::Panic]
            .into_iter()
            .map(|kind| {
                let store = Rc::clone(store);
                bus.on(kind, move |e| store.borrow_mut().handle(e))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use synth_core::contracts::{NoteSource, Seconds};

    use super::*;

    fn on(pitch: u8, source: NoteSource) -> AppEvent {
        AppEvent::NoteOn { pitch, velocity: 100, source, audio_time: Seconds(0.0), track_id: None }
    }

    fn off(pitch: u8) -> AppEvent {
        AppEvent::NoteOff { pitch, source: NoteSource::Keyboard, audio_time: Seconds(0.0), track_id: None }
    }

    fn setup() -> (Rc<RefCell<NotesStore>>, EventBus, Vec<Subscription>) {
        let store = Rc::new(RefCell::new(NotesStore::new()));
        let mut bus = EventBus::new();
        let subs = NotesStore::subscribe(&store, &mut bus);
        (store, bus, subs)
    }

    #[test]
    fn tracks_held_notes_and_the_most_recent_one() {
        let (store, mut bus, _) = setup();
        bus.emit(&on(60, NoteSource::Keyboard));
        bus.emit(&on(64, NoteSource::Keyboard));
        assert_eq!(store.borrow().held().collect::<Vec<_>>(), [60, 64]);
        assert_eq!(store.borrow().last(), Some(64));
        bus.emit(&off(64));
        assert_eq!(store.borrow().held().collect::<Vec<_>>(), [60]);
        assert_eq!(store.borrow().last(), Some(64)); // the readout stays
    }

    #[test]
    fn counts_the_same_pitch_from_two_sources_and_clears_it_when_both_let_go() {
        let (store, mut bus, _) = setup();
        bus.emit(&on(60, NoteSource::Keyboard));
        bus.emit(&on(60, NoteSource::Onscreen));
        bus.emit(&off(60));
        assert!(store.borrow().is_held(60));
        bus.emit(&off(60));
        assert!(!store.borrow().is_held(60));
    }

    #[test]
    fn ignores_a_stray_note_off_and_a_panic_clears_everything() {
        let (store, mut bus, _) = setup();
        bus.emit(&off(61));
        assert_eq!(store.borrow().held_count(), 0);
        assert_eq!(store.borrow().revision(), 0);
        bus.emit(&on(60, NoteSource::Keyboard));
        bus.emit(&AppEvent::Sustain { down: true, source: NoteSource::Keyboard, audio_time: Seconds(0.0) });
        assert!(store.borrow().sustain());
        bus.emit(&AppEvent::Panic { audio_time: Seconds(0.0) });
        assert_eq!(store.borrow().held_count(), 0);
        assert!(!store.borrow().sustain());
    }

    #[test]
    fn stops_listening_after_unsubscribing() {
        let (store, mut bus, subs) = setup();
        for s in subs {
            bus.off(s);
        }
        bus.emit(&on(60, NoteSource::Keyboard));
        assert_eq!(store.borrow().held_count(), 0);
    }
}
