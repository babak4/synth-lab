//! `Host` (ports `src/audio/host.ts`, plan R3.1): the [`AudioHost`] on a cpal output stream.
//!
//! A cpal stream is not `Send` on every platform, so one owner thread opens, plays, pauses and
//! drops it; `Host` talks to that thread over a channel and stays `Send` as the contract asks.
//! Each time the device opens, [`Controller::connect`] builds a fresh graph at the device's sample
//! rate and replays the tracks into it. When the device goes away (headphones unplugged, a USB
//! interface switched off) or its configuration changes, the owner thread drops the stream and
//! reopens the default output, retrying every second until one is available.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, SupportedBufferSize};
use synth_core::contracts::{
    AnalyserLike, AudioHost, AudioHostState, CommandKind, EngineCommand, HostError, ListenerId, MeterReading,
    SampleTime, Seconds, StateListener,
};
use synth_dsp::master::db_to_gain;

use crate::bridge::Controller;

/// Frames per callback asked of the device when it allows a fixed size (2.7 ms at 48 kHz).
pub const PREFERRED_BUFFER: u32 = 128;
const RETRY: Duration = Duration::from_secs(1);

enum Request {
    Start(Sender<Result<(), HostError>>),
    Stop(Sender<Result<(), HostError>>),
    /// From a stream's error callback: rebuild it.
    Lost,
    Shutdown,
}

#[derive(Default)]
struct Listeners {
    next: u64,
    list: Vec<(ListenerId, StateListener)>,
    state: Option<AudioHostState>,
}

impl Listeners {
    fn set(&mut self, state: AudioHostState) {
        if self.state != Some(state) {
            self.state = Some(state);
            for (_, l) in &mut self.list {
                l(state);
            }
        }
    }
}

type SharedListeners = Arc<Mutex<Listeners>>;

fn lock(l: &SharedListeners) -> std::sync::MutexGuard<'_, Listeners> {
    l.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The real audio host. See the module docs.
pub struct Host {
    controller: Arc<Controller>,
    listeners: SharedListeners,
    requests: Sender<Request>,
    owner: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").field("state", &self.state()).finish_non_exhaustive()
    }
}

impl Host {
    /// A host for `controller`'s tracks. Nothing opens until [`AudioHost::start`].
    pub fn new(controller: Arc<Controller>) -> Host {
        Self::with_buffer(controller, PREFERRED_BUFFER)
    }

    /// A host that asks the device for `buffer` frames per callback instead of
    /// [`PREFERRED_BUFFER`]. A device that does not allow that many keeps its default.
    pub fn with_buffer(controller: Arc<Controller>, buffer: u32) -> Host {
        let listeners: SharedListeners = Arc::default();
        lock(&listeners).state = Some(AudioHostState::Uninitialised);
        let (tx, rx) = mpsc::channel();
        let owner = Owner {
            controller: Arc::clone(&controller),
            listeners: Arc::clone(&listeners),
            requests: tx.clone(),
            buffer,
        };
        let owner = std::thread::Builder::new()
            .name("synth-audio-owner".into())
            .spawn(move || owner.run(&rx))
            .expect("could not start the audio owner thread");
        Host { controller, listeners, requests: tx, owner: Some(owner) }
    }

    pub fn controller(&self) -> &Arc<Controller> {
        &self.controller
    }

    fn ask(&self, make: impl FnOnce(Sender<Result<(), HostError>>) -> Request) -> Result<(), HostError> {
        let (tx, rx) = mpsc::channel();
        self.requests.send(make(tx)).map_err(|_| HostError("the audio thread has stopped".into()))?;
        rx.recv().map_err(|_| HostError("the audio thread has stopped".into()))?
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Shutdown);
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
    }
}

impl AudioHost for Host {
    fn state(&self) -> AudioHostState {
        lock(&self.listeners).state.unwrap_or(AudioHostState::Uninitialised)
    }

    fn current_time(&self) -> Seconds {
        self.controller.now()
    }

    fn sample_rate(&self) -> f64 {
        self.controller.sample_rate()
    }

    fn start(&mut self) -> Result<(), HostError> {
        self.ask(Request::Start)
    }

    fn stop(&mut self) -> Result<(), HostError> {
        self.ask(Request::Stop)
    }

    fn set_master_volume_db(&mut self, db: f64) {
        let gain = db_to_gain(db) as f32;
        self.controller.send(EngineCommand { at: SampleTime(0), kind: CommandKind::SetMasterGain { gain } });
    }

    fn meter(&self) -> MeterReading {
        self.controller.shared().map_or_default(|s| s.take_meter())
    }

