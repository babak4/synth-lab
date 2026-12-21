//! Transport store (ports `src/state/transport-store.ts`, plan T5.2): play, stop, return to start,
//! the resting playhead, and the metronome and count-in switches. The loop switch lives in the
//! project (`loop_region.enabled`, saved with the song); [`TransportStore::set_loop`] writes it.
//!
//! The store never touches audio. A [`TransportDriver`] (the control side of the sequencer) does the
//! playing; attach one with [`TransportStore::attach_driver`]. Driver events arrive on another
//! thread's terms, so they are queued and applied by [`TransportStore::pump`], called once a frame.
//! Phase changes are queued as `AppEvent::Transport` for the caller to emit (`take_events`).

use std::sync::{Arc, Mutex, PoisonError};

use synth_core::contracts::{AppEvent, ListenerId, Project, Ticks, TransportState};
use synth_core::transport::{DriverEvent, TransportDriver, song_end_tick};

use crate::ProjectStore;

type Inbox = Arc<Mutex<Vec<DriverEvent>>>;

pub struct TransportStore {
    state: TransportState,
    /// Resting playhead in song ticks: where play starts from, and where a stop left it.
    start_tick: f64,
    metronome: bool,
    count_in: bool,
    driver: Option<(Box<dyn TransportDriver>, ListenerId)>,
    inbox: Inbox,
    events: Vec<AppEvent>,
    revision: u64,
}

