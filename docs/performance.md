# Performance

Capacity target (PRD §7.4): **8 tracks × 8 voices with all effects on, no dropouts, on a 2020 MacBook Air (M1)**.

## Status

| Check | Result |
| --- | --- |
| 8×8, every effect on, hall reverb, **real time** (Apple M3, headless Chromium) | **keeps up** (audio-clock drift −1 ms over 10 s) |
| Same, on an M1 MacBook Air | **not measured** (no M1 available while building this) |
| Latency, UI frame time, 30-minute memory | not yet measured (T6.2) |

Treat the M3 result as an upper bound for the M1 Air. Someone with an M1 should run `/bench.html`
(see below) before the capacity target is called met.

## How it is measured

Two tools, and the difference matters:

1. **Live benchmark, `/bench.html`** (`npm run dev`). Builds 8 engines × 8 voices on a real-time
   `AudioContext`, plays for N seconds and reports *audio-clock drift*: how far the audio clock fell
   behind wall-clock time. Anything near 0 means the audio thread kept up; a large number means it
   dropped out. It also reports `playoutStats` underruns where the browser exposes them (none did in
   headless Chromium here, so drift is the signal we rely on) and main-thread stalls. Controls cover
   reverb size, delay, distortion, shared vs per-track reverb, and latency hint.
   `tests/e2e/bench.spec.ts` smoke-tests the page.
2. **Offline benchmark, `src/audio/testing/benchmark.ts`** (`npm run test:audio -- render`).
   Renders in an `OfflineAudioContext` and reports × real time. It is deterministic and CI-friendly,
   but **it overstates real-time headroom**: with per-track hall reverbs it reported 1.8× real time
   while the live page showed the audio clock running at only ~0.55× speed. Use it to catch
   regressions and compare changes, not as proof of capacity. Real-time rendering has a hard
   per-quantum deadline (~2.7 ms) that bursty work (convolution FFT blocks) can miss even when the
   average is fine.

Each voice is a saw + pulse + sub + noise through a resonant filter with envelope and LFO; each track
has distortion, ping-pong delay and reverb enabled.

## Results (Apple M3, headless Chromium, 48 kHz)

Live, 8 tracks × 8 voices, distortion + ping-pong delay + reverb, 10 s:

| Reverb | Convolvers | Audio-clock drift over 10 s |
| --- | --- | --- |
| hall, **per-track** convolvers | 8 | **4,445 ms: fails** (audio at ~0.55× speed) |
| hall, **shared** | 1 | −1 ms: keeps up |
| room, shared | 1 | 8 ms: keeps up |
| short, shared | 1 | 19 ms: keeps up |

Offline (× real time, 8×8): no effects 4.1 · distortion + delay 4.2 · shared hall 3.4 · per-track hall 1.8.

## What was fixed

The first full 8×8 measurement was 1.4× real time offline and failed badly live. Causes and fixes:

1. **One convolver per track was the dominant cost.** Convolution is linear, so
   `conv(a) + conv(b) = conv(a + b)` for sources using the same impulse. Tracks now send **post-fader**
   into a shared `ReverbHub` (one convolver per size, allocated only while some track uses it). The
   sound is identical (a test renders both ways and requires the difference to be below −60 dB). The
   one audible difference is DAW-style send behaviour: muting a track stops feeding the reverb, but
   what is already in the reverb rings out.
2. **Idle effects still cost full price.** A `ConvolverNode` runs whether or not it hears anything.
   Convolvers now exist only while a send is attached, and are released after the impulse's length
   once the last send detaches. The delay worklet goes idle once its buffer has drained and its
   send is closed.
3. **Filter coefficient recalculation.** Audio-rate signals patched into a `BiquadFilterNode`'s
   `detune` make the browser recompute coefficients every sample. Filter `frequency`, `detune` and `Q`
   now run at control rate (once per 128-frame quantum, ~375 Hz), plenty for envelopes and LFOs ≤ 20 Hz.
4. **Reverb tails shortened.** Impulses end at ~−66 dB (RT60 × 1.1), not ~−80 dB. Hall RT60 is 3.0 s.

## Wiring requirement for the mixer (T5.1, done)

