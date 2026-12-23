# Synth Lab in Rust: macOS desktop port plan

Source: GitHub issue #1, "Rewrite the app in Rust". Goal: turn the browser app into a native macOS desktop app written in Rust, port it in small, testable steps, and let several agents work in parallel where the dependencies allow.

This plan reuses the conventions of `synth-lab-implementation-plan.md` (the "JS plan"): task IDs, ★ for high-risk tasks that need a fresh-context review, the S/M/L/XL complexity scale (section 1.3 of the JS plan) and the same model policy (section 1.4: Sonnet 5.5 for design-heavy work, Haiku 5.5 for mechanical work, no Opus). Rust tasks are prefixed `R` (R0.1, R2.4 …) so they never collide with the JS plan's `T` IDs. Where a Rust task ports a JS task, the JS ID is named so the agent can read the "As built" notes there.

The owner is learning Rust through this port. Each phase names the Rust ideas it exercises, and section 9 suggests which tasks are worth writing by hand rather than handing to an agent.

---

## 1. Summary of decisions

| Area | Decision | Why (details in section 2) |
| --- | --- | --- |
| GUI | **egui + eframe 0.37** (wgpu renderer) | Pure Rust, most mature and most used Rust GUI; immediate mode suits a synth where knobs, scopes, envelope dots and the piano roll redraw constantly; free-form painting is first-class; AccessKit (VoiceOver) built in; `egui_kittest` gives headless UI tests that query the accessibility tree, which replaces Testing Library and most Playwright specs |
| Audio I/O | **cpal 0.18** (CoreAudio on macOS) | The standard cross-platform audio output crate; the callback already runs on CoreAudio's real-time thread |
| DSP | **Hand-written** in a `synth-dsp` crate, no DSP framework | Web Audio nodes (biquad, oscillator, waveshaper, convolver) become plain Rust structs. Writing them is the best Rust learning in the project, gives exact control over the behaviour the JS app already pins down (analytic envelopes, PolyBLEP pulse, grid-exact delay), and keeps the audio thread allocation-free. `fundsp` was considered and rejected (section 2.3) |
| UI to audio bridge | **Lock-free SPSC queues** (`rtrb`) carrying timestamped commands; a return queue for deallocation; atomics and `triple_buffer` for meters, voice states and scope data | The audio callback must never lock, allocate, free or block |
| Convolution reverb | `realfft` (on `rustfft`) with a hand-written uniformly partitioned convolver | Keeps the shared `ReverbHub` design from `docs/performance.md`, with a fixed per-block cost |
| Serialisation | `serde` + `serde_json`; YAML front-matter via `serde_yaml_ng` (maintained fork of the deprecated `serde_yaml`; check it is still maintained when R0.1 starts) | Existing presets, `.synthlab.json` projects and `content/help/` files load unchanged |
| Markdown | `pulldown-cmark` for parsing; help rendered by our own egui renderer (or `egui_commonmark` as a starting point) | Help needs custom blocks (`::diagram{…}`, glossary terms, "Try this" buttons) that a stock renderer does not know |
| Storage | Files under `~/Library/Application Support/Synth Lab/` found with `directories`; atomic writes (write temp, then rename) | Replaces IndexedDB (`idb-keyval`) |
| File dialogs | `rfd` | Native open and save panels |
| Errors | `thiserror` in library crates, `anyhow` in the app binary | Standard pairing |
| Logging | `log` + `env_logger` (never from the audio thread) | |
| Tests | `cargo test`, `proptest` (allocator fuzzing, undo property test), `insta` (golden snapshots), `egui_kittest` (UI), `assert_no_alloc` (audio thread), `criterion` (benchmarks) | Each maps onto an existing test layer (section 6) |
| Lint and format | `cargo clippy -- -D warnings`, `rustfmt`, `cargo deny` | |
| Packaging | `cargo-packager` (or `cargo-bundle`) to build `Synth Lab.app` and a `.dmg`; universal binary (`aarch64` + `x86_64`) via `lipo`; `codesign` + `notarytool` | macOS distribution needs a signed, notarised bundle |
| Where the code lives | A Cargo workspace in `desktop/` in **this** repository | The JS app stays runnable as the reference while the port happens, and `content/help/` and `src/presets/factory-presets.json` are shared rather than copied |
| MIDI | Not in the port (the JS plan defers Web MIDI to v1.1); `midir` when it comes | |

---

## 2. Research: why these frameworks

### 2.1 What the GUI has to do

The UI requirements come from the existing app, not from a generic desktop app:

- **Many custom, animated controls:** knobs, sliders with typed values (T2.6), envelope and filter plots with moving dots (T2.4), an oscilloscope, spectrum analyser and level meter at 60 fps (T2.3), animated help diagrams (T4.5).
- **A canvas piano roll** with 5,000+ notes, zoom, scroll, hit-testing, box selection and keyboard-only editing (T5.3a, T5.3b).
- **Text-heavy help drawer** with markdown, glossary tooltips and back/forward navigation (T4.1).
- **Keyboard-first input:** physical key positions for the note keyboard (QWERTY, AZERTY and QWERTZ all work), key up and key down events, focus management and `?`/Esc/arrow-key arbitration.
- **Accessibility:** accessible names on every control, a polite status region for the piano roll, VoiceOver on macOS.
- **Testable headless**, because the JS app's quality rests on tests that assert app state and accessible names, not pixels.

### 2.2 GUI frameworks compared

| Framework (late 2026) | Model | Custom drawing | Accessibility | Headless tests | Fit for Synth Lab |
| --- | --- | --- | --- | --- | --- |
| **egui / eframe 0.37** | Immediate mode, plain Rust | `Painter` API: shapes, paths, meshes, text; trivial to draw scopes, knobs, the piano roll | AccessKit always on; 0.37 tests fail on inputs without accessible names | `egui_kittest`: drive the app, query by role and label, optional snapshots | **Best fit.** Most used Rust GUI by far, fastest to learn, widely used for audio tools (it is one of the standard editor UIs for `nih-plug` audio plugins). Styling needs care to look polished |
| Iced 0.14 | Elm architecture (state, message, update, view), retained | `Canvas` widget with caching | Not yet shipped in a release | Headless and end-to-end testing added in 0.14 | Strong runner-up. Clean architecture, but still pre-1.0 with long gaps between releases, and no released accessibility |
| Slint 1.x | Own `.slint` markup plus Rust logic | `Path` element; no general immediate canvas, so a 5,000-note piano roll would need a software-rendered image | Good | Testing backend | Polished and stable, but the custom drawing this app needs is awkward, much of the UI would be written in Slint's language rather than Rust, and the open-source licence is GPLv3 (commercial otherwise) |
| Dioxus 0.7 | React-like `rsx!` components; desktop renders in a webview | HTML canvas in the webview | Browser accessibility | Limited | Familiar to a React developer, but on desktop it is still a webview, and the API changes often |
| Tauri 2 | Rust backend, the existing React UI in a system webview | Unchanged | Unchanged | Unchanged | The fastest route to a Mac app (keep the React UI, move audio to Rust), but most of the code stays TypeScript, which defeats the aim of learning Rust. Kept as a fallback (section 10) |
| Vizia | Retained, CSS-styled, built for audio plugins | Good | AccessKit | Limited | Purpose-built for audio UIs, but a much smaller community and documentation than egui |
| GPUI (Zed) | Retained, GPU-native | Good | Partial | Limited | Fast, but built around Zed's needs, pre-1.0 and lightly documented for outside use |

**Choice: egui + eframe.** The deciding factors are first-class custom painting (most of this UI is custom), built-in accessibility with test assertions on it, a test harness that can stand in for both the jsdom tests and most Playwright specs, the largest community and examples, and a gentle learning curve: immediate mode means UI code is ordinary Rust functions over state, with no framework lifetimes or message types to learn before the first window appears.

**Known costs of egui, planned for:**

- *Layout:* immediate mode lays out in one pass. The fixed-viewport tabbed layout (T2.7) is built from egui side, top and bottom panels, `egui_extras::StripBuilder` and explicit sizes, not a CSS container query. R4.2 owns this.
- *Look:* the default theme looks like a developer tool. R4.1 defines the theme tokens once (colours, spacing, fonts); the Serum-style theme (JS plan phase 7) becomes a later restyle of those tokens.
- *Redraw cost:* egui redraws the whole window when anything changes. It only repaints on input or when asked, so the app requests repaints at 60 fps only while sound is playing or something is animating. The piano roll culls notes to the visible area (the JS geometry code already does this).

### 2.3 Audio stack

| Need | Options considered | Choice |
| --- | --- | --- |
| Output device | `cpal`, raw `coreaudio-rs`, `rodio` (a player built on cpal) | **cpal 0.18**: cross-platform, exposes the real-time callback directly; `rodio` hides it |
| DSP building blocks | `fundsp` 0.23 (graph combinators), `dasp`, hand-written | **Hand-written.** `fundsp` is excellent for sketching sounds, but its graph notation hides exactly the behaviour this app must control and test: per-voice envelopes modelled analytically (`voice/envelope.ts`), parameter smoothing in registry units, stealing fades, the PolyBLEP pulse and the grid-exact stereo delay. The JS code is a precise specification for each of these, and porting them one struct at a time is ideal Rust practice |
| Thread communication | `rtrb`, `ringbuf`, `crossbeam-channel` (allocates), `arc-swap`, `basedrop` | **`rtrb`** for commands in and garbage out; **`triple_buffer`** for "latest value" data (voice states, meter); `std::sync::atomic` for flags and single values |
| FFT | `rustfft`, `realfft` | **`realfft`** for the spectrum analyser and the partitioned convolver |
| Allocation checks | `assert_no_alloc` | Wrap the audio callback in debug builds and in tests |

**The big architectural change** (section 3.3): Web Audio is a graph of nodes with automation scheduled on `AudioParam`s, and the browser renders it. In Rust the app renders every sample itself, in blocks, in its own callback. That removes several browser workarounds the JS code carries (the 128-frame start quantum in Chromium, the extra render quantum in `DelayNode` feedback loops, missing `cancelAndHoldAtTime` in Firefox) and lets the sequencer run *inside* the audio callback, sample-accurate, instead of as a lookahead scheduler on a timer.

---

## 3. Target architecture

### 3.1 Workspace layout

```
desktop/
  Cargo.toml                 # workspace; shared lints, edition 2024, MSRV pinned
  rust-toolchain.toml
  crates/
    synth-core/              # pure logic, no I/O, no audio, no GUI   (ports src/core/)
      src/params/            # registry, scales, units, parsing typed values
      src/contracts/         # Patch, Project, Note, Track, EngineCommand, EngineView (LOCKED, like T0.2)
      src/history.rs         # undo/redo
      src/piano_roll/        # geometry, snap, hit-test, edit ops, overlap
      src/sequencer_plan.rs  # tick/second maths, loop logic, PPQ 960
      src/mixing.rs, project_ops.rs, project_file.rs, viz/plots.rs, ...
    synth-dsp/               # sample processing, allocation-free, no I/O (ports src/audio/ minus the host)
      src/osc/, filter/, envelope.rs, lfo.rs, voice.rs, allocator.rs,
      src/effects/ (distortion, delay, reverb, reverb_hub), engine.rs, mixer.rs,
      src/sequencer.rs, metronome.rs, master.rs, analysis.rs
      src/render.rs          # offline render API used by tests and benchmarks
    synth-audio/             # cpal host, real-time thread, queues, device handling
    synth-state/             # app state stores and their logic (ports src/state/), no egui
    synth-content/           # help loader, markdown model, validator (ports src/content/)
    synth-ui/                # egui widgets, panels, piano roll, help drawer; depends on core, state, content
    synth-app/               # the binary: composition root (ports app/runtime.ts), menus, windows
  xtask/                     # cargo xtask: check-content, golden-update, bundle, notarise
  tests/golden/              # new Rust golden files (not the JS ones; see 6.2)
```

**The layer rule becomes a compile-time rule.** `synth-ui` does not list `synth-dsp` or `synth-audio` as dependencies, so it *cannot* import them; no lint is needed. The only bridges are the traits and command types in `synth-core::contracts`, exactly as `src/core/contracts/` is today. `synth-app` is the only crate that depends on everything, like `app/runtime.ts`.

