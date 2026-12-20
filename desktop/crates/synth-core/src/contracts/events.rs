//! Typed event bus (plan R0.3, LOCKED; ports `src/core/contracts/events.ts`). The only channel
//! between keyboard, sequencer, recorder and on-screen displays; UI and audio never import each other.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::time::Seconds;
use crate::params::{ParamId, ParamValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteSource {
    Keyboard,
    Onscreen,
    /// Scheduled by the sequencer; the note router deliberately does not route these.
    Sequencer,
    Audition,
    Midi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportState {
    Stopped,
    CountIn,
    Playing,
    Recording,
}

/// Everything that travels on the bus. `audio_time` is on the audio clock so the recorder can
/// quantise and compensate latency.
#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    NoteOn {
        pitch: u8,
        velocity: u8,
        source: NoteSource,
        audio_time: Seconds,
        track_id: Option<String>,
    },
    NoteOff {
        pitch: u8,
        source: NoteSource,
        audio_time: Seconds,
        track_id: Option<String>,
    },
    Sustain {
        down: bool,
        source: NoteSource,
        audio_time: Seconds,
    },
    Panic {
        audio_time: Seconds,
    },
    Transport {
        state: TransportState,
    },
    ParamChange {
        id: ParamId,
        value: ParamValue,
        track_id: Option<String>,
    },
    /// The selected track's patch was replaced wholesale (preset load, "Set it up", undo).
    PatchLoad {
        track_id: Option<String>,
    },
}

/// The kind of an [`AppEvent`], to subscribe to one kind only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    NoteOn,
    NoteOff,
    Sustain,
    Panic,
    Transport,
    ParamChange,
    PatchLoad,
}

impl AppEvent {
    pub fn kind(&self) -> EventKind {
        match self {
            AppEvent::NoteOn { .. } => EventKind::NoteOn,
            AppEvent::NoteOff { .. } => EventKind::NoteOff,
            AppEvent::Sustain { .. } => EventKind::Sustain,
            AppEvent::Panic { .. } => EventKind::Panic,
            AppEvent::Transport { .. } => EventKind::Transport,
            AppEvent::ParamChange { .. } => EventKind::ParamChange,
            AppEvent::PatchLoad { .. } => EventKind::PatchLoad,
        }
    }
}

/// Returned by [`EventBus::on`]; pass it to [`EventBus::off`] to unsubscribe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Subscription(u64);

type Listener = Box<dyn FnMut(&AppEvent)>;

/// Single-threaded, owned by the UI thread. Tests create their own bus.
#[derive(Default)]
pub struct EventBus {
    listeners: Vec<(Subscription, EventKind, Listener)>,
    next_id: u64,
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus").field("listeners", &self.listeners.len()).finish_non_exhaustive()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribes to one kind of event.
    pub fn on(&mut self, kind: EventKind, listener: impl FnMut(&AppEvent) + 'static) -> Subscription {
        let id = Subscription(self.next_id);
        self.next_id += 1;
        self.listeners.push((id, kind, Box::new(listener)));
        id
    }

    pub fn off(&mut self, subscription: Subscription) {
        self.listeners.retain(|(id, ..)| *id != subscription);
    }

    /// Listeners run in subscription order; one panicking listener never blocks the rest.
    pub fn emit(&mut self, event: &AppEvent) {
        let kind = event.kind();
        for (_, k, listener) in &mut self.listeners {
            if *k == kind && catch_unwind(AssertUnwindSafe(|| listener(event))).is_err() {
                eprintln!("[events] listener for {kind:?} panicked");
            }
        }
    }

    pub fn clear(&mut self) {
        self.listeners.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn delivers_by_kind_in_order_and_survives_a_panicking_listener() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        let s1 = seen.clone();
        bus.on(EventKind::Panic, move |_| s1.borrow_mut().push("first"));
        bus.on(EventKind::Panic, |_| panic!("boom"));
        let s2 = seen.clone();
        let sub = bus.on(EventKind::Panic, move |_| s2.borrow_mut().push("third"));
        let s3 = seen.clone();
        bus.on(EventKind::Transport, move |_| s3.borrow_mut().push("transport"));

        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        bus.emit(&AppEvent::Panic { audio_time: Seconds(0.0) });
        std::panic::set_hook(prev);
        assert_eq!(*seen.borrow(), ["first", "third"]);

        bus.off(sub);
        bus.emit(&AppEvent::Transport { state: TransportState::Playing });
        assert_eq!(*seen.borrow(), ["first", "third", "transport"]);
    }
}