Done in `src/app/runtime.ts`: one `ReverbHub` and one `WebTrackMixer` for the project, and `TrackEngines` builds every track's engine with that hub.

Create **one** `ReverbHub` per project, with the master input as its destination, and pass it to every
`createSynthEngine(..., { reverbHub })`. Without it each engine builds a private hub, which sounds the
same but brings back the per-track CPU cost. The `TrackMixer` drives `engine.setTrackGain()`; the
engine applies it *before* the reverb send.

## Sequencer timing (T5.2)

`SequencerPlan` (pure, `src/core/sequencer-plan.ts`) computes every event from integer ticks and an exact
anchor, so 30 simulated minutes of looping show no drift (tests assert < 1 ns). `Sequencer`
(`src/audio/sequencer.ts`) ticks every 25 ms from a Worker and schedules 100 ms ahead. The offline test
renders 16 bars of 1/16 notes at 120 BPM and measures every onset within 1 ms of its target.

Chromium quirk found on the way: `start(when)` on a `ConstantSourceNode`, or on an `OscillatorNode`
whose frequency is driven by a node, is only honoured to the nearest 128-frame render quantum (notes
came out up to 2.7 ms late), while `AudioParam` automation is sample-accurate. Voices now start those
sources immediately and let the automation place the note (`voice.ts` `startSources`, `createBasicOsc` in `osc-source.ts`; the pulse worklet's gate keeps its
exact `when`, so no DC reaches the filter early).

## Still open (T6.2)

- Measure on an M1 MacBook Air; record latency (key → sound), UI frame time while playing, and memory
  over a 30-minute session.
- Possible further savings if needed: skip oscillators whose mixer level is 0; a mono or shorter hall
  impulse; a quality setting.

## Desktop (Rust, plan R3.2 and R8.4)

Target (plan R8.4): on an M1 Air, 8×8 with all effects and no xruns at a 256-frame buffer, idle CPU
near zero, and a 30-minute memory soak. **All figures below are from an Apple M3 MacBook Air; the M1
run is still open.**

### Tools

All use the graph the app uses (`synth-audio`), with 8 tracks × 8 held voices of the bench patch
above (distortion, ping-pong delay, shared hall reverb). Run them from `desktop/`.