`synth-core` and `synth-dsp` build and test with plain `cargo test` on any machine, with no audio device, the way the `unit` Vitest project does.

### 3.2 The parameter registry

`registry.ts` is the single source of truth today, with an exhaustive `ROUTES` map that fails to compile when a parameter is unrouted. The Rust version keeps both properties:

- One `macro_rules!` table (or a `build.rs` that reads a data file) defines every parameter once and generates: `enum ParamId` (one variant per parameter, `serde` name equal to today's id string such as `"filter-cutoff"`), a `static REGISTRY: [ParamDef; N]` with range, default, scale, unit, step, smoothing, stage, section and help id, and `struct Patch` with one typed field per parameter.
- Enum-valued parameters (`filter-type`, `lfo-shape` …) become Rust enums.
- The engine routes parameters with a `match` on `ParamId` with no `_` arm, so adding a parameter fails to compile until it is routed, which is what `ROUTES` does today.
- `Patch` serialises to today's JSON shape (`{"schemaVersion":1,"name":…,"params":{"filter-cutoff":180,…}}`, missing keys meaning the default), so `src/presets/factory-presets.json` and existing `.synthlab.json` files load unchanged. A test loads every factory preset.

Values stay in registry units (Hz, seconds, fractions for `%`, dB for master), as `CLAUDE.md` requires.

### 3.3 Threads and the engine

```
 UI thread (egui, ~60 fps when animating)          Audio thread (cpal callback, every ~128 to 512 frames)
 ─────────────────────────────────────────          ───────────────────────────────────────────────
 widgets → synth-state stores                       drain command queue → apply at exact sample offsets
   │ EngineCommand { at: SampleTime, kind }  ──rtrb──►  sequencer (reads current SequencerPlan)
   │ SetPlan(Box<SequencerPlan>)            ──rtrb──►  per track: voices → mix → distortion → delay
   │                                                    → post-fader send → ReverbHub
   ◄──rtrb── old Box<…> returned for dropping            master gain → limiter → analysis taps
   ◄──triple_buffer── voice states, LFO phase, playhead
   ◄──rtrb (f32 frames)── scope/spectrum samples
   ◄──atomics── meter peak/RMS/clip, audio clock
```

- **Time** stays audio-clock seconds at the API (`CLAUDE.md` convention) and becomes a sample frame counter inside the engine. The UI reads the current audio time from an atomic the callback updates each block.
- **Commands** (`NoteOn`, `NoteOff`, `Sustain`, `AllNotesOff`, `SetParam`, `LoadPatch`, `SetTempo`, track add/remove/gain/mute/solo, transport) are small `Copy` values in a fixed-capacity queue. The callback splits each block at command timestamps, so events are sample-accurate.
- **Nothing is allocated or freed on the audio thread.** Voices, delay lines and convolver partitions are preallocated. A new track's engine, a new `SequencerPlan` or a new reverb impulse is built on the UI thread, sent as a `Box`, and the replaced one is sent back through a return queue to be dropped on the UI thread. `assert_no_alloc` enforces this in debug builds and tests.
- **The `SynthEngine` trait** in `synth-core::contracts` keeps today's method names (`note_on`, `set_param`, `load_patch`, `voice_states` …). Its real implementation in `synth-app` turns calls into commands; `MockEngine` in `synth-core` records them for UI and state tests, as `core/mock/` does today.
- **Sequencer on the audio thread.** The pure `SequencerPlan` (T5.2's design: no chasing, loop wrap rules, count-in, metronome) is evaluated per block inside the callback. There is no lookahead window and no timer worker. Live edits replace the plan through the queue and take effect on the next block (a few milliseconds).
- **Envelopes** keep the analytic model. In Rust the envelope *is* the analytic model (the engine computes each sample from it), and the UI's envelope dots use the same `synth-core::viz` functions as today.

### 3.4 Web Audio to Rust mapping

| Today (Web Audio, `src/audio/`) | Rust (`synth-dsp`) | Notes |
| --- | --- | --- |
| `OscillatorNode` saw/triangle/sine/square | PolyBLEP oscillators | Band-limited; match Web Audio's phase and level conventions so presets sound the same |
| `pulse-osc.worklet.js` (PolyBLEP PWM) | Same algorithm, direct port | |
| `sh-lfo.worklet.js`, `LfoUnit` | `Lfo` struct (shapes, rate, tempo sync, retrigger) | |
| Noise buffer (`voice/noise.ts`) | Seeded PRNG noise | Deterministic for tests |
| `BiquadFilterNode` (k-rate, detune in cents) | RBJ biquad using the **same formulas the Web Audio spec gives**, coefficients updated per block (k-rate) with smoothing | Keeps filter curves identical, so the response-curve plot and help text stay true |
| `GainNode` + `AudioParam` automation | `SmoothedParam` (linear and exponential ramps, set-at-time) | |
| `Envelope` (analytic) | `Envelope` (same model) | Port `envelope.test.ts` cases unchanged |
| `VoiceAllocator` (pure policy) | `VoiceAllocator` | Pure; move to `synth-core` or keep in `synth-dsp`; port its fuzz tests to `proptest` |
| `WaveShaperNode` tanh, 4× oversampling | tanh shaper with 4× polyphase oversampling | |
| `delay.worklet.js` stereo/ping-pong | Same algorithm | The Chromium quantum workaround is no longer needed; echoes are exactly on the grid |
| `ConvolverNode` + `ReverbHub` | Uniformly partitioned FFT convolver, one per size, shared by all tracks; procedural impulses from `impulse.ts` (same seeded PRNG) | Keep "convolvers exist only while a send is attached" |
| Master chain (gain → limiter → clipper → analyser) | Same chain | |
| `AnalyserNode` | `Analyser` on the UI thread from scope samples: Blackman window, smoothing 0.8, dB range like `AnalyserNode` | So `AnalyserLike` consumers port unchanged |
| `TrackMixer` | `Mixer` with ramped gains; mute beats solo, −60 dB is silence (`core/mixing.ts`) | |
| `Sequencer` + `timer.worker.ts` | `Sequencer` inside the callback | No timer, no lookahead |
| `AudioContext` lifecycle (`host.ts`) | `synth-audio::Host`: device open, start/stop, sample-rate change, device lost and reconnect | macOS does not need a user gesture before audio, but keep an explicit "audio on/off" control |

### 3.5 Other web pieces

| Today | Rust |
| --- | --- |
| Zustand stores (`createStore`) | Plain structs in `synth-state` with methods and a change counter or small observer list; one `AppState` owned by the app and passed to UI functions as `&mut` |
| `EventBus` | A typed `enum AppEvent` and a small bus in `synth-core`, or direct calls into a `NoteRouter`; keep "sequencer notes are not routed" |
| `ServicesContext` | A `Services` struct of trait objects passed down to panels |
| Zod schemas | `serde` derive + `validate()` methods returning friendly errors (`thiserror`) |
| `idb-keyval` autosave | Debounced autosave to files (500 ms, 5 s max wait, flush on quit), corrupt file copied to `project.backup.json` as today |
| `requestAnimationFrame` loop | egui's frame; `ctx.request_repaint()` only while playing or animating |
| `KeyboardEvent.code` | `egui::Event::Key { physical_key, pressed, repeat, modifiers }` |
| `window.__synth` for e2e tests | `egui_kittest` harness with direct access to `AppState` |
| Vite dev server | `cargo run -p synth-app`; optional hot reload of UI code with `hot-lib-reloader` later, not required |

---

## 4. How to use this plan

### 4.1 Roles

Same as the JS plan section 1.1. The **orchestrator** owns this file, the locked contracts (R0.2, R0.3) and merging. **Implementer agents** take one task each on their own branch or worktree (`rust/<ID>-<slug>`). A **reviewer agent** with fresh context reviews every ★ task. The **human** listens (A/B against the JS app), measures on an M1, signs and notarises releases, and writes the tasks they want to learn from (section 9).

### 4.2 Rules for every agent

1. Read this plan, the JS source the task ports (and the JS plan's "As built" notes for the matching `T` task), and `desktop/crates/synth-core/src/contracts/` before writing code.
2. Do not change `synth-core::contracts` or `synth-core::params` without the orchestrator.
3. Port behaviour, not structure: Rust idioms (enums, `match`, ownership, iterators) over a line-by-line transliteration. Port the JS tests first, then make them pass.
4. Done means: acceptance criteria pass and `cargo xtask check` passes (fmt, clippy `-D warnings`, `cargo test --workspace`, content check).
5. No `unsafe` outside `synth-audio`, and none there without a comment and a review.
6. No allocation, locking, logging or I/O on the audio thread.
7. Do not change the JS app unless the task says so. It is the reference.
8. Report what changed, what is left, and any contract change request.

### 4.3 Definition of parity

A Rust task that ports a feature is done when the feature behaves as described in the README and the matching JS "As built" note. For sound, parity means **measured** equality, not bit-identical output: pitch, spectrum peaks, envelope timings, filter response and loudness within stated tolerances, and an A/B listen by the human for each phase 2 milestone.

---

## 5. Phases and tasks

Complexity S/M/L/XL as in the JS plan. "Rust ideas" lists what the task teaches.

### Phase R0: Foundations

#### R0.1 Workspace scaffold and CI
- **Deliverables:** `desktop/` workspace with the crates in 3.1 (empty but compiling), `rust-toolchain.toml`, workspace lints (`clippy::pedantic` where sensible, `unsafe_code = "forbid"` except `synth-audio`), `rustfmt.toml`, `cargo deny` config, `xtask` with `check`; a CI job on `macos-latest` running `cargo xtask check`; a `make desktop` target; a "hello window" in `synth-app` with eframe.
- **Acceptance:** `cargo xtask check` passes locally and in CI; `cargo run -p synth-app` opens a window.
- **Complexity:** S · **Model:** Haiku 5.5, low effort
- **Rust ideas:** Cargo workspaces, crates, features, editions, clippy.

#### R0.2 Parameter registry and Patch ★ (LOCKED once merged)
- **Ports:** `src/core/params/`, `src/core/contracts/patch.ts` (T0.2)
- **Deliverables:** the macro-generated registry (3.2): `ParamId`, `ParamDef`, `REGISTRY`, typed `Patch` with defaults, scales (linear, log, …) and their inverse, unit formatting and typed-value parsing (`2.5k`, `300 ms`, `-6 dB`, from T2.6's control logic), `serde` round-trip in today's JSON shape.
- **Acceptance:** every factory preset in `src/presets/factory-presets.json` loads and re-serialises to equivalent JSON; a test compares the Rust registry with a JSON dump of the TS registry (generated once by a small `tsx` script) so ranges, defaults and ids match exactly; scale and parse tests ported from the TS tests.
- **Complexity:** M · **Model:** Sonnet 5.5, high effort (★ review)
- **Rust ideas:** enums, `macro_rules!`, `serde` derive, `const`/`static`, traits for scales.

#### R0.3 Engine, project and event contracts ★ (LOCKED once merged)
- **Ports:** `src/core/contracts/engine.ts`, `project.ts`, `events.ts` (T0.2)
- **Deliverables:** `SynthEngine`, `AudioHost`, `TrackMixer` traits; `EngineCommand` enum; `VoiceState`, `EnvPosition`, `MeterReading`; `Project`, `Track`, `Note`, `TimeSignature` with `PPQ = 960`, `MAX_TRACKS = 8` and `serde` matching `.synthlab.json`; `AppEvent` bus; `MockEngine` and `MockAudioHost`.
- **Acceptance:** a saved `.synthlab.json` from the JS app loads, validates and re-saves equivalently; `MockEngine` records commands; the traits are object-safe.
- **Complexity:** M · **Model:** Sonnet 5.5, high effort (★ review)
- **Rust ideas:** traits and trait objects, `Send`/`Sync`, newtypes (`Ticks`, `Seconds`, `SampleTime`).

#### As built (R0, issue #3)
- **Versions:** Rust 1.100.1 (pinned in `desktop/rust-toolchain.toml`, edition 2024) and eframe/egui **0.38.1**, the current release when R0 was built (section 1 names 0.37). eframe 0.38 renamed `App::update` to `App::ui(&mut self, ui, frame)`. `serde_yaml_ng`, `rtrb` and the other crates in section 1 are added by the tasks that first use them.
- **Workspace:** the crates in 3.1 exist; those without code yet have no internal dependencies, because cargo warns about unused ones. Each task adds its crate's edges when it first uses them. `synth-ui` must never list `synth-dsp` or `synth-audio`. `unsafe_code` is `forbid` everywhere except `synth-audio`, where it is `deny`, so a reviewed `#[allow]` is possible. Clippy `pedantic` is on, with numeric casts, `float_cmp` and a few doc lints allowed (workspace `Cargo.toml`).
- **`cargo xtask check`:** runs rustfmt, clippy `-D warnings`, `cargo test --workspace` and `cargo deny check`. It skips `cargo deny` locally when it is not installed, and fails without it when `CI` is set. CI is `.github/workflows/desktop.yml`, on `macos-latest` until after R8 and on `ubuntu-latest` since (see R8). `make desktop` runs the app and `make desktop-check` runs the check.
- **Registry (`synth-core::params`):** one `define_params!` table in `registry.rs` generates `ParamId`, `REGISTRY` (indexed by `ParamId as usize`) and `PatchParams` (one typed field per patch parameter, for example `filter_cutoff: f64` and `filter_type: FilterType`). Enum options come from the Rust enums in `enums.rs`. Osc B uses `WaveformOrOff`, because only it has "off". Untyped access goes through `ParamValue::{Number, Enum(&'static str), Bool}`, with `PatchParams::get`/`set` and `params::validate`. `set` refuses out-of-range values (as the zod schema does) instead of clamping them; controls clamp with `scale::quantise` first. `scale.rs` and `parse.rs` reproduce the TS output character for character, including JavaScript's `Math.round` and `toFixed` rounding.
- **Contracts (`synth-core::contracts`):** `Patch` and `Preset` serialise to the JS JSON shape. Missing params take their defaults, unknown and global keys are dropped, and `validate()` covers what serde cannot (schema version, string lengths, ranges). Errors carry a zod-like path (`tracks.1.notes.0.velocity: …`). `SynthEngine` and `AudioHost` are object-safe and `Send`. `TrackMixer` has an associated `Source` type, chosen by the audio layer. `EngineCommand { at: SampleTime, kind: CommandKind }` carries patches as `Box<PatchParams>`. Tracks are addressed by a preallocated `TrackSlot` on the audio thread. `EventBus` is single-threaded, filters by `EventKind` and survives a panicking listener. `MockEngine`, `MockAudioHost` and `SilentAnalyser` are in `synth-core::mock`.
- **Fixtures:** `desktop/scripts/dump-ts-fixtures.ts` (`npx tsx desktop/scripts/dump-ts-fixtures.ts`) writes `ts-registry.json` and a `.synthlab.json` saved by the JS serialiser into `crates/synth-core/tests/fixtures/`. Rerun it, and commit the result, whenever the TS registry or project format changes. The factory preset test reads `src/presets/factory-presets.json` directly.
- **Not checked in R0:** opening the window was only verified to compile. The build machine had no display, so `cargo run -p synth-app` still needs a run on a Mac.

### Phase R1: Pure core (high parallelism)

All R1 tasks depend only on R0.2 and R0.3, touch separate modules, and can run at the same time. Each ports the TS module *and its tests*.

| ID | Task | Ports (JS) | Complexity | Model / effort |
| --- | --- | --- | --- | --- |
| R1.1 | Undo/redo `History<T>` with coalescing, groups, `remove_where`; property test "random edits then full undo returns the start state" | `core/history.ts` (T5.4) | M | Sonnet, medium |
| R1.2 | Tick/second maths and `SequencerPlan` (loop wrap, no chasing, count-in, song end) | `core/sequencer-plan.ts` (T5.2) | L ★ | Sonnet, high |
| R1.3 | Piano-roll geometry: viewport, zoom, scroll, fit to notes, culling, snap (1/1 to 1/32, triplets, off) | `core/piano-roll/viewport.ts`, `snap.ts` (T5.3a) | M | Sonnet, medium |
| R1.4 | Piano-roll edit ops: hit-test, gestures, move, resize, duplicate, paste, transpose, nudge, overlap trimming (last edit wins) | `core/piano-roll/*` (T5.3b) | L ★ | Sonnet, high |
| R1.5 | Project ops, mixing gains, project file format with versioning, migration hook and friendly errors | `core/project-ops.ts`, `mixing.ts`, `project-file.ts` (T5.1, T5.7) | M | Haiku, medium |
| R1.6 | Visualisation maths: envelope and filter-response plots, LFO shape plot | `core/viz/` (T2.4) | S | Haiku, medium |
| R1.7 | Voice allocator (poly, mono, legato, stealing, sustain, glide) with `proptest` fuzzing | `audio/voice/allocator.ts` (T1.4) | M ★ | Sonnet, high |
| R1.8 | Help content model and validator (front-matter, required headings, "Beyond this synth" keywords, British spelling, "Try this" patches checked against the registry) and `cargo xtask check-content` reading `content/help/` | `src/content/`, `scripts/check-content.ts` (T4.2) | M | Sonnet, medium |

- **Rust ideas:** generics (`History<T>`), iterators and closures, `Vec` vs slices, property testing, borrowing in data-heavy code.

#### As built (R1, issue #6)
- **Where things live:** everything is in `synth-core` except the voice allocator, which is `synth-dsp::allocator` (it will run on the audio thread). Shared helpers ported first: `pitch.rs` (`mtof`, `note_name`, `is_black_key`) and `db.rs`. `contracts` and `params` are unchanged.
- **R1.1 `history.rs`:** `History<S>` does not own the state; `execute`, `undo` and `redo` take `&mut S`. A `Command<S>` is a list of reversible edits with an optional coalescing key and target. TS's `onApply` and `subscribe` became return values (`Option<Applied>`) and a `revision()` counter. The clock is injectable for coalescing tests. The seeded TS test is a `proptest` (random edits, then full undo returns the start state).
- **R1.2 `transport.rs`, `sequencer_plan.rs`:** ticks inside the plan are `i64`, times at the API are `Seconds`, playhead positions are fractional ticks. `TransportDriver` is a trait. As in TS, plan events carry string ids, so they allocate: R2.8 must build events off the audio thread or switch to slot ids. The plan tests are in `tests/sequencer_plan.rs`.
- **R1.3, R1.4 `piano_roll/`:** one module per TS file. Viewport maths is `f64`; snap and grid ticks are `u64`; deltas are `i64` ticks and `i32` semitones. `NoteIndex` replaces the TS `indexFor` cache, so the caller rebuilds it when notes change. Keys use browser key names (`"ArrowLeft"`), so the egui layer maps its keys to those. The 2 ms timing assertion on 5,000 notes was dropped; the culling assertion stays.
- **R1.5 `project_ops.rs`, `mixing.rs`, `project_file.rs`:** project ops mutate in place and return `false` when refused (TS returned the same object). `serialise_project` takes the `savedAt` string so the core never reads the clock. Error messages match the TS wording, but list at most one problem per project, track or note, because `Project::validate` stops at the first. The file-name slug uses a small accent table instead of full NFKD (no Unicode normalisation crate).
- **R1.6 `viz/`:** plots, diagrams, meter, scope and spectrum. The modulation constants the plots need (`FILTER_ENV_CENTS`, `LFO_CUTOFF_CENTS`, `LN_1000`, `SH_STAIRCASE`, `lfo_value`) live in `viz/plots.rs` until R2.4 ports `dsp/modulation.ts`; move them to one shared place then, so the engine and the plots cannot drift.
- **R1.7 `synth-dsp::allocator`:** `VoiceAllocator<V: AllocVoice>` preallocates a pool of `2 * MAX_VOICES + 1` voices and fixed-capacity lists in `new`, and reuses them, so note handling never allocates (the fuzz test asserts no list grows). The voice trait gains `start(time)`; a fresh voice must report itself ended, and `start` must cut a voice still fading. The 10,000-event TS fuzz is a `proptest` over all three modes.
- **R1.8 `synth-content`, `cargo xtask check-content`:** front-matter is read with `serde_yaml_ng` and checked by hand, so errors keep the zod-like paths. The markdown parser is hand-written from `markdown.ts` rather than `pulldown-cmark`, which could not produce the same tree; on all 69 real help files it gives the same blocks, links, word counts and reading grades as the TS. Where the TS parser loops forever (a line like `::diagram{bad}`), Rust makes a paragraph. `check-content` prints the same warnings and summary as `npm run content`, and `cargo xtask check` now runs it after the tests. `pulldown-cmark` is not a dependency yet; R6.1 adds it if the renderer needs it.

### Phase R2: DSP engine, offline (the critical path)

Runs in `synth-dsp` and renders offline into buffers, so every task is tested on samples without an audio device. R2.1 comes first; R2.2 to R2.6 then run in parallel; R2.7 and R2.8 assemble.

#### R2.1 DSP primitives and offline render harness
- **Deliverables:** `SmoothedParam` (set, linear and exponential ramps at sample times), block processing trait (`fn process(&mut self, out: &mut [f32], ...)`), `render(seconds, sample_rate, events) -> Vec<f32>`, measurement helpers ported from `audio/testing/measure.ts` (RMS, peak, pitch by zero crossings and FFT, spectral peaks, onset detection), fingerprints and `insta` golden support, `assert_no_alloc` wiring.
- **Complexity:** M · **Model:** Sonnet 5.5, high effort
- **Rust ideas:** `&mut [f32]` slices, `#[inline]`, avoiding allocation, test helpers.

#### R2.2 Oscillators ★
- **Ports:** `voice/osc-slot.ts`, `osc-source.ts`, `worklets/pulse-osc.worklet.js`, `noise.ts` (T1.2, T1.3)
- **Deliverables:** PolyBLEP saw, square, triangle, sine; PWM pulse; sub-oscillator; seeded noise; crossfaded waveform swaps; detune and master tune.
- **Acceptance:** pitch within 0.5 cent; aliasing below a stated level at 5 kHz fundamental at 48 kHz; level matches the JS app within 0.5 dB (reference values measured once from the JS audio tests).
- **Complexity:** L · **Model:** Sonnet 5.5, high effort (★)

#### R2.3 Filter
- **Ports:** biquad use in `voice/voice.ts` (T1.2)
- **Deliverables:** RBJ biquad with Web Audio's formulas for each filter type, k-rate coefficient updates with smoothing, cutoff modulation in cents (envelope, LFO, key tracking), resonance conversion as today.
- **Acceptance:** magnitude response matches the Web Audio formula (and the `core/viz` plot) within 0.1 dB at test frequencies; stable under fast modulation.
- **Complexity:** M · **Model:** Sonnet 5.5, high effort

#### R2.4 Envelopes and LFO
- **Ports:** `voice/envelope.ts`, `modulation/` (T1.2, T1.5)
- **Deliverables:** analytic envelope with early release and retrigger; LFO shapes, rate, tempo divisions, depth, destinations (pitch, cutoff, amplitude, pulse width), retrigger.
- **Acceptance:** `envelope.test.ts` and LFO rate tests ported and passing; `value_at(t)` equals rendered output.
- **Complexity:** M · **Model:** Sonnet 5.5, high effort

#### R2.5 Effects ★
- **Ports:** `effects/` (T1.6)
- **Deliverables:** distortion (drive, 4× oversampled tanh, tone, mix); stereo and ping-pong delay with tempo divisions and feedback (from the worklet); partitioned convolution reverb with procedural impulses (same PRNG and specs as `impulse.ts`); `ReverbHub` (one convolver per size, allocated on attach, post-fader sends).
- **Acceptance:** echoes land exactly on the tempo grid; shared and per-track reverb renders differ by less than −60 dB (the existing test); reverb cost per block is bounded (no bursty FFT blocks).
- **Complexity:** L · **Model:** Sonnet 5.5, high effort (★)

#### R2.6 Master chain and analysis
- **Ports:** `master-chain.ts`, `analysis.ts` (T1.1, T2.3)
- **Deliverables:** master gain, limiter, clipper, meter (peak, RMS, latched clip); `Analyser` with `AnalyserNode`-compatible windowing, smoothing and dB range.
- **Complexity:** M · **Model:** Sonnet 5.5, medium effort

#### R2.7 Voice and engine assembly ★
- **Depends on:** R1.7, R2.2 to R2.6
- **Ports:** `voice/voice.ts`, `engine.ts` (T1.2, T1.7)
- **Deliverables:** `Voice`; `Engine` (one per track) applying `EngineCommand`s at sample offsets, exhaustive `ParamId` routing, `load_patch` diffing without stuck notes, voice states and LFO phase for the UI, stealing fades.
- **Acceptance:** engine tests from `engine.audio.test.ts` ported (stuck notes, stealing, legato, glide, sustain, patch load during notes); no allocation while processing.
- **Complexity:** XL · **Model:** Sonnet 5.5, high effort (★)

#### R2.8 Multi-track mixer, sequencer and metronome ★
- **Depends on:** R1.2, R2.7
- **Ports:** `track-mixer.ts`, `sequencer.ts`, `metronome.ts` (T5.1, T5.2)
- **Deliverables:** `Mixer` (8 tracks, ramped volume, mute, solo, reverb sends); sequencer evaluated per block from a `SequencerPlan`; plan replacement without glitches; metronome with accented downbeat; count-in; playhead output.
- **Acceptance:** offline: 16 bars of 1/16 notes at 120 BPM start on the exact sample; 30 minutes of looping with zero drift; no double or missed notes at the loop point; plan swaps never leave stuck notes.
- **Complexity:** L · **Model:** Sonnet 5.5, high effort (★)

**Milestone M1 (sound parity, offline):** `cargo run -p xtask -- render-presets` writes a WAV per factory preset and per teaching patch; the human A/Bs them against the JS app. Benchmark (`criterion`): 8 tracks × 8 voices with every effect renders at least 4× real time on an M-series Mac.

#### As built (R2, issue #9)
- **R2.1 `param.rs`, `process.rs`, `render.rs`, `measure.rs`:** `SmoothedParam` is the `AudioParam` timeline (set, linear, exponential, target, cancel) in a fixed array of 32 events; `prune` folds every started event into a base curve, so repeated `set_target_at_time` calls never fill it. `Process`/`ProcessStereo` render blocks into caller buffers; `render`/`render_stereo` run them offline in 128-frame blocks. `measure` ports the pure helpers of `analysis.ts` and `testing/measure.ts` (spectrum through `realfft`, pitch by FFT and zero crossings, spectral peaks, onsets, centroid, modulation rate). Golden files use `fingerprint` (below) and JSON instead of `insta`. `assert_no_alloc` runs in one integration test per area (`tests/no_alloc_*.rs`), each with its own global allocator.
- **R2.2 `osc/`:** `Oscillator` (PolyBLEP sine, triangle, saw, square; the pulse worklet ported directly) takes a per-sample frequency buffer, so the voice applies glide, LFO and detune. Phase and level follow Web Audio, including Chromium's scaling of saw and square (peaks of about 0.85). `OscSlot` ports `osc-slot.ts` (10 ms crossfaded swaps, detune and pulse-width automation); `Noise` uses `Mulberry32`, bit-identical to the JS PRNG. Pitch is within 0.5 cent and level within 0.5 dB of Web Audio up to 2 kHz. Aliasing at a 5 kHz fundamental was about -22 dB full band for saw and square (below -45 dB under 12 kHz); issue #11 fixed it (see "As built (R3)").
- **R2.3 `filter.rs`:** coefficients are exactly the Web Audio formulas (with Chromium's special cases), but audio runs through a state-variable filter with the same transfer function, because the direct form blew up under the fast-modulation test. Controls are smoothed once per block (frequency in the log domain). Rendered response matches the formula within 0.1 dB. The reference magnitude formula (a port of `core/dsp/biquad.ts`) lives in the filter tests; move it to `synth-core::viz` when R5 draws the response plot.
- **R2.4 `envelope.rs`, `lfo.rs`, `rate.rs`:** the envelope is the analytic model; rendered samples equal `value_at` exactly. The modulation constants moved to `synth_core::modulation` (port of `core/dsp/modulation.ts`); `viz::plots` re-exports them, so the engine and the plots share one copy. An LFO shape change resets its phase to 0.
- **R2.5 `effects/`:** distortion oversamples 4x with a 96-tap Kaiser polyphase FIR; the delay is the worklet ported, with echoes on the exact sample; the convolver is uniformly partitioned (128-frame partitions, one partition step per block) and adds one partition (2.7 ms) of latency that Web Audio's does not. `ReverbHub::attach` allocates the convolver, and released convolvers come back through `take_released` to be dropped off the audio thread; R3.1 needs a small "install a pre-built convolver" call on the hub. Shared and per-track reverb differ by less than -60 dB.
- **R2.6 `master.rs`, `analysis.rs`, `fingerprint.rs`:** the limiter (threshold -1 dB, ratio 20, 1 ms attack and look-ahead, 100 ms release) has no make-up gain, so the fader is exact in dB; the clipper catches overshoot and the clip latch is set on the audio thread. `Analyser` follows the `AnalyserNode` spec (Blackman, smoothing 0.8, -100 to -30 dB), so a full-scale sine reads -13.6 dB as in the browser. `fingerprint` ports `testing/fingerprint.ts` with the same JSON shape.
- **R2.7 `voice.rs`, `engine.rs`:** `Engine` (one per track) queues `EngineCommand`s (1,024 without allocating) and splits each block at their frames and on the 128-frame grid. Parameters are routed by `match`es on `ParamId` with no `_` arm (`route_of`). `load_patch` applies only the values that changed, voice mode and count first, and retired `Box<PatchParams>` come back through `take_retired`. Voice states are written into a caller slice without allocating. `process_with_hub` sends the reverb to a project-wide `ReverbHub`; plain `ProcessStereo` uses the engine's own hub. Every patch change goes to all 17 pool voices, so a reused voice starts with the current patch. `render_patch` mirrors `testing/render.ts`. Turning reverb on, or changing its size, during processing allocates (in `ReverbHub::attach`): R3.1 must build convolvers off the audio thread. Every factory preset renders finite, non-silent output (`tests/factory_presets_render.rs`).
- **R2.8 `sequencer.rs`, `mixer.rs`, `metronome.rs`:** plans still allocate, so `SequencerFeed` (control side) converts the plan into id-free `SeqEvent`s 100 ms ahead and `Sequencer` (audio side, a preallocated queue of 4096) dispatches them on their exact frame to a `NoteSink`. Plan swaps and stop release every sounding note. `SequencerDriver` joins both for offline use; the real-time queue between them is R3.1's. `Mixer` follows `core/mixing` (mute beats solo, -60 dB is silence) with a post-fader send per track; removing a track does not silence its engine, so the caller sends `all_notes_off`. The playhead only works within 0.5 s of the audio clock, as in the core.
- **Milestone M1:** `cargo xtask render-presets` writes a 4 s WAV per factory preset and per "Try this" patch to `desktop/target/preset-renders/` for the A/B listen, which still needs a person. The criterion benchmark (8 tracks x 8 voices, 4x real time on an M-series Mac) is not written yet; it belongs with R3.2.

### Phase R3: Real-time audio host

#### R3.1 cpal host and command bridge ★
- **Depends on:** R0.3, R2.7
- **Deliverables:** `synth-audio::Host` implementing `AudioHost`: open the default output, fixed buffer size where supported, `start`/`stop`, state listeners, sample-rate changes, device lost and reconnect; command queue, return queue, triple buffers, scope ring buffer, atomic audio clock; `RealEngine` and `RealTrackMixer` implementing the traits by sending commands.
- **Acceptance:** plays a note from a test binary; a stress test sends 10,000 commands per second for a minute with no dropouts and no allocation on the callback (`assert_no_alloc`); unplugging headphones does not crash.
- **Complexity:** L · **Model:** Sonnet 5.5, high effort (★)
- **Rust ideas:** threads, `Send`, lock-free queues, atomics and memory ordering, `Box` ownership across threads.

#### R3.2 Live benchmark
- **Ports:** `bench.html`, `src/bench/`
- **Deliverables:** `cargo run -p synth-app --release -- --bench` (or a separate binary): 8×8 on a real device, reports callback time per block (p50, p99, max) against the deadline, xruns, audio-clock drift.
- **Acceptance:** runs on the M3 and documents results in `docs/performance.md` under a new "Desktop" section; the human runs it on an M1.
- **Complexity:** S · **Model:** Haiku 5.5, medium effort

#### As built (R3, issue #11)
- **Check of R0 to R2:** the deliverables are in place and `cargo xtask check` passes. Two gaps were closed here:
  - **R2.2 aliasing:** saw, square and triangle now read band-limited wavetables (`osc/wavetable.rs`), as Web Audio's built-in waves do. Each shape has one table per partial count, about four per octave from 1 to 1,024 partials, with 4,096 samples each, built once by inverse FFT. A sample reads the richest table whose partials all stay below Nyquist, with linear interpolation. At a 5 kHz fundamental, aliasing is at the measurement floor (about -107 dB, from -22 dB). Phase, level (`SAW_LEVEL`, `SQUARE_LEVEL`) and pitch are unchanged. Saw and square now overshoot by their Gibbs ripple and peak near 1, as Chromium's do. The pulse stays the JS app's polyBLEP worklet (-28 dB full band at 5 kHz, as in the JS app). A pulse built from two band-limited saws had no aliasing, but its Gibbs overshoot of about 18% broke parity with the worklet's peak level. The tables are built on first use, which happens in `Oscillator::new`, off the audio thread. The 8 × 8 benchmark got slightly faster.
  - **Plan 6.3's clippy ban** was missing: `crates/synth-dsp/clippy.toml` now refuses locks, sleeps, file I/O and printing in `synth-dsp`.

  Still open from those phases, all needing a person or a Mac: opening the window (R0.1) and the A/B listen at M1.
- **Crate layout (`synth-audio`):** `graph.rs` is the audio thread, `bridge.rs` the UI side, `host.rs` the cpal host, `message.rs` what crosses the queues, `shared.rs` the atomics, `view.rs` the voice-state seqlock, `bench.rs` R3.2. Queues are `rtrb`. Voice states and LFO phases go to the UI through `ViewCell`, a seqlock made only of atomics (no `unsafe`): the callback overwrites it and never waits, and a reader retries if a write overlapped it. It replaces the planned triple buffer, because the `triple_buffer` crate is MPL-2.0, which `deny.toml` does not allow.
- **R3.1 graph:** `AudioGraph` holds eight `Option<Box<Engine>>` slots, one project-wide `ReverbHub`, the `MasterChain` and the audio-side `Sequencer`. It forwards each `EngineCommand` to its track's `Engine::schedule`, so commands stay sample-accurate. Callbacks of any length are split into 128-frame blocks. `AddTrack` and `RemoveTrack` apply when they arrive, not at their frame. A new track's engine is built on the UI thread and sent as `Message::InstallEngine` just before `AddTrack`. It starts with reverb off, so its send attaches to the shared hub rather than to the engine's own. A removed engine is detached from the hub and sent back through the garbage queue with retired patches. `ReverbHub::install` gives the hub a stopped convolver of every size when the graph is built. A send attaching on the audio thread reuses it (the graph never calls `take_released`), so turning reverb on or changing its size never allocates. This costs the memory of three convolvers and no CPU while they are stopped. A full engine queue (1,024) or message queue (8,192) drops the command and counts it in `Shared::dropped`.
- **R3.1 UI side:** `Controller` holds the producer ends and a mirror of every track's patch, gain, the tempo and master gain. On every device open, `connect(sample_rate)` builds a fresh graph and replays the mirror into it, so a device change, a reconnect or a new sample rate keeps the tracks (sounding notes are lost). `at: None` is sent as frame 0, which the engine applies at the next block. `RealEngine` (one track slot) implements `SynthEngine`. `analyser()` is the master output, because there is no per-track analyser yet. `RealTrackMixer` implements `TrackMixer` with `Source = RealEngine` and resolves volume, mute and solo with `synth_core::mixing` into `SetTrackGain`. `CommandKind::Transport` is ignored on the audio thread: the control side runs `SequencerFeed::pump` and sends `Message::Seq` events through `Controller::send_seq` (`silence_seq` on stop or seek). That wiring is R7.2's.
- **R3.1 host:** `Host` implements `AudioHost`. An owner thread opens, plays, pauses and drops the cpal stream, because cpal streams are not `Send` everywhere. The host asks for a fixed 128-frame buffer where the device allows one. `DeviceNotAvailable` and `StreamInvalidated` from the error callback make the owner reopen the default output, retrying every second while the user wants sound (Suspended until a device answers, then Running). Xruns are counted. The `alloc-check` feature (off by default, because `assert_no_alloc` is BSD-1-Clause) wraps the callback in `assert_no_alloc` in debug builds.
- **R3.1 tests:** `tests/bridge.rs` drives the graph through the controller without a device: pitch, sample-accurate timing (output lags by the limiter's 1 ms look-ahead), parameters, replay at a new sample rate, mute and solo, slot reuse, master gain and clip latch, scope analyser, sequencer events, shared reverb and queue overflow. `tests/no_alloc_graph.rs` is the acceptance stress test: a UI thread sends 10,000 commands per second of audio for 60 s while another thread renders under `assert_no_alloc`. The commands are notes, sustain, cutoff, reverb on and size, patch loads, tempo, master gain, and tracks replaced. Nothing is dropped, nothing allocates, and no note is left sounding. The test runs as fast as it can rather than in real time. `tests/host.rs` checks that start, stop and drop never panic, with or without a device. **Not checked here:** the build machine had no audio device. Playing a note (`cargo run -p synth-audio --example play_note`) and unplugging headphones during playback still need a run on a Mac.
- **R3.2:** `cargo run -p synth-app --release -- --bench` (live) and `--bench-offline` (no device) run 8 × 8 voices of the JS bench patch. Results and how to read them are in `docs/performance.md`, "Desktop". The offline mode stands in for the criterion benchmark of M1. The live run on the M3 and the M1 still needs a person.

### Phase R4: UI shell and control kit

Can start as soon as R0.2 and R0.3 merge, against `MockEngine`, in parallel with R1 to R3.

#### R4.1 Theme and component kit
- **Ports:** `ui/components/`, `ui/theme/` (T0.3, T2.6)
- **Deliverables:** theme tokens; `Knob`, `Slider`, `Toggle`, `Segmented`, `Select`, `HelpButton`, `NumericReadout` with typed entry (Enter to edit, Esc to cancel), drag, fine drag with a modifier, scroll, arrow keys; `ParamControl` built from a `ParamDef`; every control with an accessible name, role and value.
- **Acceptance:** `egui_kittest` tests ported from `components.test.tsx` and `NumericReadout.test.tsx`; 0.37's missing-name check passes.
- **Complexity:** M · **Model:** Sonnet 5.5, medium effort
- **Rust ideas:** egui `Widget` trait, `Response`, ids and memory, closures.

#### R4.2 App shell and fixed-viewport tabbed layout ★
- **Ports:** `App.tsx`, `Workspace.tsx`, `Zones.tsx`, `TopBar.tsx`, `OutputStrip.tsx` (T2.1, T2.7)
- **Deliverables:** top bar, tabs (Sound, Shape, Modulation, Effects, Composition), keyboard zone and output strip always visible, help drawer slot that reflows the panel, minimum window size, no scrolling at the default size; native macOS menu bar (app, File, Edit, View, Help) with standard shortcuts.
- **Complexity:** L · **Model:** Sonnet 5.5, high effort (★)

#### R4.3 State stores
- **Ports:** `src/state/` except help, try-this and piano-roll stores (they come with their features)
- **Deliverables:** `PatchStore` with engine binding (push diffs), `AppStore`, `PresetStore` (factory plus user presets in files), `NotesStore`, `ProjectStore`, `TransportStore`, `TabStore`, `HistoryStore`, `Persistence` (debounced autosave, backup on corrupt file); all unit-tested without egui.
- **Complexity:** L · **Model:** Sonnet 5.5, medium effort

#### As built (R4, issue #13)
- **Check of R0 to R3:** the deliverables are in place and `cargo xtask check` passes, `cargo deny` included. Nothing was missing. Still open from those phases, all needing a person or a Mac: opening the window (R0.1), the A/B listen at M1, playing a note and unplugging headphones (R3.1), and the live benchmark runs (R3.2). The Rust golden files start after M1 (6.2).
- **R4.1 `synth-ui::theme`, `synth-ui::kit`:** `theme` holds the tokens of `theme.css` (light and dark `Palette`s, radii, spacing, font sizes); `theme::apply` installs both styles, so egui follows the OS theme as the CSS does, and a test reads `theme.css` to check the colours still match. `kit` has `Knob`, `Slider`, `Toggle`, `Segmented`, `Select`, `HelpButton`, `NumericReadout` and `ParamControl`, each an `egui::Widget` taking a `ParamId` and a `&mut` value and setting `changed()`. The control maths is in `kit::logic` and reuses `synth_core::params::{scale, parse}`. Knob and slider take drag (Shift for fine), wheel, arrows, Page Up/Down, Home/End, accessibility increment and set-value, double click to reset and Enter to type. The readout's text field opens on click or Enter; Enter commits, Esc cancels, an unreadable value keeps it open and marked invalid. `HelpButton` has no drawer to open yet: a click is stored in the context and `kit::take_help_request` returns it. Every control is an accesskit node named by the registry's full label with its value; the short caption is painted, not a widget. egui_kittest tests port `components.test.tsx`, `NumericReadout.test.tsx`, `control-logic.test.ts` and `theme.test.ts`, and the missing-name check draws a `ParamControl` for every parameter. Not ported: the waveform icons on `Segmented` (text labels instead), `Section` and its "More" area (they come with R5.1), and vertical sliders. egui_kittest needs `egui`'s `default_fonts` feature in tests, because eframe is what bundles the fonts in the app.
- **R4.2 `synth-ui::shell`, `synth_core::tabs`:** `tabs` ports `core/tabs.ts`. `shell::show(ui, &ShellModel, &mut dyn ShellSlots) -> Vec<ShellAction>` draws the whole window and owns no state: the app fills `ShellModel` from its stores, `ShellSlots` draws each zone (top-bar controls, tab body, help drawer, output strip, keyboard; every method has a placeholder until R5 to R7), and the returned actions go to the stores. Panels, from the top: menu bar, top bar (brand, audio button, slot, Help), tab bar, then the pinned band (output strip beside the keyboard from 1,240 px wide, above it below that), the help drawer (380 px, beside the tab body and above the pinned band; it floats over the body below 900 px) and the tab body, which is the only part that scrolls. Tabs are accesskit `Tab` nodes; arrows, Home and End move between them only while one has focus, so the keyboard player keeps the arrows otherwise. The window opens at 1,280 × 800 and cannot be made smaller than 960 × 600; tests check the pinned zones stay in view on every tab at 1,280 × 800, 1,280 × 720 and 960 × 600, with and without the drawer. **Menus are drawn by egui in the window, not as the native macOS menu bar:** egui has no native menus, and a native one (the `muda` crate) needs a Mac to build and test, so it moves to R8. The menus (app, File, Edit, View, Help) and their standard shortcuts (Cmd+N, O, S, Shift+Cmd+S, Z, Shift+Cmd+Z, Cmd+1 to 5 for the tabs, Shift+Cmd+/ for help, Cmd+Q, Cmd+,) are one `MENUS` table that the native bar can reuse. Esc, `?` and the arrows have no shortcut, because the keyboard player and help own them.
- **R4.3 `synth-state`:** every store is a plain struct with `revision()`, which moves only on a real change; no egui. Where TS stores subscribed to each other, small binding structs have a `sync` method: `EngineBinding` pushes patch diffs to a `SynthEngine` (one `load_patch` when more than 6 parameters change), and `Editor` owns the patch, project and history stores and runs their bindings in order, so the UI edits and then calls `editor.sync()`. Events a store emitted on the TS bus are queued and handed out by `take_events()`. Anything timed takes the time as an argument (`Instant` for autosave, `History::with_clock` for coalescing). Storage is files: user presets are `<id>.json` in a presets folder, autosave writes `project.json` (500 ms debounce, 5 s max wait, `flush` on quit) and copies a corrupt file to `project.backup.json`. "Unsaved changes" compares `ProjectStore::project_revision()` rather than object identity. Transport driver events are queued and applied on `pump()`, because the driver's listener must be `Send`. All the matching TS tests are ported, including the store half of `unified-history.test.ts`; its piano-roll half waits for the piano-roll store. `synth-app` reads the tab, audio state and undo availability from `TabStore`, `AppStore` and `Editor`. Not wired yet: remembering the tab between runs (`TabStore::saved_value` is ready, but there is no settings file), the audio button (R5.7), and autosave and presets in the app (R5.4, R7).
- **Not checked here:** the build machine had no display, so the shell was only run headless through egui_kittest. Opening the window and the menus on a Mac, and VoiceOver reading the controls, still need a person.

### Phase R5: The synth

R5.1 to R5.4 can run in parallel once R4.1 to R4.3 merge.

| ID | Task | Ports (JS) | Depends on | Complexity | Model / effort |
| --- | --- | --- | --- | --- | --- |
| R5.1 | Synth panel sections (oscillators, mixer, filter, envelopes, LFO, voicing, effects) with signal-flow connectors | `ui/synth/` (T2.1, T2.2) | R4.1, R4.2 | M | Sonnet, medium |
| R5.2 | Visualisers: oscilloscope (triggered), spectrum (log axis, labelled), level meter with clip latch; repaint only while audio runs | `ui/visualisers/` (T2.3) | R4.2, R2.6 | M | Sonnet, medium |
| R5.3 | Per-section plots: envelope with live dots, filter response, LFO | `ui/visualisers/Plots.tsx` (T2.4) | R1.6, R4.1 | M | Sonnet, medium |
| R5.4 | Presets: menu, factory presets, Save as, rename, delete, import and export JSON | `PresetMenu.tsx`, `preset-store.ts` (T2.5) | R4.3 | S | Haiku, medium |
| R5.5 | Laptop keyboard player: physical-key mapping for two manuals, octave and velocity keys, Shift sustain, Esc panic, key-repeat filtering, focus guards (typing targets, arrow owners, help keys) | `ui/keyboard/keyboard-player.ts` (T3.1) | R4.2 | M ★ | Sonnet, high |
| R5.6 | On-screen keyboard with mouse drag-glissando | `ScreenKeyboard.tsx` (T3.2) | R5.5 | S | Haiku, medium |
| R5.7 | Note router and wiring in `synth-app` (keyboard and screen keyboard to the selected track's engine, sequencer excluded) | `app/note-router.ts`, `runtime.ts` | R3.1, R5.5 | S | Sonnet, medium |

**Milestone M2 (playable instrument):** the desktop app plays every factory preset from the laptop keyboard with all controls, visualisers and presets working, and with latency at or below the JS app's in Safari.

#### As built (R5, issue #15)
- **Check of R4:** the R4.1 to R4.3 deliverables are in place. One gap was in reach without a Mac: the tab was not remembered between runs. `synth-app::settings` now keeps `settings.json` in the data folder (`~/Library/Application Support/Synth Lab` on macOS, `$XDG_DATA_HOME/synth-lab` elsewhere, `SYNTH_LAB_DATA_DIR` overrides it) and stores `TabStore::saved_value` whenever the tab changes. The native macOS menu bar stays with R8, as the R4 notes say.
- **R5.1 `synth-ui::synth`:** `tab_body(ui, tab, &PatchParams, &mut dyn SectionExtras) -> PanelOutput` draws a tab's sections in signal-flow order, and returns the edits and whether a drag ended, without editing the patch itself. Connectors are painted: solid with an arrowhead for signal, dashed for modulation, as in `synth.css`. Sections sit in one row at equal height, and wrap with the connectors hidden when the row does not fit, like the JS container query. `Section` (region named by the registry title, help button, optional More area) is ported here. The disabled and swapped controls match the JS: pulse width only for the pulse waveform, and tempo sync swaps the LFO rate and delay time for a division. Not ported: the waveform icons, and vertical mixer sliders (the kit has none). The plots sit below a section's controls through `SectionExtras`; in the JS they are above them.
- **R5.2, R5.3 `synth-ui::visualisers`:** scope (triggered with sub-sample offset), spectrum (log axis, labelled grid) and level meter (peak hold, clip latch, click to reset) in `output_strip`, which makes the one repaint request per frame while there is something to animate and none otherwise. Since R8.4 the app decides that: audio on, and something sounding or still falling (4 s after the last sound). The LFO marker holds still while nothing sounds. The envelope plots draw a dot per voice, scaled by its velocity. The filter plot draws the response at each voice's live cutoff, and the LFO plot draws its phase marker. The geometry is in `synth_core::viz`. A biquad magnitude response is ported from `core/dsp/biquad.ts` into `visualisers/response.rs`, because the UI may not use `synth-dsp`'s filter. Each canvas is an accesskit `Image` named like the JS aria-label. The meter is a `Meter` node.
- **R5.4 `synth-ui::presets`:** `PresetMenu` in the top bar has factory and user groups, the edited mark, Restore, Save as, Rename (new `PresetStore::rename`, which keeps the id), Delete, Import and Export. There are no native open and save panels before R8. Until then, import reads a typed path or a `.json` file dropped on the window, and export writes to a typed path and also copies the JSON to the clipboard.
- **R5.5, R5.6 `synth_core::keyboard`, `synth-ui::keyboard`:** the pure maths and the key-cap layout are in core, keyed by DOM `code` strings. `KeyboardPlayer` maps `physical_key`. It runs twice a frame: `handle` comes before the widgets and takes note keys and Shift sustain. `handle_unclaimed` comes after them and takes only the arrows (octave, velocity) and Esc (panic) that no widget consumed. That is how arrow owners and a claimed Esc are respected without a marker in the kit. The typing guard is `ctx.text_edit_focused()`. Focus loss releases everything. `keyboard_zone` draws the live indicator, the note readout, the octave and velocity sliders, help, "All notes off" and an 88-key on-screen keyboard with drag glissando. Not ported: the OS key-layout labels (egui cannot read the layout, so the key caps show US labels), and the piano roll's `data-no-shift-sustain`.
- **R5.7 `synth-app`:**
  - `app.rs` is the composition root. It owns the stores, the `Host`, the `TrackEngines` (`track_engines.rs`) and the `EventBus`, with the notes store subscribed to the bus. `TrackEngines` keeps one `RealEngine` per project track in step with the project: tracks added and removed, volume, mute and solo, patches changed outside the editor, and tempo. The selected track's engine is bound to the editor patch with `EngineBinding`.
  - `note_router::route` plays keyboard and on-screen events on the selected engine and skips `NoteSource::Sequencer`.
  - The top bar's audio button starts and stops the host. The first note key or on-screen key starts audio, as a key press does in the browser. A device error is shown in the top bar.
  - Master volume is a top-bar slider. The Import and Export menu items open the preset dialogs.
  - Headless egui_kittest tests drive the whole app frame: a note key reaches the notes store, a panel edit reaches the engine and can be undone, a preset reaches the engine, and the tab is remembered.
  - Autosave of the project stays with R7.
- **Not checked here:** the build machine had no display and no audio device, so the app ran only headless through egui_kittest. A person still needs to do M2 on a Mac: play every factory preset from the laptop keyboard, check the visualisers move with sound, and compare latency with Safari.

### Phase R6: Help and teaching layer

| ID | Task | Ports (JS) | Depends on | Complexity | Model / effort |
| --- | --- | --- | --- | --- | --- |
| R6.1 | Markdown renderer for help entries: headings, lists, emphasis, code, links between entries, glossary terms with hover tooltips, `::diagram{}` blocks | `content/markdown.ts`, `ui/help/` (T4.2) | R1.8, R4.1 | M | Sonnet, medium |
| R6.2 | Help drawer: open from `?` buttons and the `?` key, back and forward, index, Esc closes; the panel stays playable | `ui/help/HelpDrawer.tsx`, `help-store.ts` (T4.1) | R6.1, R4.2 | M | Sonnet, medium |
| R6.3 | "Try this": Set it up, A/B, Undo, tied to the track | `state/try-this.ts` (T4.3) | R6.2, R4.3 | S | Sonnet, medium |
| R6.4 | Animated concept diagrams in the egui painter | `ui/help/Diagrams.tsx` (T4.5) | R6.1 | M | Sonnet, medium |
| R6.5 | Help content review for desktop wording ("browser", "reload", "Start audio", IndexedDB) through the validator, keeping British spelling; shared files stay valid for the JS app while both exist | `content/help/` (T4.7) | R6.2 | S | Sonnet, medium |

Content files are read from `content/help/` and embedded in the binary at build time (`include_dir`) so the bundle is self-contained.

#### As built (R6, issue #17)
- **Check of R5:** the R5.1 to R5.7 deliverables are in place and nothing was missing that can be built without a Mac. The items the R5 notes list as not ported (waveform icons, vertical mixer sliders, OS key-layout labels, `data-no-shift-sustain`) stay as recorded there; M2 still needs a person on a Mac.
- **Content in the binary:** `synth-content`'s `build.rs` writes one `include_str!` per file of `content/help/`, and `HelpContent::embedded()` parses them, so no `include_dir` dependency was needed. A test checks the embedded content equals the files on disk. `TryThis::changes()` turns an experiment's YAML values into registry values.
- **R6.1 `synth-ui::help::render`:** draws the `synth_content` block tree. Inline text is flattened into styled runs and laid out with `horizontal_wrapped`, so a paragraph wraps as one flow while each link and glossary term is its own widget. `help:` links open entries. A glossary term is underlined, shows "Term. Definition" on hover, and carries the definition as its accesskit value. Headings are accesskit `Heading` nodes. egui's bundled fonts have no arrow glyphs, so the renderer spells out ← → ↑ ↓ as Left, Right, Up and Down; the shared files keep the arrows.
- **R6.2 `synth_state::HelpStore`, `synth-ui::help::drawer`:** the store ports `help-store.ts` (open, back, forward, close, per-entry scroll) and adds `toggle` for the Help button and menu item. The drawer has Back, Forward, Index and Close, the index in signal-flow order, the entry, "Hear it in a preset" and, for control entries, "Related". It returns `HelpAction`s; the app applies them. `?` opens help for the focused control: the kit's controls and help buttons record their help id while focused (`kit::note_focused_help`), which replaces `data-help-for`. Esc closes the drawer before the keyboard player's unclaimed-key pass, so it does not also stop the sound. Opening an entry shows the tab its control is on. Not ported: outlining the described controls and returning focus to the opener after Esc.
- **R6.3 `synth_state::TryThisStore`:** ports `try-this.ts` with its tests. The demo note's timer became `tick(now)` on the audio clock, and the track check became `sync(selected_track_id)`. Its note events go to the bus and the selected engine like keyboard notes, and "Set it up" starts audio when it is off.
- **R6.4 `synth-ui::help::diagrams`:** harmonics (with its waveform choice), filter sweep, ADSR, LFO target, beating and unison, painted from `synth_core::viz`. Each is an accesskit `Image` with the JS label and caption. A diagram requests repaints only while drawn, and holds one frame when `style.animation_time` is 0, the nearest egui has to reduced motion.
- **R6.5 content:** the help files had no browser wording ("browser", "reload", "Start audio", IndexedDB) to change. Two lines changed, true in both apps: the piano roll's Alt now says "(Option on a Mac)", and the keyboard section says the first Escape closes an open help drawer. `npm run content` and `cargo xtask check-content` both pass.
- **Not checked here:** the build machine had no display and no audio device, so the drawer ran only headless through egui_kittest. VoiceOver reading the drawer, and hearing a "Try this" demo note, still need a person on a Mac.

### Phase R7: Composer

| ID | Task | Ports (JS) | Depends on | Complexity | Model / effort |
| --- | --- | --- | --- | --- | --- |
| R7.1 | Track list and arrangement overview: rows with colour, name, fader with typed values, mute, solo, move, duplicate, delete; overview lanes | `ui/composer/tracks/` (T5.6) | R4.3, R2.8 | M | Sonnet, medium |
| R7.2 | Transport controls: play, stop, return to start, loop, metronome, count-in, tempo; Space and Home | `TransportControls.tsx` (T5.2) | R3.1, R4.3 | S | Sonnet, medium |
| R7.3 | Piano roll rendering: grid, key column with audition, velocity colours, zoom and scroll, ghost notes, loop shading, playhead; 5,000 notes at 60 fps | `ui/composer/piano-roll/draw.ts`, `PianoRoll.tsx` (T5.3a) | R1.3, R4.2 | L | Sonnet, high |
| R7.4 | Piano roll editing: all T5.3b interactions through `History`, keyboard-only editing with an accessible status line | `state/piano-roll-edit.ts` (T5.3b) | R7.3, R1.4, R1.1 | XL ★ | Sonnet, high |
| R7.5 | Project menu: new (with confirmation), open, save, save as, rename; native dialogs; document-edited dot in the title bar; `.synthlab.json` file association | `ProjectMenu.tsx`, `project-file-store.ts` (T5.7) | R1.5, R4.3 | S | Haiku, medium |

**Milestone M3 (feature parity with the JS app as of this plan):** every README feature works in the desktop app. The JS app is frozen for features (section 8).

#### As built (R7, issue #19)
- **Check of R6:** the R6.1 to R6.5 deliverables are in place. Two gaps the R6 notes listed as not ported were in reach and are closed here. While the drawer shows an entry, the controls and sections it describes draw an accent outline (`kit::set_described_help`, `kit::outline_if_described`, the JS `.help-highlight`). When help closes, by Esc, the Close button or the Help button, focus goes back to the widget that had it when help opened.
- **R7.1 `synth-ui::composer::tracks`:** `track_list(ui, &Project, selected) -> Vec<TrackAction>` ports `TrackList.tsx`, `TrackRow.tsx`, `TrackFader.tsx`, `TrackOverview.tsx` and the maths of `core/arrangement.ts`. Each row has a colour swatch (selects the track), a name field (Enter or leaving the field commits, Esc reverts, a blank name is ignored), a fader with a typed dB value (double click resets to 0 dB), mute, solo, move up and down, duplicate and delete, and an overview lane with the track's notes and the bar lines. The header shows "n of 8" and Add track, disabled with the reason at eight. Each `TrackAction` is named after the one `ProjectStore` call it makes (`TrackAction::apply`). Widget ids are keyed by track id, so focus stays on a move button after a reorder. The bundled fonts have no arrow or media glyphs, so the icons are painted. Not ported: the row group's accessible label (it is a hover tip), and moving focus back to the list after a delete. As in the JS app, adding, removing and moving tracks are not undo steps.
- **R7.2 `synth_audio::SeqTransport`, `synth-ui::composer::transport`:** `SeqTransport` is the real `TransportDriver`: the control side of the sequencer, a cheap `Clone` handle over a `SequencerFeed` and a copy of the project. One clone is the `TransportStore`'s driver; the app keeps another and, each frame, calls `update(project, slots)` (track id to engine slot, from `TrackEngines::slots`), `set_metronome` and `pump`, which feeds events 100 ms ahead through `Controller::send_seq` and reports `Playing` and `Ended`. Stop and seek go out as `silence_seq`, which releases exactly the notes the sequencer started. A device change while playing restarts the plan from the last playhead. `transport_bar` (in the top bar, as in the JS app) has return to start, play and stop, loop, metronome, count-in, a typed tempo and the bar.beat readout (an accesskit `Timer`); `unclaimed_keys` adds Space (play and stop) and Home (return to start) when no widget or text field took them. Play starts audio when it is off. Not handled: output latency in the playhead, and the sequencer's display note events on the bus.
- **R7.3, R7.4 `synth_state::piano_roll`, `synth-ui::composer::piano_roll`:** `PianoRollView` and `PianoRollEdit` port `piano-roll-view.ts` and `piano-roll-edit.ts` on top of `synth_core::piano_roll`; every edit is one step on the shared history, tagged with its track. `piano_roll(ui, &mut Editor, &mut PianoRollState, &PianoRollModel) -> Vec<PianoRollAction>` ports `PianoRoll.tsx`, `draw.ts`, `EditToolbar.tsx`, `StatusRegion.tsx` and `useAudition.ts`: grid, key column with audition and glissando, velocity colours, zoom and scroll, ghost notes of the other tracks, loop shading and the playhead. Only visible notes are drawn and the note indexes are rebuilt only when the project changes; a test draws 5,000 notes. Mouse: click to add, drag to draw a length, move, resize from the right edge, Alt bypasses snap, Shift click and box select, Esc cancels a drag; placed and moved notes sound for 0.22 s. Keys (arrows, Enter, Delete, Backspace, Esc, Page Up and Down, + - [ ] and the Cmd shortcuts) are taken only while the grid has focus. The grid is named "Piano roll grid for X, N notes", carries the help text as its description, and the status line is a polite live region. Audition notes go to the selected track's engine like the on-screen keyboard, and stop when the tab is hidden. Not ported: plain letter keys such as F (fit), because the keyboard player takes letters first (the "Fit to notes" button works), and a lost mouse release commits the drag where the JS cancels it.
- **R7.5 `synth-ui::project_menu`:** `ProjectMenu` ports `ProjectMenu.tsx`: a Project button with the autosave status beside it (and the autosave notice with its dismiss button), and a panel with the project name, whether there are changes not saved to a file, New project (asking "Discard the changes that are not saved to a file?" first), Open file, Save file and Save as. File > New, Open, Save and Save as run the same commands (`ProjectMenu::command`). Save writes the file the project was last opened from or saved to, and asks for a path the first time. As with presets, there are no native panels before R8: Open and Save as take a typed path, and a `.synthlab.json` file dropped on the window opens (R8 added a question before any of these replaces changes not saved to a file). The window title is the project name with a leading dot while there are changes not saved to a file (`project_menu::window_title`); the native document-edited dot and the `.synthlab.json` file association need the bundle (R8.1). Autosave is wired: the app restores `project.json` from the data folder on start (an unreadable copy is kept as `project.backup.json`), saves it 500 ms after a change (5 s at most during a long drag) and flushes it on quit.
- **Tests:** egui_kittest tests for the track list (every case of `TrackList.test.tsx` and `arrangement.test.ts`), the transport bar and its keys, the piano roll and the project menu; the store tests of `piano-roll-edit.test.ts` (a representative subset, with its fuzz test), `piano-roll-view.test.ts` and the piano-roll half of `unified-history.test.ts`; `synth-audio/tests/transport.rs` renders the driver without a device (first note on the exact frame, stop, seek, count-in, song end and loop); and app tests for the Composition tab, Space, autosave, New project and the help focus.
- **Not checked here:** the build machine had no display and no audio device, so the composer ran only headless through egui_kittest. M3 still needs a person on a Mac: play a song with the transport, edit it in the piano roll at 5,000 notes, and save and reopen it.

### Phase R8: macOS release

| ID | Task | Depends on | Complexity | Model / effort |
| --- | --- | --- | --- | --- |
| R8.1 | App bundle: icon, `Info.plist` (bundle id, version, minimum macOS, document types), `.dmg`; universal binary; `cargo xtask bundle` | M2 | S | Haiku, low |
| R8.2 | Signing and notarisation (`codesign` with hardened runtime, `notarytool`, stapling) in CI with secrets; the human provides the Developer ID | R8.1 | S | Haiku, medium + human |
| R8.3 | Accessibility pass with VoiceOver (focus order, names, live status, contrast) | M3 | M | Sonnet, medium |
| R8.4 | Performance on an M1 Air: 8×8 with all effects, no xruns at a 256-frame buffer; idle CPU near zero; 30-minute memory soak | M3, R3.2 | M | Sonnet, high + human |
| R8.5 | README and `CLAUDE.md`: desktop build, test and release instructions | M3 | S | Haiku, low |

#### As built (R8)
- **Check of R0 to R7:** `cargo xtask check` passes, `cargo deny` included. The items earlier phases deferred to R8 are done: the native menu bar (R4), native open and save panels (R5, R7), the document-edited dot and the `.synthlab.json` file association (R7). Still unported: the waveform icons on the segmented controls, vertical mixer sliders, and the OS key-layout labels on the on-screen keyboard. Also the piano roll's `data-no-shift-sustain`: on the desktop any Shift press holds sustain (`synth-ui/src/keyboard/player.rs`), so Shift in the piano roll (extending the selection, octave transpose) also sustains, unlike in the web app.
- **Menus, panels and files:** `synth-app/src/app/menu.rs` builds the native bar (`muda`) from `shell::MENUS`, with a Window menu added; the in-window menu remains on other systems and in headless tests. Open, Save, Save as, preset Import and Export use macOS panels (`rfd`); the typed-path dialogs remain where there are none. A save name without `.synthlab.json` gets it, and the panel asks again if the corrected name exists. A new crate, `synth-macos`, receives the open-document Apple event, so Finder, the Dock and `synth-lab <file>` open projects. The close button shows the edited dot, and the title dot stays where there is no native mark. The piano roll's Cmd+C, X and V, which by the code did nothing in the desktop app, now work. A menu command that has something to show (New with unsaved changes, Open, Save as, Import, Export) restores a minimised window. "Settings…" is greyed out, as there is no settings window. Project files are saved to a temporary file and renamed, so a failed save leaves the old one.
- **R8.1 bundle:** `cargo xtask bundle [--native]` builds `Synth Lab.app` (universal through `lipo`, minimum macOS 11.0, bundle id `com.github.babak4.synth-lab`, an icon drawn in code) and a `.dmg` with macOS's own tools. cpal's loopback code names `AudioHardwareDestroyProcessTap` (macOS 14.2), which, imported strongly, stopped the app launching on anything older; `synth-app/build.rs` links CoreAudio weakly, and the task fails if a slice imports that symbol (or its `Create` partner) strongly. The check knows only those two. All the imported symbols of both slices were also compiled once against the availability annotations of the macOS 27.2 SDK: no other is newer than 11.0 (private CoreGraphics calls and runtime support symbols have none to check). That is not proof that the app runs on 11.0: Objective-C classes and selectors, looked up at run time, are not covered, and it has not been run there.
- **R8.2 signing:** the bundle is always signed with the hardened runtime, ad-hoc by default, with no entitlements. `--sign` and `--notarise` sign with a Developer ID, notarise, staple and assess; `.github/workflows/desktop-release.yml` does the same for a `desktop-v*` tag and drafts a release. Steps and secrets are in `desktop/RELEASING.md`.
- **R8.3 accessibility:** an automated audit of the accessibility tree, keyboard order, focus ring and contrast (`desktop/ACCESSIBILITY.md`). It led to fixes to Tab order, the focus ring, live regions, control names, contrast, the top bar and the on-screen keyboard's width. VoiceOver itself has not been run.
- **R8.4 performance:** measured on an M3, not an M1 (`docs/performance.md`, "Desktop"). At 256 frames a 30-minute muted run of 8 × 8 at 96 kHz had no xruns; shorter runs on a busier machine had up to 11. Resident memory did not grow over the 30-minute soak, which covers the audio engine with notes held, not the window or editing. Idle CPU is about 0% with audio off and about 1% with it on. The distortion is cheaper, and the app redraws only while something sounds or the transport plays. New flags: `--mute`, `--audio-on` and `--bench … --buffer`.
- **R8.5:** `README.md` and `CLAUDE.md` cover building, testing, bundling, releasing, the data folder and the crate layout.
- **CI after R8:** the desktop check moved to `ubuntu-latest`, because `macos-latest` runners often could not be had. The macOS-only code is now compiled and tested only on a Mac, by the pre-push hook (`.githooks/`, switched on with `make hooks`). The release workflow still runs on macOS.
- **Deviations:**
  - The bundle is made by `xtask`, not `cargo-packager` or `cargo-bundle` (section 1): no extra tool, and full control of `Info.plist`.
  - `unsafe` is also allowed in `synth-macos` (4.2 rule 5 names only `synth-audio`).
  - macOS matches a file's type by its last extension only, so the app claims `public.json` as an alternate handler. It is offered under Open With; a double click does not open a project unless the user makes Synth Lab the default for JSON.
  - Only the `.dmg` is stapled, so the app copied out of it needs Gatekeeper's online check at first launch.
  - Unsaved work: the web app's Open and drag and drop replace it without asking. The desktop asks first, as New project does, however a project file is opened: File > Open (after the file is chosen), the Project panel's Open, a drop on the window, Finder or the command line. Only the question's own button discards (New, Open or a drop repeated asks again, and a later file replaces the one asked about), and saving withdraws the question. The unsaved flag is kept in `settings.json` so it survives a restart; after upgrading, a project from an older version that is not empty counts as unsaved.
  - Shift+Cmd+/ opens macOS's Help menu search, not the help index ("Synth Lab help" is in that menu).
  - The LFO plot's marker holds still while nothing sounds; in the web app it moves.
  - Look changes, not yet approved by the owner: teal held keys, hollow rings for unlit toggle lamps, an edge on piano-roll notes, a focus ring on every control, preset actions under the preset list, the autosave status under Project, and a one-row keyboard toolbar. The tab body is about 42 px shorter; the piano roll still scrolls some 14 px, as before.
- **Known gaps:** There are no settings. The app asks for a 128-frame buffer, which misses a deadline now and then at 8 × 8 and 96 kHz. In the release workflow, the tag is not checked against the version in `desktop/Cargo.toml` (which names the `.dmg`), re-running a tag replaces the release's `.dmg`, notarisation has no time limit, and the build does not use `--locked`. `settings.json` and exported presets are not written atomically. `desktop/Cargo.toml` says `license = "MIT"` while the README says the licence is not yet decided (the owner should decide before a release). A failed notarisation leaves a `.dmg` with the release's name, and a `--native` `.dmg` has the same name as the universal one. The `golden-update` task and the Rust golden files (3.1, 6.2) do not exist.
- **Checked in the real app:** by temporary probes and launches, not by a person at the screen: the file panels appear; the menu tree, its shortcuts including Shift+Cmd+Z, and Quit saving the last edit (the shortcuts with synthetic key events sent from inside the app, Cmd+X, C, V, A, comma and ? only with hand-built ones; Quit on logout or from the Dock by calling `terminate:` from inside the app); files opening with `open -a` and as arguments; the ad-hoc signed, hardened bundle starting. No sound was played through the app, and nothing was looked at on screen except the icon image.
- **Still needs a person:**
  - Developer ID signing and notarisation (the certificate and the five secrets), and a first run of the release workflow. Play a note in the signed build before publishing: audio under the hardened runtime is unverified.
  - VoiceOver, with the script in `desktop/ACCESSIBILITY.md`.
  - An M1 run of the R8.4 measurements; key-to-sound latency (M2), UI frame time and a long session in the app itself.
  - On screen: the menus and About panel, clicking through the file panels, the edited dot, the confirmation before opening over unsaved work (Open, a drop on the window, Finder), Finder's Open With, double click and Dock drop, the disk image window, and the look changes above.
  - In the real app: the shortcuts from a physical keyboard, a real Dock quit and logout, Cut, Copy and Paste inside a file panel, and the visualisers waking on a note and settling.
  - Listening: the A/B at M1, playing the instrument for M2, and the composer for M3 (play, edit at 5,000 notes, save and reopen). Unplugging headphones during playback (R3.1).
  - A macOS 11 system (that the app launches and plays there is unproven), an Intel Mac, and running the app on Linux (CI compiles and tests it there, the macOS code being behind `cfg`).

### Phase R9: Remaining roadmap, built in Rust only

The JS plan's open tasks are built once, in Rust, after M3 (or during R7 if capacity allows): T5.5 recording from the keyboard (records `NoteOn`/`NoteOff` with audio-clock timestamps, much simpler with the sequencer on the audio thread), T5.3c velocity lane, the T4.6 independent accuracy review, and the phase 7 Serum-style theme as a restyle of the R4.1 tokens. Web MIDI (v1.1) becomes CoreMIDI via `midir`, and WAV export (v1.1) reuses the offline renderer from R2.1 with `hound`.

---

## 6. Testing strategy

### 6.1 Test layers

| JS layer today | Rust replacement | Runs |
| --- | --- | --- |
| Vitest `unit` (pure logic in `core`, `state`, `content`) | `cargo test` in `synth-core`, `synth-state`, `synth-content`; `proptest` where the JS code fuzzes | Any machine, no audio device |
| Vitest `audio` (OfflineAudioContext in headless Chromium) | `cargo test` in `synth-dsp` on offline renders: assertions on samples and spectra, never wall-clock time | Any machine |
| jsdom component tests | `egui_kittest`: query by role and label, simulate clicks and keys | Any machine, headless |
| Playwright e2e on three browsers | `egui_kittest` app-level tests against the whole `synth-app` with `MockAudioHost` and real state; a small set of manual smoke checks on the real app per release | Any machine; one browser engine instead of three |
| Golden renders (`tests/golden/*.json`) | `insta` snapshots of render fingerprints in `desktop/tests/golden/`; `cargo xtask golden-update` then review the diff | |
| `npm run content` | `cargo xtask check-content` | CI |
| `bench.html` | R3.2 live benchmark plus `criterion` offline benchmarks | Human on target hardware |

### 6.2 Sound parity

New Rust DSP will not be bit-identical to Chromium's, so the JS golden files are not reused. Parity is checked by **measurements** (pitch, spectral peaks, envelope timing, filter magnitude, loudness) with tolerances, using reference numbers taken once from the JS audio tests, and by the human's A/B listening at milestone M1. After M1, the Rust goldens become the regression baseline.

### 6.3 Real-time safety

`assert_no_alloc` wraps the callback in debug builds and in every engine test; a CI test runs the engine under it with every parameter changing. Clippy's `disallowed_methods` bans blocking and printing calls (`Mutex::lock`, `println!`, file I/O) in `synth-dsp`, and reviews check that any `Vec` growth happens only outside the callback.

---

## 7. Dependencies and parallel waves

```
R0.1 ─► R0.2★ ─► R0.3★ ─┬─► R1.1 … R1.8 (all parallel)
                        ├─► R2.1 ─► R2.2★ R2.3 R2.4 R2.5★ R2.6 (parallel) ─► R2.7★ (needs R1.7) ─► R2.8★ (needs R1.2)
                        │                                                     └─► R3.1★ ─► R3.2
                        └─► R4.1 ─► R4.2★ ─► R4.3
                                     └─► R5.1 … R5.7 (need R3.1 for real sound; mock engine before)
                                          └─► R6.1 … R6.5
                                          └─► R7.1 … R7.5 (R7.4★ needs R1.1, R1.4, R7.3)
M3 ─► R8.1 … R8.5, R9
```

| Wave | Tasks in parallel | Notes |
| --- | --- | --- |
| 0 | R0.1, then R0.2, then R0.3 | Serial. One agent, or the human (section 9). Everything else waits for the locked contracts |
| 1 | R1.1 to R1.8, R2.1, R4.1 | Up to ten agents; every task owns its own module |
| 2 | R2.2 to R2.6, R4.2, R4.3 | DSP lane and UI lane run side by side; UI uses `MockEngine` |
| 3 | R2.7, R5.1, R5.3, R5.4, R5.5, R6.1 | R2.7 is the critical path; give it the strongest agent and a ★ review |
| 4 | R2.8, R3.1, R5.2, R5.6, R6.2, R6.4, R7.3 | M1 at the end of R2.8 |
| 5 | R3.2, R5.7, R6.3, R6.5, R7.1, R7.2, R7.5 | M2 when R5.7 merges |
| 6 | R7.4 | M3 when it merges |
| 7 | R8.1 to R8.5, R9 | Release and new features |

Merge conflicts to expect: `synth-app/src/main.rs` (composition root) and the layout module in `synth-ui`. Keep wiring changes small and merge them in priority order.

**Critical path:** R0.1 → R0.2 → R0.3 → R2.1 → R2.2 (or R2.5) → R2.7 → R3.1 → R5.7 → M2. UI and help work run beside it.

**Worktree setup for agents:** each agent works in its own git worktree on `rust/<ID>-<slug>`, runs `cargo xtask check` before reporting, and shares one `CARGO_TARGET_DIR` per machine only if builds are serialised (parallel builds should use separate target directories to avoid lock contention).

---

## 8. The JS app during the port

- The JS app stays in the repository, runnable, as the behavioural reference and for listening comparisons, until M3.
- **Feature freeze at M1:** after M1, JS changes are bug fixes and content fixes only; new features go into R9.
- Shared assets (`content/help/`, factory presets) stay at their current paths, read by both apps, until the JS app is retired. R6.5's wording changes must keep the JS content check passing, or the JS app is retired first.
- Retiring the JS app (removing `src/`, the Node toolchain and its CI, and moving shared assets) is a separate decision for the owner after M3, not part of this plan.

---

## 9. Learning Rust along the way

Suggested tasks for the owner to write by hand (with an agent as reviewer rather than author), in order of difficulty:

1. **R1.6 visualisation maths** and **R1.5 project ops:** plain functions, structs, `Vec`, tests. A gentle start.
2. **R0.2 parameter registry:** enums, `match`, `serde`, and a first macro.
3. **R1.1 undo history:** generics and ownership of past states.
4. **R2.3 filter** and **R2.4 envelopes:** numeric code, slices, `&mut self`; immediate audible results through the offline renderer.
5. **R4.1 a knob widget:** the egui model, ids and responses.
6. **R3.1 the audio bridge** (read the agent's version and its review closely): threads, `Send`, atomics, lock-free queues. The hardest Rust in the project.

Recommended reading: *The Rust Programming Language* (chapters 1 to 10 before R0.2, 13 and 16 before R3.1), the egui demo app source, and Ross Bencina's "Real-time audio programming 101: time waits for nothing" for the audio-thread rules.

---

## 10. Risks

| Risk | Mitigation |
| --- | --- |
| Sound differs from the browser version | Web Audio's own biquad formulas, measured parity tests, A/B listening at M1 before UI work depends on it |
| egui layout falls short of the fixed-viewport design | R4.2 is ★ and early, with `MockEngine`; if it fails, Iced is the fallback for the UI crates only (core, state, DSP and audio crates are GUI-independent) |
| Audio-thread mistakes (allocation, locks) cause dropouts | `assert_no_alloc` in tests and debug builds, ★ reviews of R2.7, R2.8 and R3.1, the R3.2 benchmark |
| Accessibility regresses from the DOM version | AccessKit names checked in every `egui_kittest` test; R8.3 VoiceOver pass |
| Crate APIs move (egui ships breaking releases a few times a year) | Pin versions in the workspace; upgrade egui crates together in one task; never mid-wave |
| The port takes longer than expected | The phases deliver a usable app at M2 (instrument) before the composer; if needed, the Tauri route (Rust audio engine behind the existing React UI) reuses R0 to R3 unchanged |
| Shared content diverges between the two apps | Section 8 rules; one validator in each app until the JS app is retired |

---

## 11. Summary table

| ID | Task | Complexity | Model | Effort | ★ |
| --- | --- | --- | --- | --- | --- |
| R0.1 | Workspace scaffold and CI | S | Haiku 5.5 | low | |
| R0.2 | Parameter registry and Patch | M | Sonnet 5.5 | high | ★ |
| R0.3 | Engine, project and event contracts | M | Sonnet 5.5 | high | ★ |
| R1.1 | Undo/redo history | M | Sonnet 5.5 | medium | |
| R1.2 | Sequencer plan and tick maths | L | Sonnet 5.5 | high | ★ |
| R1.3 | Piano-roll geometry and snap | M | Sonnet 5.5 | medium | |
| R1.4 | Piano-roll edit ops | L | Sonnet 5.5 | high | ★ |
| R1.5 | Project ops, mixing, file format | M | Haiku 5.5 | medium | |
| R1.6 | Visualisation maths | S | Haiku 5.5 | medium | |
| R1.7 | Voice allocator | M | Sonnet 5.5 | high | ★ |
| R1.8 | Help content model and validator | M | Sonnet 5.5 | medium | |
| R2.1 | DSP primitives and render harness | M | Sonnet 5.5 | high | |
| R2.2 | Oscillators | L | Sonnet 5.5 | high | ★ |
| R2.3 | Filter | M | Sonnet 5.5 | high | |
| R2.4 | Envelopes and LFO | M | Sonnet 5.5 | high | |
| R2.5 | Effects | L | Sonnet 5.5 | high | ★ |
| R2.6 | Master chain and analysis | M | Sonnet 5.5 | medium | |
| R2.7 | Voice and engine assembly | XL | Sonnet 5.5 | high | ★ |
| R2.8 | Mixer, sequencer, metronome | L | Sonnet 5.5 | high | ★ |
| R3.1 | cpal host and command bridge | L | Sonnet 5.5 | high | ★ |
| R3.2 | Live benchmark | S | Haiku 5.5 | medium | |
| R4.1 | Theme and component kit | M | Sonnet 5.5 | medium | |
| R4.2 | App shell and tabbed layout | L | Sonnet 5.5 | high | ★ |
| R4.3 | State stores | L | Sonnet 5.5 | medium | |
| R5.1 | Synth panel sections | M | Sonnet 5.5 | medium | |
| R5.2 | Visualisers | M | Sonnet 5.5 | medium | |
| R5.3 | Per-section plots | M | Sonnet 5.5 | medium | |
| R5.4 | Presets | S | Haiku 5.5 | medium | |
| R5.5 | Laptop keyboard player | M | Sonnet 5.5 | high | ★ |
| R5.6 | On-screen keyboard | S | Haiku 5.5 | medium | |
| R5.7 | Note router and wiring | S | Sonnet 5.5 | medium | |
| R6.1 | Markdown renderer | M | Sonnet 5.5 | medium | |
| R6.2 | Help drawer | M | Sonnet 5.5 | medium | |
| R6.3 | Try this | S | Sonnet 5.5 | medium | |
| R6.4 | Animated diagrams | M | Sonnet 5.5 | medium | |
| R6.5 | Help content for desktop wording | S | Sonnet 5.5 | medium | |
| R7.1 | Track list and overview | M | Sonnet 5.5 | medium | |
| R7.2 | Transport controls | S | Sonnet 5.5 | medium | |
| R7.3 | Piano roll rendering | L | Sonnet 5.5 | high | |
| R7.4 | Piano roll editing | XL | Sonnet 5.5 | high | ★ |
| R7.5 | Project menu and files | S | Haiku 5.5 | medium | |
| R8.1 | App bundle | S | Haiku 5.5 | low | |
| R8.2 | Signing and notarisation | S | Haiku 5.5 | medium | |
| R8.3 | Accessibility pass | M | Sonnet 5.5 | medium | |
| R8.4 | M1 performance | M | Sonnet 5.5 | high | |
| R8.5 | Docs | S | Haiku 5.5 | low | |

---

## 12. Sources consulted (December 2026)

- egui 0.37 release notes (AccessKit always on, `egui_kittest` accessibility checks): https://github.com/emilk/egui/releases/tag/0.37.0
- Iced 0.14 release (headless and end-to-end testing; 1.0 not yet released): https://github.com/iced-rs/iced/releases/tag/0.14.0
- Rust GUI comparisons, 2026: https://ruststudio.org/rust-gui-framework-comparison and https://www.pistack.xyz/posts/2026-08-25-rust-gui-frameworks-egui-iced-slint-comparison/
- cpal 0.18: https://docs.rs/crate/cpal/latest
- fundsp 0.23: https://lib.rs/crates/fundsp
- Web Audio API, biquad filter formulas: https://www.w3.org/TR/webaudio/#filters-characteristics

Versions are as of December 2026; R0.1 pins exact versions and should re-check them.