    fn reset_clip(&mut self) {
        if let Some(s) = self.controller.shared() {
            s.request_clip_reset();
        }
    }

    fn analyser(&self) -> &dyn AnalyserLike {
        self.controller.analyser()
    }

    fn on_state_change(&mut self, listener: StateListener) -> ListenerId {
        let mut l = lock(&self.listeners);
        l.next += 1;
        let id = ListenerId(l.next);
        l.list.push((id, listener));
        id
    }

    fn remove_listener(&mut self, id: ListenerId) {
        lock(&self.listeners).list.retain(|(i, _)| *i != id);
    }
}

/// The owner thread's state.
struct Owner {
    controller: Arc<Controller>,
    listeners: SharedListeners,
    requests: Sender<Request>,
    /// Frames per callback to ask for.
    buffer: u32,
}

impl Owner {
    fn run(self, rx: &Receiver<Request>) {
        let mut stream: Option<cpal::Stream> = None;
        // The user asked for sound; keep trying to reopen a lost device while this holds.
        let mut wanted = false;
        loop {
            let request = if wanted && stream.is_none() {
                match rx.recv_timeout(RETRY) {
                    Ok(r) => Some(r),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match rx.recv() {
                    Ok(r) => Some(r),
                    Err(_) => return,
                }
            };
            match request {
                Some(Request::Start(reply)) => {
                    let result = match stream.as_ref() {
                        Some(s) => s.play().map_err(|e| HostError(e.to_string())),
                        None => self.open().map(|s| stream = Some(s)),
                    };
                    // A failed start is reported to the caller, not retried in the background.
                    wanted = result.is_ok();
                    if wanted {
                        lock(&self.listeners).set(AudioHostState::Running);
                    }
                    let _ = reply.send(result);
                }
                Some(Request::Stop(reply)) => {
                    wanted = false;
                    let result = match stream.as_ref() {
                        Some(s) => s.pause().or_else(|_| {
                            // Some backends cannot pause: close instead; start reopens.
                            stream = None;
                            self.controller.disconnect();
                            Ok(())
                        }),
                        None => Ok(()),
                    };
                    if lock(&self.listeners).state != Some(AudioHostState::Uninitialised) {
                        lock(&self.listeners).set(AudioHostState::Suspended);
                    }
                    let _ = reply.send(result);
                }
                Some(Request::Lost) => {
                    stream = None;
                    self.controller.disconnect();
                    if wanted {
                        stream = self.reopen();
                    }
                }
                None => stream = self.reopen(),
                Some(Request::Shutdown) => {
                    drop(stream);
                    self.controller.disconnect();
                    lock(&self.listeners).set(AudioHostState::Closed);
                    return;
                }
            }
        }
    }

    /// Reopens after a device loss: Running again on success, Suspended while no device answers.
    fn reopen(&self) -> Option<cpal::Stream> {
        let stream = self.open().ok();
        let state = if stream.is_some() { AudioHostState::Running } else { AudioHostState::Suspended };
        lock(&self.listeners).set(state);
        stream
    }

    /// Opens the default output and starts it with a fresh graph.
    fn open(&self) -> Result<cpal::Stream, HostError> {
        let err = |e: cpal::Error| HostError(e.to_string());
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| HostError("no audio output device".into()))?;
        let supported = device.default_output_config().map_err(err)?;
        let mut config = supported.config();
        if let SupportedBufferSize::Range { min, max } = *supported.buffer_size()
            && (min..=max).contains(&self.buffer)
        {
            config.buffer_size = BufferSize::Fixed(self.buffer);
        }
        let channels = usize::from(config.channels);
        let mut graph = self.controller.connect(f64::from(config.sample_rate));
        let shared = self.controller.shared().expect("connected just now");
        let requests = self.requests.clone();
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |out: &mut [f32], _| {
                    // With `alloc-check`, debug builds abort on any allocation in the callback when
                    // the binary installs `assert_no_alloc::AllocDisabler` (plan 6.3).
                    #[cfg(all(debug_assertions, feature = "alloc-check"))]
                    assert_no_alloc::assert_no_alloc(|| graph.render(out, channels));
                    #[cfg(not(all(debug_assertions, feature = "alloc-check")))]
                    graph.render(out, channels);
                },
                move |e| match e.kind() {
                    ErrorKind::Xrun => shared.count_xrun(),
                    ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
                        let _ = requests.send(Request::Lost);
                    }
                    _ => {}
                },
                None,
            )
            .map_err(|e| {
                self.controller.disconnect();
                err(e)
            })?;
        stream.play().map_err(|e| {
            self.controller.disconnect();
            err(e)
        })?;
        Ok(stream)
    }
}