- **Live:** `cargo run -p synth-app --release -- --bench [seconds] [--buffer 256] [--mute]` plays on
  the default output device. `--mute` sets the master gain to 0 from the first callback: the same
  work, nothing heard (only the limiter's level detector has less to do). Without it the run is
  audible. It reports callback time per block as a share of the block's deadline (p50, p99, max), the
  frames per callback the device really gave, callbacks over the deadline, xruns (CoreAudio's
  processor-overload notice), dropped commands and audio-clock drift. The counts and the maximum
  leave out the first half second, while the tracks load, which has its own line.
- **Offline:** `… -- --bench-offline [seconds]` renders the same load without a device, in 128-frame
  blocks at 48 kHz, and reports × real time. It overstates headroom: it has no hard deadline.
- **Soak:** `cargo build --release -p synth-app && scripts/soak.sh 1800 60 256` runs the muted live
  benchmark and samples its resident memory and CPU time from outside with `ps`.
- **The app itself:** `synth-lab --mute` holds its output at silence, and `--audio-on` opens the
  device at launch, so its idle cost can be read with `ps` without touching it.

### Conditions

Apple M3, 16 GB, macOS 26.7.3, mains power, 2026-12-22. The default output was the headphone socket
at **96 kHz**, which is twice the work and half the time per frame of the usual 48 kHz (256 frames are
2.67 ms, 128 are 1.33 ms). The desktop was in ordinary use (browser and terminal; load average 3 to
6), and another, idle Synth Lab process was open. Live runs differ with that, so treat single short
runs with care.

### Capacity

Offline, 48 kHz, 20 s:

| | Real time | Block time p50 / p99 |
| --- | --- | --- |
| Before R8.4 | 3.4–3.7× (below the 4× of plan milestone M1) | 28% / 30–58% |
| After | **4.1–4.3×** | 24% / 28–40% |

The ranges are a quieter and a busier spell of the same afternoon; run in alternation under one
load, before and after gave 3.4–3.6× and 4.1×.

The change: the distortion's oversampled shaper no longer shifts its 96-sample delay line four times
per sample (that copy was about an eighth of the whole render), and adds its filter in four running
totals. The output is the same (a test compares it with the plain form).

Live, muted, 96 kHz, after that change:

| Buffer | Length | p50 / p99 / max | Over the deadline | xruns |
| --- | --- | --- | --- | --- |
| **256** | **30 min** | 56% / 60% / 93% | **0** of 675,005 | **0** |
| 256 | five runs of 60 s | 54–58% / 66–74% / 78–167% | 0 to 4 per run | 0 to 11 per run |
| 128 (what the app asks for) | 5 min | 56% / 64% / 117% | 3 of 224,999 | 5 |
| 128 | five runs of 60 s | 56–58% / 66–76% / 101–286% | 1 to 9 per run | 1 to 10 per run |

The device granted exactly the buffer asked for in every run, and no command was dropped. The long
run also had 1 xrun while loading. (In two of the five 60 s runs of each size, the counts include the
loading.)

Live, muted, 96 kHz, 60 s each, **before** that change (counts include the loading):

| Buffer | p50 / p99 / max | Over the deadline | xruns |
| --- | --- | --- | --- |
| 256 | 62% / 70% / 84% | 0 | 0 |
| 128 | 62% / 72% / 82% | 0 | 0 |
| 256 | 62% / 70% / 81% | 0 | 0 |
| 128 | 62% / 72% / 123% | 2 | 3 |

These ran earlier in the day than the runs after the change, and the machine's load varied between
them, so the two sets do not compare for xruns: the fewer misses here are not evidence that the
older code held the deadline better. Its typical load was higher (p50 62% against 54–58%).

**Verdict on the M3:** the 30-minute run at 256 frames had no xruns, but shorter runs while the
machine was busier did, so "no xruns at 256" holds on a quiet machine and is not guaranteed. p99
stays well under the deadline; the misses are rare single callbacks (the worst took nearly three
times its deadline), which points to the thread being held up and not to the engine's average load.
The cause was not isolated. **At the app's own 128-frame request, 8×8 at 96 kHz does miss now and
then.** Asking for 256 instead would buy margin for 1.3 ms more latency (at 96 kHz; 2.7 ms at
48 kHz); that is not changed here.

### Idle

The bundled app (`cargo xtask bundle --native`), window in front, left alone for a minute and then
measured over the next minute (CPU time used ÷ 60 s, of one core):

| State | CPU | Memory footprint (resident) |
| --- | --- | --- |
| Audio off | **0.0–0.1%** | 70–75 MB (109–113 MiB) |
| Audio on, nothing playing, before R8.4 | 17.7% | 186 MB (100–143 MiB) |
| Audio on, nothing playing, after | **0.7–1.0%** | 97 MB (111 MiB) |
| Audio on, nothing playing, Modulation tab, before | 16.9% | 183 MB (108–114 MiB) |
| Audio on, nothing playing, Modulation tab, after | **1.0%** | 97 MB (137 MiB) |

With audio on, the app used to redraw every frame for visualisers that did not change. It now redraws
only while something sounds or is still falling (4 s after the last sound), or the transport plays.
That includes the Modulation tab: its LFO marker holds still while nothing sounds, which matters
because the app reopens on the tab it was left on (measured by setting `"tab": "modulation"` in
`settings.json` under `SYNTH_LAB_DATA_DIR`). Headless tests check that an untouched app, and a silent
one with audio on, ask for no frames, and that a note or Play draws at the full rate.

### Memory soak

30 minutes of the muted live benchmark at 256 frames (`scripts/soak.sh`):

| Minute | 1 | 3 | 5 | 10 | 15 | 20 | 25 | 29 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Resident (KiB) | 67,792 | 60,368 | 60,048 | 60,048 | 60,688 | 59,536 | 58,768 | 58,752 |

No growth. It used about 55% of one core throughout (33 s of CPU a minute), and the audio clock
ended 12 ms ahead of the system clock. This soaks the audio engine with notes held; it does not
cover the window, editing, the sequencer or track changes over a long session.

### Still open

- Run all of the above on an M1 MacBook Air.
- Latency (key → sound), UI frame time while playing, and a long session in the app itself.