impl std::fmt::Debug for TransportStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransportStore")
            .field("state", &self.state)
            .field("start_tick", &self.start_tick)
            .field("metronome", &self.metronome)
            .field("count_in", &self.count_in)
            .field("driver", &self.driver.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for TransportStore {
    fn default() -> Self {
        TransportStore {
            state: TransportState::Stopped,
            start_tick: 0.0,
            metronome: false,
            count_in: false,
            driver: None,
            inbox: Arc::default(),
            events: Vec::new(),
            revision: 0,
        }
    }
}

impl TransportStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stopped, count-in (clicks before the start) or playing.
    pub fn state(&self) -> TransportState {
        self.state
    }

    pub fn start_tick(&self) -> f64 {
        self.start_tick
    }

    pub fn metronome(&self) -> bool {
        self.metronome
    }

    /// Whether play from stopped begins with a one-bar count-in.
    pub fn count_in(&self) -> bool {
        self.count_in
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether sound is being produced or about to be (count-in or playing).
    pub fn is_running(&self) -> bool {
        self.state != TransportState::Stopped
    }

    /// Starts from the resting playhead. `count_in` overrides the switch (recording asks for one).
    pub fn play(&mut self, project: &Project, count_in: Option<bool>) {
        if self.is_running() {
            return;
        }
        // Playing from the very end would stop at once, so start over instead.
        let end = song_end_tick(project.length_bars, project.time_signature).0 as f64;
        let from = if self.start_tick >= end { 0.0 } else { self.start_tick.max(0.0) };
        let count_in = count_in.unwrap_or(self.count_in);
        self.set_phase(if count_in { TransportState::CountIn } else { TransportState::Playing }, from);
        if let Some((driver, _)) = &mut self.driver {
            driver.start(to_ticks(from), count_in);
        }
    }

    /// Stops and leaves the playhead where it is.
    pub fn stop(&mut self) {
        if !self.is_running() {
            return;
        }
        let at = self.position();
        if let Some((driver, _)) = &mut self.driver {
            driver.stop();
        }
        self.set_phase(TransportState::Stopped, at);
    }

    /// Plays if stopped, stops if running.
    pub fn toggle(&mut self, project: &Project) {
        if self.is_running() { self.stop() } else { self.play(project, None) }
    }

    /// Moves the playhead to the start; keeps playing if it was playing.
    pub fn return_to_start(&mut self) {
        self.seek(0.0);
    }

    /// Moves the playhead; keeps playing if it was playing (and skips what is left of a count-in).
    pub fn seek(&mut self, tick: f64) {
        let to = tick.max(0.0);
        if !self.is_running() {
            if self.start_tick != to {
                self.start_tick = to;
                self.bump();
            }
            return;
        }
        if let Some((driver, _)) = &mut self.driver {
            driver.seek(to_ticks(to));
        }
        self.set_phase(TransportState::Playing, to);
    }

    pub fn set_metronome(&mut self, on: bool) {
        if self.metronome != on {
            self.metronome = on;
            self.bump();
        }
    }

    pub fn set_count_in(&mut self, on: bool) {
        if self.count_in != on {
            self.count_in = on;
            self.bump();
        }
    }

    /// Turns the project's loop region on or off.
    pub fn set_loop(&mut self, project: &mut ProjectStore, enabled: bool) {
        project.set_loop(Some(enabled), None, None);
    }

    /// Playhead in song ticks (fractional while playing). Cheap; call it every frame.
    pub fn position(&self) -> f64 {
        match &self.driver {
            Some((driver, _)) if self.state == TransportState::Playing => driver.position_ticks(),
            _ => self.start_tick,
        }
    }

    /// Attaches the driver that plays, replacing (and returning) any earlier one.
    pub fn attach_driver(
        &mut self,
        mut driver: Box<dyn TransportDriver>,
    ) -> Option<Box<dyn TransportDriver>> {
        let previous = self.detach_driver();
        let inbox = Arc::clone(&self.inbox);
        let id = driver.on_event(Box::new(move |e| {
            inbox.lock().unwrap_or_else(PoisonError::into_inner).push(e);
        }));
        self.driver = Some((driver, id));
        previous
    }

    pub fn detach_driver(&mut self) -> Option<Box<dyn TransportDriver>> {
        let (mut driver, id) = self.driver.take()?;
        driver.remove_listener(id);
        Some(driver)
    }

    pub fn driver_mut(&mut self) -> Option<&mut (dyn TransportDriver + 'static)> {
        self.driver.as_mut().map(|(d, _)| d.as_mut())
    }

    /// Applies the events the driver reported since the last call.
    pub fn pump(&mut self) {
        let events = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        for e in events {
            self.handle_driver_event(e);
        }
    }

    /// The count-in finished, or the song ended (loop off): back to the start, ready to play again.
    pub fn handle_driver_event(&mut self, event: DriverEvent) {
        match event {
            DriverEvent::Playing if self.state == TransportState::CountIn => {
                self.set_phase(TransportState::Playing, self.start_tick);
            }
            DriverEvent::Ended if self.is_running() => self.set_phase(TransportState::Stopped, 0.0),
            _ => {}
        }
    }

    /// Bus events to emit (`AppEvent::Transport` on every phase change), oldest first.
    pub fn take_events(&mut self) -> Vec<AppEvent> {
        std::mem::take(&mut self.events)
    }

    fn set_phase(&mut self, state: TransportState, start_tick: f64) {
        let changed = state != self.state;
        self.state = state;
        self.start_tick = start_tick;
        self.bump();
        if changed {
            self.events.push(AppEvent::Transport { state });
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

fn to_ticks(tick: f64) -> Ticks {
    Ticks(tick.max(0.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use synth_core::transport::DriverListener;

    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        position: f64,
        listener: Option<DriverListener>,
    }

    /// A driver whose state the test keeps a handle on after the store owns it.
    #[derive(Clone, Default)]
    struct FakeDriver(Arc<Mutex<Fake>>);

    impl FakeDriver {
        fn calls(&self) -> Vec<String> {
            self.0.lock().unwrap().calls.clone()
        }
        fn set_position(&self, p: f64) {
            self.0.lock().unwrap().position = p;
        }
        fn fire(&self, e: DriverEvent) {
            if let Some(l) = &mut self.0.lock().unwrap().listener {
                l(e);
            }
        }
    }

    impl TransportDriver for FakeDriver {
        fn start(&mut self, from_tick: Ticks, count_in: bool) {
            self.0.lock().unwrap().calls.push(format!("start {} {count_in}", from_tick.0));
        }
        fn seek(&mut self, tick: Ticks) {
            let mut f = self.0.lock().unwrap();
            f.calls.push(format!("seek {}", tick.0));
            f.position = tick.0 as f64;
        }
        fn stop(&mut self) {
            self.0.lock().unwrap().calls.push("stop".into());
        }
        fn position_ticks(&self) -> f64 {
            self.0.lock().unwrap().position
        }
        fn on_event(&mut self, listener: DriverListener) -> ListenerId {
            self.0.lock().unwrap().listener = Some(listener);
            ListenerId(1)
        }
        fn remove_listener(&mut self, _id: ListenerId) {
            self.0.lock().unwrap().listener = None;
        }
    }

    fn setup() -> (TransportStore, FakeDriver, ProjectStore) {
        let mut store = TransportStore::new();
        let driver = FakeDriver::default();
        store.attach_driver(Box::new(driver.clone()));
        (store, driver, ProjectStore::default())
    }

    fn states(store: &mut TransportStore) -> Vec<TransportState> {
        store
            .take_events()
            .into_iter()
            .map(|e| match e {
                AppEvent::Transport { state } => state,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn play_starts_the_driver_from_the_resting_playhead_and_stop_keeps_the_position() {
        let (mut store, driver, project) = setup();
        store.seek(960.0);
        store.play(project.project(), None);
        assert_eq!(store.state(), TransportState::Playing);
        assert_eq!(driver.calls(), ["start 960 false"]);
        driver.set_position(5000.5);
        assert_eq!(store.position(), 5000.5);
        store.stop();
        assert_eq!(driver.calls().last().unwrap(), "stop");
        assert_eq!(store.state(), TransportState::Stopped);
        assert_eq!(store.position(), 5000.5);
        assert_eq!(states(&mut store), [TransportState::Playing, TransportState::Stopped]);
    }

    #[test]
    fn play_twice_or_stop_twice_does_nothing_the_second_time() {
        let (mut store, driver, project) = setup();
        store.stop();
        store.play(project.project(), None);
        store.play(project.project(), None);
        assert_eq!(driver.calls(), ["start 0 false"]);
    }

    #[test]
    fn toggle_plays_then_stops() {
        let (mut store, _, project) = setup();
        store.toggle(project.project());
        assert_eq!(store.state(), TransportState::Playing);
        store.toggle(project.project());
        assert_eq!(store.state(), TransportState::Stopped);
    }

    #[test]
    fn count_in_starts_in_count_in_and_the_driver_moves_it_to_playing() {
        let (mut store, driver, project) = setup();
        store.set_count_in(true);
        store.play(project.project(), None);
        assert_eq!(store.state(), TransportState::CountIn);
        assert_eq!(driver.calls(), ["start 0 true"]);
        assert_eq!(store.position(), 0.0);
        driver.fire(DriverEvent::Playing);
        assert_eq!(store.state(), TransportState::CountIn); // not applied until the next pump
        store.pump();
        assert_eq!(store.state(), TransportState::Playing);
        assert_eq!(states(&mut store), [TransportState::CountIn, TransportState::Playing]);
    }

    #[test]
    fn play_can_override_the_count_in_switch() {
        let (mut store, driver, project) = setup();
        store.play(project.project(), Some(true));
        assert_eq!(driver.calls(), ["start 0 true"]);
    }

    #[test]
    fn return_to_start_moves_the_playhead_when_stopped_and_seeks_while_playing() {
        let (mut store, driver, project) = setup();
        store.seek(7777.0);
        assert_eq!(store.position(), 7777.0);
        store.return_to_start();
        assert_eq!(store.position(), 0.0);
        store.seek(1000.0);
        store.play(project.project(), None);
        store.return_to_start();
        assert_eq!(driver.calls(), ["start 1000 false", "seek 0"]);
        assert_eq!(store.state(), TransportState::Playing);
    }

    #[test]
    fn seeking_during_the_count_in_skips_the_rest_of_it() {
        let (mut store, _, project) = setup();
        store.play(project.project(), Some(true));
        store.return_to_start();
        assert_eq!(store.state(), TransportState::Playing);
    }

    #[test]
    fn the_driver_reaching_the_song_end_stops_the_transport_and_rewinds() {
        let (mut store, driver, project) = setup();
        store.play(project.project(), None);
        driver.set_position(9999.0);
        driver.fire(DriverEvent::Ended);
        store.pump();
        assert_eq!(store.state(), TransportState::Stopped);
        assert_eq!(store.position(), 0.0);
    }

    #[test]
    fn playing_from_the_very_end_starts_over() {
        let (mut store, driver, project) = setup();
        store.seek(f64::from(project.project().length_bars) * 3840.0);
        store.play(project.project(), None);
        assert_eq!(driver.calls(), ["start 0 false"]);
    }

    #[test]
    fn metronome_and_count_in_switches_and_the_loop_switch_writes_the_project() {
        let (mut store, _, mut project) = setup();
        store.set_metronome(true);
        store.set_count_in(true);
        assert!(store.metronome());
        assert!(store.count_in());
        store.set_loop(&mut project, false);
        assert!(!project.project().loop_region.enabled);
        store.set_loop(&mut project, true);
        assert!(project.project().loop_region.enabled);
    }

    #[test]
    fn works_with_no_driver_attached() {
        let mut store = TransportStore::new();
        let project = Project::default();
        store.play(&project, None);
        assert_eq!(store.state(), TransportState::Playing);
        store.stop();
        assert_eq!(store.state(), TransportState::Stopped);
    }

    #[test]
    fn a_detached_driver_reports_nothing() {
        let (mut store, driver, project) = setup();
        store.play(project.project(), Some(true));
        assert!(store.detach_driver().is_some());
        driver.fire(DriverEvent::Playing);
        store.pump();
        assert_eq!(store.state(), TransportState::CountIn);
    }
}
