# Synth Lab for macOS (Swift) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rebuild Synth Lab as a native macOS app in Swift with every feature and capability the web app has today.

**Architecture:** A Swift package under `macos/` mirrors the web app's layers: a pure core, a hand-written real-time DSP engine (rendered through one `AVAudioSourceNode`, and offline in tests), observable stores, and a SwiftUI/AppKit UI that cannot import the audio layer. The web app stays in the repository, untouched, as the behaviour reference until parity is signed off; help content, factory presets, golden audio fingerprints and file formats are shared with it.

**Tech Stack:** Swift 6 (language mode 6), SwiftUI + AppKit, AVFoundation/CoreAudio, Accelerate, `Synchronization`, Observation, Swift Testing, XCUITest, XcodeGen, Yams.

**Spec:** `Synth Lab — Educational Synthesiser PRD.md` (product). Behaviour reference: the TypeScript under `src/`, `tests/` and `content/` at commit `23a4f9d`. Executors read both.

## Decisions to confirm before execution

These were chosen by the plan author. Changing one changes the tasks noted.

| # | Decision | Alternative not taken | Affects |
| --- | --- | --- | --- |
| D1 | Native Swift rewrite; no web view or JavaScript at runtime | Wrapping the web app (PRD §7 mentions Tauri) | all |
| D2 | Own DSP code in one source node, because Web Audio's per-voice automation, shared reverb and offline tests have no `AVAudioUnit` equivalent | Graph of `AVAudioUnit` effects | M10–M15 |
| D3 | macOS 15 minimum, Apple silicon (arm64) only | Universal binary with Intel | M1, M32 |
| D4 | Same repository, new `macos/` folder; the web app is not deleted | New repository | M1 |
| D5 | Dependencies: Yams (help front-matter) and XcodeGen (build tool) only | Hand-kept `.xcodeproj` | M1, M9 |
| D6 | Developer ID signing and notarisation; no Mac App Store | App Store | M32 |

## Scope

**In:** everything that works in the web app today (see the parity matrix at the end).

**Out (not built in the web app yet, so not part of a migration):** keyboard recording (T5.5), velocity lane (T5.3c), the help update T4.7, the Serum theme (T7.x), chorus, MIDI, WAV export. The event bus keeps `audioTime` and the transport keeps its `recording` phase so recording can be added later. **Web-only, replaced:** PWA (the app is offline by nature), `/bench.html` (a `SynthBench` command), `#kit` demo page (SwiftUI previews).

## Global Constraints

- Platform: macOS 15.0+, arm64. `swift-tools-version: 6.0`. No compiler warnings.
- Layout of targets and allowed imports (enforced by `Package.swift` dependencies; a UI file importing audio must fail to build):

| Target | May depend on | Replaces |
| --- | --- | --- |
| `SynthCore` (Foundation only) | — | `src/core` |
| `SynthContent` | Core, Yams | `src/content` |
| `SynthDSP` | Core, Accelerate, Synchronization | `src/audio` (signal code) |
| `SynthStore` | Core, Content, Observation | `src/state`, parts of `src/app` |
| `SynthAudio` | Core, DSP, Store, AVFoundation | host, sequencer, mixer wiring |
| `SynthUI` | Core, Content, Store, SwiftUI, AppKit. **Never DSP or Audio** | `src/ui` |
| `SynthTestSupport` | Core, DSP | `src/audio/testing`, `analysis.ts` |
| `SynthBench` (executable) | DSP, TestSupport | `src/bench` |
| `App/` (Xcode app target) | all except TestSupport, Bench | `main.tsx`, `app/runtime.ts` |

- **Porting rule:** where a task names a TypeScript file, port its behaviour, constants and error strings exactly. Where it names a TypeScript test file, port **every case** to Swift Testing with the same names and values; the Swift test shown in Step 1 is only the first. If this plan and the TypeScript disagree, the TypeScript wins, except for "Intentional differences" below.
- Units and ranges come from the parameter registry; `%` values are stored as fractions. Musical time is integer ticks, PPQ = 960. Engine time is audio-clock seconds.
- File compatibility: `.synthlab.json` projects and preset `.json` files open in both apps. `schemaVersion` stays 1.
- Shared, single-copy resources: `content/help/**`, `src/presets/factory-presets.json`, `tests/golden/*.json`. Do not duplicate them under `macos/`.
- Render thread rules: no heap allocation, locks, Objective-C messaging, Swift `Array` growth or actor hops inside `SynthRenderer.render`.
- Hearing safety: master starts at −12 dB on every launch; limiter and final `±1` clipper have no bypass.
- Limits: 8 tracks, 8 voices per track, 1–64 bars, tempo 40–240.
- British English in all user-facing text. Same labels and messages as the web app.
- Privacy: no network access, no analytics.
- Window: minimum content size 1280×720; no tab requires window-level scrolling; keyboard and output strip always visible.
- Each task is a branch `task/M<n>-<slug>`, ends green on `swift test --package-path macos` (plus UI tests where listed) and one or more commits.

### Intentional differences from the web app

| Web | macOS |
| --- | --- |
| Ctrl/Cmd shortcuts, Alt bypasses snap | ⌘ shortcuts (Ctrl also accepted in the piano roll), ⌥ bypasses snap |
| IndexedDB autosave and presets | `~/Library/Application Support/SynthLab/`: `project.json`, `project-backup.json`, `presets/<id>.json` (sandbox container) |
| File download / upload | `NSSavePanel` / `NSOpenPanel` |
| "Browser storage is unavailable…" | "The app's data folder is unavailable, so this project is not saved automatically. Use Save file… to keep a copy." |
| "Could not save: this browser is blocking local storage…" | "Could not save: the presets folder cannot be written. You can still export the preset as a file." |
| "Could not delete: this browser is blocking local storage." | "Could not delete: the presets folder cannot be written." |
| "Your saved presets could not be loaded in this browser session." | "Your saved presets could not be loaded." |
| "Click the page to play…" | "Click the window to play with your computer keys" |
| Selected tab in `localStorage` | `UserDefaults` key `synth-lab:tab` |
| Key caps from `navigator.keyboard` (Chromium only) | Current input source via `UCKeyTranslate`, live on layout change |
| Compressor with 6 ms look-ahead | Own limiter, 64-frame look-ahead (M10) |
| — | Menu bar commands (File, Edit, Transport, Help); closing the window quits |

## Review Focus

Failure modes the web app never faced, or that no web test covers. Each has its test in the owning task.

1. **Audio output changes while playing** (headphones unplugged, Bluetooth connects, sample rate changes, sleep/wake): transport stops, no stuck notes, sound works on the new device without restarting the app. → M19
2. **macOS swallows a key-up** (⌘ held, menu opened, app switched, save panel opened): every held note and sustain releases. → M25
3. **Stop, seek or panic with notes already queued ahead:** nothing queued sounds afterwards. → M20
4. **Quit or crash around autosave** (quit within 500 ms of an edit, half-written file): the last edit is saved on quit, and a damaged file is backed up, never silently lost. → M18
5. **Playback while the window is hidden or the app is in the background** (App Nap): timing holds and no notes are dropped. → M20

## File structure

```
macos/
  Package.swift            project.yml            .gitignore
  App/                     SynthLabApp.swift, CompositionRoot.swift, Info.plist, SynthLab.entitlements, Assets.xcassets
  Sources/
    SynthCore/             Params/ Contracts/ Model/ Music/ History/ Transport/ PianoRoll/ Viz/ Controls/
    SynthContent/
    SynthDSP/              Realtime/ Master/ Oscillators/ Voice/ Modulation/ Effects/ Engine/
    SynthStore/
    SynthAudio/
    SynthUI/               Theme/ Components/ Shell/ Synth/ Visualisers/ Keyboard/ Help/ Composer/
    SynthTestSupport/      SynthBench/
  Tests/                   one folder per target, plus Fixtures/
  UITests/                 XCUITest, one file per web e2e spec
scripts/export-swift-fixtures.ts
```

## Task overview

| Phase | Tasks | Ends with | Parallel |
| --- | --- | --- | --- |
| 0 Foundations | M1 | An empty app that builds, tests and runs in CI | — |
| 1 Pure core | M2–M9 | All domain logic ported and tested | M2, M3; then M4, M5, M6, M8, M9 in parallel; M7 after M4 |
| 2 DSP | M10–M15 | Offline renders match the web goldens | M10; M11 and M14 in parallel; M12, M13, M15 |
| 3 Services | M16–M20 | Headless app: play, sequence, save | M16; then M17, M18, M19 (after M15); M20 after M17 and M19 |
| 4 UI | M21–M29 | Full parity in the window | M21, M22; then M23–M28 in parallel; M29 after M24, M25, M27 |
| 5 Release | M30–M32 | Audited, measured, notarised | M30, M31, then M32 |

Every task follows the same five steps: failing test, see it fail, implement, see it pass, commit. `T` below means `swift test --package-path macos --filter`.

---

## Phase 0: Foundations

### Task M1: Package, app shell, fixtures and CI

**Files:**
- Create: `macos/Package.swift`, `macos/project.yml`, `macos/.gitignore`, `macos/App/{SynthLabApp.swift,Info.plist,SynthLab.entitlements}`, one placeholder source and test per target, `macos/Sources/SynthTestSupport/RepoPaths.swift`, `scripts/export-swift-fixtures.ts`
- Modify: `Makefile` (add `mac-test`, `mac-run`, `mac-fixtures`, `mac-uitest`), `.github/workflows/ci.yml` (add job `macos` on `macos-15`)

**Interfaces — Produces:** `enum RepoPaths { static let root: URL; static let help: URL; static let presets: URL; static let golden: URL; static let fixtures: URL }` (derived from `#filePath`). Fixtures written to `macos/Tests/Fixtures/`: `registry.json` (all `PARAM_DEFS`, `SECTIONS`), `impulse.json` (per size: length, first 64 samples of each channel at 48 kHz), `web-project.synthlab.json` (`serialiseProject` of a two-track project with notes and non-default patch), `savedAt` fixed so the files are stable. Bundle id `uk.synthlab.app`; sandbox + `com.apple.security.files.user-selected.read-write`; hardened runtime. App resources: folder references to `../content/help` and `../src/presets/factory-presets.json`.

- [ ] **Step 1: Failing test** (`Tests/SynthCoreTests/SmokeTests.swift`)

```swift
@Test func sharedResourcesAreReachable() {
    for url in [RepoPaths.help, RepoPaths.presets, RepoPaths.golden, RepoPaths.fixtures.appending(path: "registry.json")] {
        #expect(FileManager.default.fileExists(atPath: url.path()))
    }
}
```

- [ ] **Step 2:** `T SmokeTests` → fails (no package / missing fixture).
- [ ] **Step 3:** Create the package with the dependency table above, the XcodeGen spec (app target + UI test target), the export script (run with `npx tsx`), Makefile targets and CI job (`make mac-fixtures && git diff --exit-code macos/Tests/Fixtures`, `make mac-test`, `xcodegen && xcodebuild build`).
- [ ] **Step 4:** `make mac-fixtures mac-test mac-run` → tests pass, an empty "Synth Lab" window opens. Add `import SynthDSP` to a `SynthUI` file, confirm the build fails, revert.
- [ ] **Step 5:** `git commit -m "feat(mac): scaffold Swift package, app shell, fixtures and CI"`

## Phase 1: Pure core

### Task M2: Parameter registry, scaling, formatting and parsing

**Files:** Create `Sources/SynthCore/Params/{ParamID,ParamDef,Registry,Scale,Parse}.swift`; Test `Tests/SynthCoreTests/{RegistryTests,ScaleTests,ParseTests}.swift`
**Reference:** `src/core/params/*.ts`, tests `params/parse.test.ts`, the parameter parts of `core/core.test.ts`.

**Interfaces — Produces:**
- `enum ParamID: String, CaseIterable, Codable, Sendable` (raw values are the web ids, 56 patch cases then `master-volume`, `kbd-octave`, `kbd-velocity`, in registry order); `var index: Int`
- `enum ParamValue: Equatable, Sendable { case number(Double), choice(String), flag(Bool) }`
- `enum ParamKind { case continuous(min: Double, max: Double, def: Double, scale: ParamScale, unit: ParamUnit, step: Double), choice(options: [ParamOption], def: String), toggle(def: Bool) }`
- `struct ParamDef: Sendable { id, section: SectionID, label, shortLabel: String?, helpID: String, scope: ParamScope, stage: ParamStage, smoothingMs: Double, kind: ParamKind }`
- `enum Registry { static let all, patch, global: [ParamDef]; static func def(_ id: ParamID) -> ParamDef; static let sections: [SectionDef]; static let sectionHelpIDs, controlHelpIDs: [String] }`
- `struct ContinuousSpec { label, min, max, def, scale, unit, step }` with `ParamDef.continuous: ContinuousSpec?`; `enum Scale { clamp, quantise, valueToNorm, normToValue, stepCount }` taking `ContinuousSpec`; `func formatValue(_ def: ParamDef, _ v: ParamValue) -> String`; `func parseValue(_ spec: ContinuousSpec, _ text: String) -> Result<(value: Double, clamped: Bool), ParseError>` (`ParseError.message`)

- [ ] **Step 1: Failing tests**

```swift
@Test func registryMatchesTheWebFixture() throws {
    // Decode registry.json and compare id, order, section, label, shortLabel, helpId, scope, stage,
    // smoothingMs, type, min, max, default, scale, unit, step and options for every entry.
    #expect(Registry.patch.count == 56)
    #expect(Registry.all.count == 59)
    #expect(try RegistryFixture.load().differences(from: Registry.all).isEmpty)
}
@Test func formatsAndParsesLikeTheWeb() throws {
    let cutoff = Registry.def(.filterCutoff), attack = Registry.def(.ampEnvAttack), master = Registry.def(.masterVolume)
    #expect(formatValue(cutoff, .number(8000)) == "8.00 kHz")
    #expect(formatValue(master, .number(-12)) == "−12.0 dB")
    #expect(formatValue(master, .number(-60)) == "−∞ dB")
    #expect(try parseValue(cutoff.continuous!, "2.5k").get().value == 2500)
    #expect(try parseValue(attack.continuous!, "300").get().value == 0.3)
    #expect(abs(Scale.valueToNorm(cutoff.continuous!, (20.0 * 20000).squareRoot()) - 0.5) < 1e-9)
    #expect(Scale.quantise(Registry.def(.filterKeyTracking).continuous!, 0.7) == 0.5)
}
```

- [ ] **Step 2:** `T SynthCoreTests` → fails to compile.
- [ ] **Step 3:** Implement. Number formatting must reproduce JavaScript `toFixed` with the web's significant-digit rule (`sig` in `scale.ts`), independent of locale.
- [ ] **Step 4:** `T SynthCoreTests` → pass, including all 13 ported parse cases.
- [ ] **Step 5:** `git commit -m "feat(mac): port parameter registry, scaling and typed-value parsing"`

### Task M3: Patch, preset and project models with file format

**Files:** Create `Sources/SynthCore/Model/{Patch,Preset,Project,Validation,ProjectCodec,PresetCodec,FactoryPresets,IDs}.swift`; Test `Tests/SynthCoreTests/{ProjectCodecTests,PresetTests}.swift`; Create `src/core/swift-compat.test.ts`
**Reference:** `core/contracts/{patch,project}.ts`, `core/project-file.ts`, `presets/index.ts`; tests `project-file.test.ts`, `presets/presets.test.ts`, rest of `core.test.ts`.

**Interfaces — Consumes:** M2. **Produces:**
- `struct PatchParams: Equatable, Sendable { subscript(id: ParamID) -> ParamValue; func number(_:) -> Double; func choice(_:) -> String; func flag(_:) -> Bool; static var defaults; func diff(to: PatchParams) -> [(ParamID, ParamValue)] }`
- `struct Patch { var name: String; var params: PatchParams; static var initial: Patch }` (named "Init"), `struct Preset { id, name, description: String?, teaches: String?, auditionPitch: Int?, patch }`
- `struct Note: Equatable, Identifiable, Sendable { id: String; pitch, start, duration, velocity: Int }`; `Track { id, name, colour: String, volumeDb: Double, mute, solo: Bool, patch, notes: [Note] }`; `LoopRegion { enabled, startBar, endBar }`; `TimeSignature { numerator, denominator }`; `Project { name, tempo: Double, timeSignature, lengthBars: Int, loop, tracks }`; `ppq = 960`, `maxTracks = 8`, `ticksPerBar(_:)`, `newID(_ prefix:)` (`prefix_` + 8 hex), `Track.make(index:patch:)`, `Project.new()`, `trackColours`
- `enum ProjectCodec { static func parseFile(_ data: Data) -> Result<Project, CodecError>; static func parseData(_ data: Data) -> Result<Project, CodecError>; static func encodeFile(_ p: Project, savedAt: Date) -> Data; static func encodeData(_ p: Project) -> Data; static func fileName(_ name: String) -> String }`, `CodecError { let message: String }`
- `enum PresetCodec { parse(_:), encode(_:) }`, `FactoryPresets.load(from: URL) throws -> [Preset]`

- [ ] **Step 1: Failing tests**

```swift
@Test func opensAWebProjectAndRoundTripsIt() throws {
    let p = try ProjectCodec.parseFile(Data(contentsOf: RepoPaths.fixtures.appending(path: "web-project.synthlab.json"))).get()
    #expect(try ProjectCodec.parseFile(ProjectCodec.encodeFile(p, savedAt: .now)).get() == p)
}
@Test func explainsBadFilesInPlainWords() {
    func error(_ s: String) -> String? { if case .failure(let e) = ProjectCodec.parseFile(Data(s.utf8)) { e.message } else { nil } }
    #expect(error("{") == "the file is not valid JSON (it may be truncated or not a project file)")
    #expect(error(#"{"format":"x"}"#) == "this is not a Synth Lab project file")
    #expect(error(#"{"format":"synth-lab-project","schemaVersion":2}"#) ==
        "it was saved by a newer version of Synth Lab (file format 2; this version reads format 1)")
    #expect(ProjectCodec.fileName("My song!") == "my-song.synthlab.json")
}
@Test func thirteenFactoryPresetsLoadWithDefaultsFilledIn() throws {
    #expect(try FactoryPresets.load(from: RepoPaths.presets).count == 13)
}
```

- [ ] **Step 2:** `T ProjectCodecTests` → fails.
- [ ] **Step 3:** Implement a hand-written validating decoder over `JSONSerialization` that collects every issue with its path, then formats at most five exactly as `describePath`/`plainMessage` do (then "; and N more"). Missing patch params take defaults; unknown keys are ignored; booleans are not accepted as numbers (check `CFBoolean`); non-integer ticks are errors. Add the Swift-side test that writes `Fixtures/swift-project.synthlab.json`, and `swift-compat.test.ts` asserting `parseProjectFile` accepts it.
- [ ] **Step 4:** `T SynthCoreTests && npx vitest run --project unit src/core/swift-compat` → pass.
- [ ] **Step 5:** `git commit -m "feat(mac): project and preset models compatible with web files"`

### Task M4: Music helpers, keyboard map, mixing, track operations

**Files:** Create `Sources/SynthCore/Music/{Pitch,Decibels,Mixing,KeyboardMap,MacKeyCodes,KeyboardLayout,ProjectOps,Arrangement,Tabs,Rate}.swift`; matching test files
**Reference:** `core/{pitch,db,mixing,keyboard,keyboard-layout,project-ops,arrangement,tabs}.ts`, `audio/modulation/rate.ts` and their tests.

**Interfaces — Consumes:** M2, M3. **Produces:** `mtof(_:a4:)`, `ftom`, `noteName(_:)`, `isBlackKey`; `toDb`, `fromDb`; `faderGain`, `resolveGains(_ [ChannelState]) -> [String: Double]`; `KeyboardMap.pitch(code: String, octave: Int) -> Int?`, `stepVelocity`, `clampOctave`, `labels(forOctave:label:)`; `MacKeyCodes.code(for virtualKey: UInt16) -> String?`; `KeyboardLayout.make(lo:hi:)`, `pitch(atX:y:)`; `Project.addingTrack()`, `duplicatingTrack`, `removingTrack`, `movingTrack(_:to:)`, `updatingTrack(_:_:)` (return `nil` when refused); `layoutMiniNotes`, `barLines`, `nudgeIndex`; `enum TabID`, `Tabs.all`, `tab(forHelpID:)`; `enum Division`, `syncedRateHz`, `syncedSeconds`, `effectiveRateHz`.

Virtual key code → web code (physical positions, layout independent): A 0x00, S 0x01, D 0x02, H 0x04, G 0x05, Z 0x06, X 0x07, C 0x08, V 0x09, B 0x0B, Q 0x0C, W 0x0D, E 0x0E, R 0x0F, Y 0x10, T 0x11, Digit2 0x13, Digit3 0x14, Digit6 0x16, Digit5 0x17, Equal 0x18, Digit9 0x19, Digit7 0x1A, Digit0 0x1D, BracketRight 0x1E, O 0x1F, U 0x20, BracketLeft 0x21, I 0x22, P 0x23, L 0x25, J 0x26, Semicolon 0x29, Comma 0x2B, Slash 0x2C, N 0x2D, M 0x2E, Period 0x2F, Escape 0x35, ShiftLeft 0x38, ShiftRight 0x3C, ArrowLeft 0x7B, ArrowRight 0x7C, ArrowDown 0x7D, ArrowUp 0x7E, Space 0x31, Home 0x73.

- [ ] **Step 1: Failing tests**

```swift
@Test func physicalKeysPlayTheSamePitchOnAnyLayout() {
    #expect(KeyboardMap.pitch(code: MacKeyCodes.code(for: 0x06)!, octave: 0) == 48)  // QWERTZ "Y" position
    #expect(KeyboardMap.pitch(code: MacKeyCodes.code(for: 0x0C)!, octave: 0) == 60)
    #expect(KeyboardMap.pitch(code: "KeyZ", octave: -3) == 12)
    #expect(stepVelocity(120, 1) == 127)
}
@Test func muteBeatsSolo() {
    let g = resolveGains([.init(id: "a", volumeDb: 0, mute: true, solo: true), .init(id: "b", volumeDb: -6, mute: false, solo: false)])
    #expect(g["a"] == 0 && g["b"] == 0)
    #expect(abs(faderGain(-6) - 0.501187) < 1e-6 && faderGain(-60) == 0)
}
```

- [ ] **Step 2:** `T SynthCoreTests` → fails. **Step 3:** Implement. **Step 4:** pass.
- [ ] **Step 5:** `git commit -m "feat(mac): port music, keyboard, mixer and track logic"`

### Task M5: Undo history

**Files:** Create `Sources/SynthCore/History/History.swift`; Test `HistoryTests.swift` — **Reference:** `core/history.ts`, `history.test.ts`, `history-target.test.ts`.

**Interfaces — Produces:** `struct Command<S> { label: String; coalesceKey: String?; target: String?; undo: (S) -> S; redo: (S) -> S }`; `final class History<S>` with `init(get:set:limit: = 200, coalesceMs: = 600, now:, onApply:)`, `execute`, `record`, `group(_:_:)`, `endGesture`, `undo() -> Bool`, `redo() -> Bool`, `removeWhere`, `clear`, `snapshot: HistorySnapshot`, `subscribe`.

- [ ] **Step 1: Failing test**

```swift
@Test func coalescesWithin600MsOnly() {
    var value = 0, clock = 0.0
    let h = History<Int>(get: { value }, set: { value = $0 }, now: { clock })
    func bump(_ to: Int) { let from = value; h.execute(.init(label: "x", coalesceKey: "k", target: nil, undo: { _ in from }, redo: { _ in to })) }
    bump(1); clock = 600; bump(2)
    #expect(h.snapshot.undoDepth == 1)
    clock = 1201; bump(3)
    #expect(h.snapshot.undoDepth == 2)
    _ = h.undo(); _ = h.undo(); #expect(value == 0)
}
```

- [ ] **Steps 2–4:** fail, implement (all 22 cases), pass with `T HistoryTests`.
- [ ] **Step 5:** `git commit -m "feat(mac): port undo history"`

### Task M6: Transport maths and sequencer plan

**Files:** Create `Sources/SynthCore/Transport/{TransportMath,SequencerPlan}.swift`; matching tests — **Reference:** `core/transport.ts`, `core/sequencer-plan.ts` and tests (26 plan cases, including 30 minutes of looping with drift < 1 ns).

**Interfaces — Consumes:** M3. **Produces:** `secondsPerTick`, `ticksToSeconds`, `secondsToTicks`, `songEndTick`, `clickTicks`, `loopTicks`, `barBeat(at:_:)`, `formatBarBeat`; `struct PlanProject: Sendable { tempo, timeSignature, lengthBars, loop, tracks: [PlanTrack] }` with `init(_ project: Project)`; `enum PlanEvent: Equatable, Sendable { case noteOn(time:trackID:noteID:pitch:velocity:), noteOff(time:trackID:noteID:pitch:), click(time:accent:) }`; `struct SequencerPlan { init(fromTick:startTime:countInTicks:tempo:); mutating func advance(horizon:now:project:metronome:) -> [PlanEvent]; func positionAt(_:) -> (tick: Double, countIn: Bool, ended: Bool); var ended, endTime, activeCount }`.

- [ ] **Step 1: Failing test**

```swift
@Test func schedulesFromAnchorAndNeverChases() {
    var p = Project.new(); p.tracks[0].notes = [Note(id: "n", pitch: 60, start: 960, duration: 480, velocity: 100)]
    var plan = SequencerPlan(fromTick: 0, startTime: 0.05, countInTicks: 0, tempo: 120)
    let on = plan.advance(horizon: 1.0, now: 0, project: PlanProject(p), metronome: false)
    #expect(on == [.noteOn(time: 0.55, trackID: p.tracks[0].id, noteID: "n", pitch: 60, velocity: 100)])
    var mid = SequencerPlan(fromTick: 1000, startTime: 0, countInTicks: 0, tempo: 120)
    #expect(mid.advance(horizon: 0.2, now: 0, project: PlanProject(p), metronome: false).isEmpty)
    #expect(clickTicks(TimeSignature(numerator: 6, denominator: 8)) == 1440)
}
```

- [ ] **Steps 2–4:** fail, port line for line (ordered iteration over active notes: use an insertion-ordered collection, as JavaScript `Map` is), pass with `T SequencerPlanTests`.
- [ ] **Step 5:** `git commit -m "feat(mac): port transport maths and sequencer plan"`

### Task M7: Piano roll core

**Files:** Create `Sources/SynthCore/PianoRoll/{Viewport,Snap,Grid,Notes,Overlap,EditOps,Gesture,HitTest,Keys,Input,EditKeys,Describe}.swift`; one test file each — **Reference:** `core/piano-roll/*.ts` and all its tests (~200 cases).

**Interfaces — Consumes:** M3, M4. **Produces:** the TypeScript names in Swift casing with identical signatures: `enum NoteDivision { whole, half, quarter, eighth, sixteenth, thirtySecond }` (distinct from the LFO `Division`), `Viewport`, `Size` (named `GridSize`), `clampViewport`, `zoomAxis`, `fitToNotes`, `revealCell`, `defaultViewport`, `SnapSetting`, `LengthSetting`, `snapOptions`, `gridLines`, `NoteIndex`, `queryNotes`, `noteRect`, `applyEdit`, `diffNotes`, `applyDiff`, `invertDiff`, `addNote`, `deleteNotes`, `transposeNotes`, `nudgeNotes`, `makeClip`, `pasteClip`, `duplicateNotes`, `moveDeltas`, `resizeDelta`, `drawnDuration`, `makeBox`, `hitTest`, `keyRows`, `interpretWheel(WheelInput, GridSize) -> ViewAction?`, `interpretViewKey`, `interpretEditKey(KeyInput, hasSelection:cursorActive:) -> EditAction?`, `describeNote`, `describePosition`. `KeyInput { key: String; command, control, option, shift: Bool }` with web key names (`"ArrowUp"`, `"Delete"`, `"Backspace"`, `"Enter"`, `"Escape"`, letters).

- [ ] **Step 1: Failing test**

```swift
@Test func lastEditWinsOnSamePitchOverlap() {
    let old = Note(id: "a", pitch: 60, start: 0, duration: 960, velocity: 100)
    let new = Note(id: "b", pitch: 60, start: 480, duration: 960, velocity: 100)
    let out = applyEdit([old], NoteEdit(upsert: [new], limit: 30720))
    #expect(out.map(\.duration) == [480, 960])
    #expect(lengthTicks(.init(division: .whole, dotted: true, triplet: false)) == 5760)
    #expect(snapTicks(.init(division: .thirtySecond, triplet: true)) == 80)
}
```

- [ ] **Steps 2–4:** fail, implement, `T PianoRoll` passes.
- [ ] **Step 5:** `git commit -m "feat(mac): port piano roll core"`

### Task M8: Display maths: plots, scope, spectrum, meter, controls, diagrams

**Files:** Create `Sources/SynthCore/Viz/{Biquad,Modulation,Plots,Scope,Spectrum,Meter,Diagrams}.swift`, `Controls/ControlLogic.swift`, `Contracts/VoiceState.swift`; tests — **Reference:** `core/dsp/*.ts`, `core/viz/*.ts`, `ui/components/control-logic.ts` and tests.

**Interfaces — Produces:** `enum FilterType`, `enum LfoShape`, `enum LfoDestination`; `biquadCoefficients(type:cutoff:q:sampleRate:) -> BiquadCoefficients` (RBJ, **linear** q for all four types; shared by DSP and plots), `biquadMagnitude`, `logFrequencies`; `filterEnvCents = 7200`, `lfoScale(_:)` (pitch 200, cutoff 4800, amp 0.5, pulse width 0.45), `lfoValue`, `velocityScale`; `EnvStage`, `EnvPosition`, `VoiceState { id, pitch, velocity, held, amp, filter: EnvPosition, lfoPhase }`; ports of `effectiveCutoffHz`, `envelopeLayout/Points/Dot`, `lfoPoints/Marker`, `scopeTrace`, `binsToColumns`, `spectrumGrid`, `visibleLabels`, `stepMeter` (fall 24 dB/s, hold 1.2 s, floor −60), diagram functions, `dragValue` (180 px sweep, fine 0.1), `keyValue`, `wheelValue`, `knobAngle` (−135° sweep 270°).

- [ ] **Step 1: Failing test**

```swift
@Test func lowPassPeaksAtQ() {
    for q in [1.0, 4.0] { #expect(abs(biquadMagnitude(.lowpass, cutoff: 1000, q: q, freqs: [1000], sampleRate: 48000)[0] - q) < 1e-6) }
    #expect(dragValue(Registry.def(.mixOscA).continuous!, start: 0, dyPx: -180, fine: false) == 1)
}
```

- [ ] **Steps 2–4:** fail, implement, pass. **Step 5:** `git commit -m "feat(mac): port display and control maths"`

### Task M9: Help content parsing and validation

**Files:** Create `Sources/SynthContent/{Markdown,Entry,Glossary,Validate,Readability,IndexList,HelpContent}.swift`; tests `Tests/SynthContentTests/` — **Reference:** `src/content/*.ts` and tests, `scripts/check-content.ts`.

**Interfaces — Consumes:** M2, M3. **Produces:** `indirect enum Inline`, `enum Block`, `parseMarkdown`, `HelpEntry { id, title, kind, related, presets, tryThis: [TryThis], body, blocks }`, `TryThis { title, description, patch: [String: ParamValue], note: Int? }`, `HelpContent.load(from: URL) throws -> HelpContent { entries: [String: HelpEntry]; glossary: [String: GlossaryTerm] }`, `ContentInput.read(_ dir: URL, presets: [Preset]) throws -> ContentInput`, `validateContent(_:) -> Report { errors, warnings }`, `buildIndex() -> [IndexGroup]`.

- [ ] **Step 1: Failing test**

```swift
@Test func theShippedContentPassesTheCheck() throws {
    let report = try validateContent(ContentInput.read(RepoPaths.help, presets: FactoryPresets.load(from: RepoPaths.presets)))
    #expect(report.errors == [])
    let help = try HelpContent.load(from: RepoPaths.help)
    #expect(help.entries.count == 69 && help.glossary.count == 59)
}
```

- [ ] **Steps 2–4:** fail, implement (regexes as Swift `Regex` literals, same rules, headings, keywords and British-spelling list), `T SynthContentTests` passes.
- [ ] **Step 5:** `git commit -m "feat(mac): help content loader and validator"`

## Phase 2: DSP engine

All DSP is processed in quanta of 128 frames, as Web Audio does; `render` accepts any frame count and keeps the remainder. "Smooth(τ)" means a one-pole approach with Web Audio's `setTargetAtTime` time constant τ. Audio tests render offline and assert on samples and spectra, never on wall-clock time.

### Task M10: Real-time foundations, master chain, analyser and test support

**Files:** Create `Sources/SynthDSP/Realtime/{RenderCommand,CommandQueue,EventHeap,Smoother}.swift`, `Engine/SynthRenderer.swift` (skeleton: clock, queues, silent tracks), `Master/{MasterChain,Limiter,AnalyserTap}.swift`, `Sources/SynthCore/Contracts/Metering.swift` (`MeterReading { peak, rms: Float; clipped: Bool }`, `AnalyserSource`), `Sources/SynthTestSupport/{Analysis,Fingerprint,Measure,AllocationTripwire}.swift` (plus a small C target `CAllocationTripwire` that hooks `malloc_logger` on the calling thread); tests
**Reference:** `audio/analysis.ts`, `audio/testing/{fingerprint,measure}.ts`, `audio/master-chain.ts` and tests.

**Interfaces — Produces:**

```swift
public struct RenderCommand: Sendable { public var time: Double; public var epoch: UInt32; public var track: UInt8; public var kind: Kind
  public enum Kind: Sendable { case activateTrack, deactivateTrack, noteOn(pitch: UInt8, velocity: UInt8), noteOff(pitch: UInt8),
    sustain(Bool), allNotesOff, setParam(index: UInt8, value: Double), trackGain(Double), tempo(Double),
    masterVolume(db: Double), click(accent: Bool) } }
public final class CommandQueue: Sendable { public init(capacity: Int = 8192); public func push(_ c: RenderCommand) -> Bool; public func pop() -> RenderCommand? }  // single producer, single consumer
public final class SynthRenderer: @unchecked Sendable {
  public init(sampleRate: Double)
  package init(sampleRate: Double, preMasterOutput: Bool)   // tests only; the app cannot bypass the limiter
  public let live: CommandQueue; public let sequenced: CommandQueue
  public func setSequencerEpoch(_ epoch: UInt32)
  public func render(left: UnsafeMutablePointer<Float>, right: UnsafeMutablePointer<Float>, frameCount: Int)
  public func drain()                       // apply queued commands while the device is stopped
  public var currentTime: Double { get }    // seconds rendered
  public var masterAnalyser: any AnalyserSource { get }
  public func meter() -> MeterReading; public func resetClip()
}
public protocol AnalyserSource: Sendable { var fftSize: Int { get }; var frequencyBinCount: Int { get }; var minDecibels: Float { get }; var maxDecibels: Float { get }
  func timeDomain(into: inout [Float]); func frequencyData(into: inout [Float]) }
```

- Parameter value encoding: numbers as is, choices as option index, flags as 0/1 (`ParamValue.dspValue(for:)` and its inverse live in Core).
- An event with `time <= currentTime` applies at the next quantum start, otherwise at its exact sample offset; equal times keep push order; `sequenced` commands whose epoch is older than the current one are discarded.
- Master chain: input → gain (≤ −60 dB is exactly 0; changes Smooth(5 ms); initial −12 dB) → limiter (threshold −1 dBFS, ratio 20, hard knee, attack 1 ms, release 100 ms, look-ahead 64 frames, constant make-up +0.57 dB to match the web compressor's level) → analyser (2048, smoothing 0.8) → hard clip ±1.
- Analyser maths (Web Audio `AnalyserNode`): last `fftSize` samples, Blackman window (α = 0.16), FFT magnitude ÷ `fftSize`, `X̂ = s·X̂prev + (1−s)·|X|`, `20·log10`; min −100 dB, max −30 dB.
- Meter: peak and RMS of the latest 2048 samples at the analyser; clip latches at peak ≥ 0.999.

- [ ] **Step 1: Failing tests**

```swift
@Test func startsAtMinus12AndNeverExceedsFullScale() {
    let quiet = MasterHarness.sine(amplitude: 0.5, hz: 440, seconds: 0.5)
    #expect(abs(peak(quiet.suffix(4800)) - 0.5 * fromDb(-12 + 0.57)) < 0.002)
    #expect(peak(MasterHarness.sine(amplitude: fromDb(18), hz: 440, seconds: 0.5, volumeDb: 0)) <= 1)
}
@Test func analyserMatchesWebAudioScaling() {
    // bin-centred full-scale sine, smoothing 0 → peak bin = 20·log10(0.42 / 2)
    #expect(abs(AnalyserHarness.peakDb(sineAtBin: 64, smoothing: 0) - (-13.56)) < 0.1)
}
@Test func renderDoesNotAllocate() {
    let h = RenderHarness(); h.warmUp()
    #expect(AllocationTripwire.count { h.render(blocks: 200) } == 0)
}
```

- [ ] **Step 2:** `T SynthDSPTests` → fails. **Step 3:** Implement; queue indices and published values use `Synchronization.Atomic`. **Step 4:** pass, including ported master-chain, analysis, fingerprint and measure cases.
- [ ] **Step 5:** `git commit -m "feat(dsp): render core, master chain, analyser and test support"`

### Task M11: Oscillators

**Files:** Create `Oscillators/{Wavetable,Oscillator,PulseOscillator,Noise,OscSlot}.swift`; tests — **Reference:** `audio/voice/{osc-slot,osc-source,noise}.ts`, `worklets/pulse-osc.worklet.js`, `pulse.audio.test.ts`.

**Interfaces — Produces (internal):** `WavetableBank(sampleRate:)` (shared, built once); `enum OscKind { sine, triangle, sawtooth, square, pulse }`; `struct Oscillator { mutating func next(hz: Float, detuneCents: Float, pulseWidth: Float) -> Float }`; `struct OscSlot { mutating func setKind(_ k: OscKind?, at:); setDetune(_:at:); setPulseWidth(_:at:); mutating func render(into:range:hz:pitchMod:widthMod:) }`.

- Sine, triangle, saw, square: band-limited tables (at least three per octave) from the Web Audio specification series — square `bₙ = (2/nπ)(1−(−1)ⁿ)`, saw `bₙ = (−1)ⁿ⁺¹·2/(nπ)`, triangle `bₙ = 8·sin(nπ/2)/(πn)²` — all scaled by one factor per shape: 1 ÷ peak of the richest table (browser normalisation; the goldens depend on it).
- Pulse: PolyBLEP exactly as the worklet (both edges, width clamped to `[2·dt, 1−2·dt]`, starts at phase 0).
- Noise: one shared 2 s white buffer, looped, random start offset per note.
- Waveform change while sounding: 10 ms linear crossfade; detune and width changes Smooth(10/3 ms); before the first sample, values are set outright.

- [ ] **Step 1: Failing tests**

```swift
@Test func nativeShapesAreNormalisedLikeTheBrowser() {
    let sq = renderOsc(.square, hz: 110, seconds: 0.2), saw = renderOsc(.sawtooth, hz: 110, seconds: 0.2)
    #expect((0.83...0.87).contains(sample(sq, phase: 0.25, hz: 110)))
    #expect((0.40...0.45).contains(sample(saw, phase: 0.25, hz: 110)))
}
@Test func pulseAliasingStaysBelowMinus40dB() { #expect(worstAliasDb(renderOsc(.pulse, hz: 4000, seconds: 1), fundamental: 4000) < -40) }
```

- [ ] **Steps 2–4:** fail, implement, `T OscillatorTests` passes with the ported pulse cases. **Step 5:** `git commit -m "feat(dsp): oscillators, pulse and noise"`

### Task M12: Envelope and voice

**Files:** Create `Voice/{Envelope,Biquad,Voice}.swift`; tests — **Reference:** `audio/voice/{envelope,voice}.ts` and their four test files.

**Interfaces — Consumes:** M8, M11. **Produces:** `struct EnvelopeShape { attack, decay, sustain, release: Double }`; `struct Envelope { mutating func gateOn(at: Double, shape: EnvelopeShape, peak: Double); gateOff(at:); setSustain(at:_:); setShape(_:); forceZero(at:); func value(at:) -> Double; func stage(at:) -> EnvPosition; var endTime: Double? }` (fixed storage of 16 segments, oldest dropped); `Voice` with `trigger(pitch:velocity:at:glide:legato:)`, `release(at:) -> Double`, `retire(at:)`, `steal(at:fade:)`, `setParam`, `render(into:range:mod:)`, `state(at:)`, `isEnded`, `silentAt`. Voices are preallocated and reset, never constructed on the render thread. `ModBuffers { pitch, cutoff, amp, width: [Float] }` is filled by the LFO (M13).

- Envelope: linear attack (≥ 0.5 ms, scaled by remaining distance), exponential decay and release with `τ = time / ln 1000`, release tail 1.5 × release; port `hold()` semantics.
- Chain: oscA, oscB, sub (follows A's tuning plus sub octave), noise → mix gains → filter → amp envelope → tremolo (base 1) → steal gain.
- Filter: one biquad, coefficients updated once per quantum from smoothed cutoff and q and `detune = keyTrack·(pitch−60)·100 + envAmount·7200·filterEnv + LFO cents`; clamp to `[0, Nyquist]`. Type change is immediate.
- Glide: exponential in Hz, `τ = glide / 4.6`. Parameter smoothing Smooth(10/3 ms).

- [ ] **Step 1: Failing tests**

```swift
@Test func envelopeModelValues() {
    var e = Envelope(); e.gateOn(at: 0, shape: .init(attack: 0.1, decay: 0.2, sustain: 0.5, release: 0.4), peak: 1)
    #expect(abs(e.value(at: 0.05) - 0.5) < 1e-9)
    #expect(abs(e.value(at: 0.3) - 0.5005) < 1e-6)
    e.gateOff(at: 1); #expect(abs(e.endTime! - 1.6) < 1e-9)
}
@Test func noClickWhenRetriggeredMidRelease() { #expect(findClicks(VoiceHarness.retriggerMidRelease(), threshold: VoiceHarness.clickThreshold).isEmpty) }
```

- [ ] **Steps 2–4:** fail, implement, all ported envelope and voice cases pass (thresholds from the web tests; timing ±2 ms; a note at 0.2 s equals the note at 0 shifted, for every waveform). **Step 5:** `git commit -m "feat(dsp): analytic envelope and voice"`

### Task M13: Voice allocator and LFO

**Files:** Create `Voice/VoiceAllocator.swift`, `Modulation/{LfoUnit,SampleHold}.swift`; tests — **Reference:** `voice/allocator.ts` and test, `modulation/{lfo,lfo-source}.ts`, `sh-lfo.worklet.js`, `lfo.audio.test.ts`.

**Interfaces — Produces:** `protocol AllocVoice` (the TypeScript interface); `protocol VoicePool { associatedtype Voice: AllocVoice; mutating func acquire(at: Double) -> Int; subscript(Int) -> Voice }`; `struct VoiceAllocator<Pool: VoicePool>` with `setMode`, `setGlide`, `setMaxVoices`, `noteOn`, `noteOff`, `setSustain`, `allNotesOff`, `tick`, `heldCount`. 16 voices per track (8 allocated + 8 fading); when none is free, the oldest fading voice is cut and reused. `struct LfoUnit { start/restart(at:); setShape/Rate/Depth/Destination(_:at:); mutating func render(into: inout ModBuffers, range:); func phase(at:) -> Double }`.

- Poly steals releasing voices first, then oldest, 5 ms fade; panic fade 30 ms; mode change panics.
- LFO: shared free-running unit per track, plus one per voice when retrigger is on (affects new voices only). Shapes exactly as `lfoValue`; sample-and-hold picks a new uniform value each cycle. Shape change 3 ms crossfade; depth and destination Smooth(10/3 ms); tremolo gain `1 + depth·0.5·(lfo−1)`.

- [ ] **Step 1: Failing tests**

```swift
@Test func monoFallsBackToTheHeldNote() {
    var a = FakeAllocator(mode: .mono)
    a.noteOn(60, 100, 0); a.noteOn(64, 100, 1); a.noteOff(64, 2)
    #expect(a.triggeredPitches == [60, 64, 60] && a.heldCount == 1)
}
@Test func fuzzLeavesNothingStuck() {   // seeded random on/off/pedal/mode events, then release everything
    #expect(AllocatorFuzz.stuckVoices(events: 10_000, seed: 1) == 0)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all 23 allocator and 13 LFO cases. **Step 5:** `git commit -m "feat(dsp): voice allocation and modulation"`

### Task M14: Effects and shared reverb

**Files:** Create `Effects/{Distortion,Oversampler4x,StereoDelay,Impulse,PartitionedConvolver,ReverbSend,ReverbHub}.swift`; tests — **Reference:** `audio/effects/*.ts`, `delay.worklet.js`, `effects.audio.test.ts`, `reverb-hub.audio.test.ts`, `impulse.test.ts`.

**Interfaces — Produces:** `DistortionFX`, `StereoDelayFX(sampleRate:, maxSeconds: 5)`, `ReverbSendFX`, `ReverbHubDSP(sampleRate:)` (three convolvers prepared at init, processed only while attached or ringing), each with `set…` methods and `process(left:right:frames:)`; `enum ReverbSize`; `generateImpulse(size:sampleRate:) -> ([Float], [Float])`.

- Distortion: `0.5·fromDb(drive)` → `tanh(3x)/tanh(3)` on input clamped to ±1, 4× oversampled → ×0.7 → low-pass (q 0.7071) → wet; on: wet = mix, dry = 1−mix; off: dry = 1, bit-transparent. Ramps Smooth(5 ms); drive and tone Smooth(10/3 ms).
- Delay: port the worklet sample for sample (fractional read, 50 ms delay-time and 10 ms control smoothing, ping-pong morph, send gate, idle when drained, feedback ≤ 0.9). Time is `delay-time` or the synced division.
- Impulse: port including mulberry32 (seed = base 11/23/37 × 100 + channel) and unit-energy normalisation; compute in `Double`, store `Float`.
- Convolver: uniformly partitioned FFT (partition 128, no added latency), scaled by the Web Audio normalisation: `p = sqrt(Σh² / (channels·length))` clamped to ≥ 0.000125, `scale = 0.00125 / p · 44100 / sampleRate`.
- Reverb send: post track gain; dry unity; send = on ? mix : 0 (Smooth 5 ms); size change crossfades two ports (τ = 50/3 ms); a port detaches 250 ms after off; a convolver stops `rt60·1.1 + 0.5` s after its last port.

- [ ] **Step 1: Failing tests**

```swift
@Test func impulsesMatchTheWeb() throws {
    for (size, n) in [(ReverbSize.short, 23856), (.room, 69024), (.hall, 159360)] {
        let (l, r) = generateImpulse(size: size, sampleRate: 48000)
        #expect(l.count == n); #expect(try ImpulseFixture.load(size).matches(l, r, tolerance: 1e-5))
    }
}
@Test func echoesLandExactlyOnTheGrid() {
    let out = FXHarness.delayImpulse(seconds: 0.1, feedback: 0.4)
    #expect(abs(out[4800] - 1) < 1e-3 && abs(out[9600] - 0.4) < 1e-3)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all effect and hub cases (shared hub vs per-track difference < −60 dB). **Step 5:** `git commit -m "feat(dsp): distortion, delay and shared convolution reverb"`

### Task M15: Track engine, mixing and golden parity

**Files:** Create `Engine/{TrackDSP,ParamRouting,Metronome,Snapshots}.swift`; complete `SynthRenderer`; `Sources/SynthTestSupport/{OfflineRender,Golden}.swift`; tests `EngineTests`, `TrackMixTests`, `GoldenTests`, `PresetTests`
**Reference:** `audio/engine.ts`, `metronome.ts`, `engine.audio.test.ts`, `track-mixer.audio.test.ts`, `presets.audio.test.ts`, `render.audio.test.ts`.

**Interfaces — Produces:** `SynthRenderer.voiceStates(track:) -> [VoiceState]`, `lfoPhase(track:) -> Double` (published once per quantum without locks); `OfflineRender.render(patch:notes: [NoteEvent],seconds:,sampleRate: = 48000,tempo: = 120,master: = false) -> RenderedAudio { left, right, mono }`; `Golden.expect(_ name: String, _ f: Fingerprint) throws` reading `tests/golden/`.

- Eight preallocated `TrackDSP` slots. Per track: voices → bus gain **0.6** → distortion → delay → track gain (Smooth 5 ms) → dry out + reverb send; hub output goes to the master input.
- Routing is a `switch` over `ParamID` with no `default` (a new parameter fails to compile). Velocity clamps to 1–127. A bulk patch change sends voicing parameters first.
- `allNotesOff` also removes that track's queued future events. An epoch change releases (30 ms) every track that played sequenced notes in the old epoch and cancels clicks.
- Click: sine 1568 Hz peak 0.5 (accent) or 1046.5 Hz peak 0.3; 2 ms linear attack, exponential to 0.0001 at 40 ms; straight into the master input.

- [ ] **Step 1: Failing tests**

```swift
@Test(arguments: GoldenScenario.all)   // 16: init-a3, dark-saw-a3, thick-saw-a2, preset-<id> × 13
func soundsLikeTheWeb(_ s: GoldenScenario) throws {
    // Same patch, note, window and master routing as render.audio.test.ts / presets.audio.test.ts.
    try Golden.expect(s.name, s.renderFingerprint())   // default tolerances: 1.5 dB, centroid ±12 %, band 3.5 dB
}
@Test func everyParameterAtEveryExtremeStaysFinite() { #expect(EngineHarness.sweepAllExtremes().allSatisfy(\.isFinite)) }
```

- [ ] **Step 2:** `T GoldenTests` → fails.
- [ ] **Step 3:** Implement. **If a golden fails, fix the DSP, not the golden or the tolerance.** Never write to `tests/golden/`. If a difference is judged correct and unavoidable, stop and report both fingerprints to the owner.
- [ ] **Step 4:** `T SynthDSPTests` → all pass, including the 16 goldens, preset concept tests and the no-allocation test with 8 tracks × 8 voices and all effects.
- [ ] **Step 5:** `git commit -m "feat(dsp): multi-track synth engine with golden parity"`

## Phase 3: Services

Stores reproduce Zustand's synchronous `(state, previous)` subscriptions, which history, persistence and engine binding depend on. Observation drives SwiftUI; explicit subscriptions drive services.

### Task M16: Document stores

**Files:** Create `Sources/SynthStore/{Store,PatchStore,ProjectStore,HistoryStore,PresetStore,PresetStorage,AppStore,TabStore,HelpStore,NotesStore,TryThisStore}.swift`, `Sources/SynthCore/Contracts/{Events,Engine}.swift`, `Sources/SynthStore/Mock/MockEngine.swift`; tests
**Reference:** `src/state/*.ts` of the same names, `core/contracts/{events,engine}.ts`, `core/mock/mock-engine.ts`, and tests.

**Interfaces — Consumes:** M2–M5, M9. **Produces:**

```swift
@MainActor @Observable public final class Store<State> { public private(set) var state: State
  public init(_ s: State); public func set(_ mutate: (inout State) -> Void)
  public func subscribe(_ l: @escaping @MainActor (_ new: State, _ previous: State) -> Void) -> Subscription }
public enum NoteSource { case keyboard, onscreen, sequencer, audition, midi }
public enum TransportPhase { case stopped, countIn, playing, recording }
public enum SynthEvent { case noteOn(pitch: Int, velocity: Int, source: NoteSource, audioTime: Double, trackID: String?),
  noteOff(pitch: Int, source: NoteSource, audioTime: Double, trackID: String?), sustain(down: Bool, source: NoteSource, audioTime: Double),
  panic(audioTime: Double), transport(TransportPhase), patchLoad(trackID: String?) }
@MainActor public final class EventBus { public func on(_ l: @escaping (SynthEvent) -> Void) -> Subscription; public func emit(_ e: SynthEvent) }
@MainActor public protocol SynthEngine: AnyObject {
  func noteOn(_ pitch: Int, velocity: Int, time: Double?); func noteOff(_ pitch: Int, time: Double?)
  func setSustain(_ down: Bool, time: Double?); func allNotesOff()
  func setParam(_ id: ParamID, _ value: ParamValue); func currentPatch() -> Patch; func loadPatch(_ p: Patch)
  func setTempo(_ bpm: Double); func voiceStates() -> [VoiceState]; func lfoPhase() -> Double }
@MainActor public protocol TrackEngine: SynthEngine { func setTrackGain(_ gain: Double); func dispose() }
public protocol PresetStorage: Sendable { func loadAll() async throws -> [Data]; func save(id: String, _ data: Data) async throws; func delete(id: String) async throws }
```

Stores expose the TypeScript state fields and actions under the same names (IDs spelled `selectedTrackID`, `currentID`). `ProjectState` adds `revision: UInt64`, bumped on every project change (stands in for object identity). `FilePresetStorage(directory:)` writes one `<id>.json` per preset atomically; `MemoryPresetStorage` and `BrokenPresetStorage` for tests. `TryThisStore` takes injectable timers; demo note 1.4 s, velocity 100.

- [ ] **Step 1: Failing test**

```swift
@MainActor @Test func soundEditsAreUndoneOnTheirOwnTrack() {
    let app = TestServices()
    app.project.addTrack(); let second = app.project.state.selectedTrackID
    app.patch.setParam(.filterCutoff, .number(500)); app.history.endGesture()
    app.project.selectTrack(app.project.state.project.tracks[0].id)
    app.history.undo()
    #expect(app.project.state.selectedTrackID == second)
    #expect(app.patch.state.patch.params.number(.filterCutoff) == 8000)
}
```

- [ ] **Steps 2–4:** fail, implement, `T SynthStoreTests` passes with all ported store cases (engine binding uses bulk `loadPatch` above 6 changed parameters).
- [ ] **Step 5:** `git commit -m "feat(mac): document, history, preset and help stores"`

### Task M17: Performance stores: transport, piano roll, keyboard, engines

**Files:** Create `Sources/SynthStore/{TransportStore,PianoRollViewStore,PianoRollEditStore,KeyboardPlayer,NoteRouter,TrackEngines,SelectedEngine,GainTrackMixer,AuditionPlayer}.swift`; tests
**Reference:** `state/{transport-store,piano-roll-view,piano-roll-edit}.ts`, `ui/keyboard/keyboard-player.ts`, `app/{note-router,track-engines,selected-engine}.ts`, `audio/track-mixer.ts`, `ui/composer/piano-roll/useAudition.ts` and tests.

**Interfaces — Consumes:** M6, M7, M16. **Produces:**
- `@MainActor public protocol TransportDriver: AnyObject { func start(fromTick: Double, countIn: Bool); func seek(_ tick: Double); func stop(); func positionTicks() -> Double; func onEvent(_ l: @escaping (TransportDriverEvent) -> Void) -> Subscription }` (`enum TransportDriverEvent { playing, ended }`)
- `TransportStore.attach(_ driver:)` plus the TypeScript actions
- `struct KeyStroke { code: String; characters: String?; isRepeat, command, control, option: Bool }`; `struct FocusTraits { isTextEditing, ownsArrows, suppressesShiftSustain: Bool }`; `KeyboardPlayer(bus:app:now:onFirstGesture:)` with `keyDown(_:focus:) -> Bool` (true = consumed), `keyUp(code:)`, `shiftChanged(code:down:focus:)`, `releaseAll()`, `panic()`, `heldPitches`
- `TrackEngines(project:mixer:make: (Patch) -> any TrackEngine)` (synchronous), `SelectedEngine`, `routeNotes(bus:target:)`, `@MainActor public protocol TrackMixer` (the TypeScript methods) and `GainTrackMixer`
- `AuditionPlayer`: 220 ms preview; a new one ends the last

- [ ] **Step 1: Failing tests**

```swift
@MainActor @Test func overlappingManualsMakeOneNote() {
    let h = KeyboardHarness()                        // KeyQ and Comma are both C4
    h.down("KeyQ"); h.down("Comma"); h.up("KeyQ")
    #expect(h.events == [.on(60)])
    h.up("Comma"); #expect(h.events == [.on(60), .off(60)])
}
@MainActor @Test func playingFromTheEndStartsOver() { let t = TransportHarness(); t.store.seek(t.songEnd); t.store.play(); #expect(t.driver.startedFrom == 0) }
```

- [ ] **Steps 2–4:** fail, implement, all cases from the listed test files pass. **Step 5:** `git commit -m "feat(mac): transport, piano roll, keyboard and track engine services"`

### Task M18: Autosave and project files

**Files:** Create `Sources/SynthStore/{ProjectStorage,ProjectPersistence,ProjectFileStore}.swift`; tests — **Reference:** `state/{persistence,project-file-store,storage}.ts` and tests.

**Interfaces — Consumes:** M3, M16. **Produces:** `protocol ProjectStorage: Sendable { func read(_ slot: Slot) async throws -> Data?; func write(_ slot: Slot, _ data: Data) async throws; func writeNow(_ slot: Slot, _ data: Data) throws }` (`Slot { current, backup }`; `FileProjectStorage(directory:)` writes atomically); `ProjectPersistence(project:storage:debounce: = .milliseconds(500), maxWait: = .seconds(5), clock:)` with `restore() async`, `start()`, `flush() async`, `flushSynchronously() throws` (for app termination; no write may land after it with older data), `status`, `notice`; `ProjectFileStore` with `newProject()`, `open(_ data: Data) -> Bool`, `saveData() -> (filename: String, data: Data)`, `rename(_:)`, `hasUnsavedChanges` (revision against baseline).

- [ ] **Step 1: Failing tests** (Review Focus 4)

```swift
@MainActor @Test func quittingRightAfterAnEditKeepsIt() throws {
    let h = PersistenceHarness(); h.persistence.start(); h.project.setTempo(97)
    try h.persistence.flushSynchronously()
    #expect(try h.saved().tempo == 97)
}
@MainActor @Test func aHalfWrittenFileIsBackedUpAndReplaced() async throws {
    let broken = Data(#"{"schemaVersion":1,"na"#.utf8), h = PersistenceHarness(current: broken)
    await h.persistence.restore()
    #expect(h.backup == broken)
    #expect(h.persistence.notice?.hasPrefix("Your saved project could not be read") == true)
    #expect(h.project.state.project.tracks.count == 1)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all persistence and file-store cases. **Step 5:** `git commit -m "feat(mac): autosave, backup and project files"`

### Task M19: Core Audio host and engine adapter

**Files:** Create `Sources/SynthAudio/{CoreAudioOutput,OutputDevice,NullOutput,RendererEngine,AudioSystem}.swift`, `Sources/SynthCore/Contracts/AudioHost.swift`; tests — **Reference:** `audio/host.ts`, `ui/TopBar.tsx` (audio button).

**Interfaces — Consumes:** M15, M16. **Produces:**

```swift
public enum AudioHostState: Sendable { case uninitialised, suspended, running, closed }
@MainActor public protocol AudioHost: AnyObject { var state: AudioHostState { get }; var currentTime: Double { get }; var sampleRate: Double { get }
  func start() async throws; func stop() async; func setMasterVolumeDb(_ db: Double); func meter() -> MeterReading; func resetClip()
  var analyser: any AnalyserSource { get }; func onStateChange(_ l: @escaping (AudioHostState) -> Void) -> Subscription
  func onInterruption(_ l: @escaping () -> Void) -> Subscription }
typealias RenderBlock = @Sendable (UnsafeMutablePointer<Float>, UnsafeMutablePointer<Float>, Int) -> Void
protocol OutputDevice: AnyObject { var sampleRate: Double { get }; var latencySeconds: Double { get }
  func start(render: @escaping RenderBlock) throws; func stop(); var onConfigurationChange: (() -> Void)? { get set } }
```

`AudioSystem(device: any OutputDevice)` owns the renderer, implements `AudioHost` and `makeEngine(patch:) -> RendererEngine` (a `TrackEngine` with a `slot: UInt8`). `CoreAudioOutput`: `AVAudioEngine` + `AVAudioSourceNode` (stereo Float32 at the device rate), I/O buffer 128 frames. `NullOutput` renders on a timer for CI and UI tests.

- Starts silent; the device is not started until `start()`. While stopped, call `drain()` after pushes so settings apply and queues never fill. A failed push triggers a full resync of that track.
- `currentTime` stays monotonic across renderer rebuilds.
- On configuration change or wake: call `onInterruption` listeners (the composition root stops the transport and releases keys), build a new renderer if the rate changed, resync every track (patch, tempo, gain, active) and master volume, restart if it was running. If restart fails the state becomes `suspended` and the audio button offers to start again.

- [ ] **Step 1: Failing test** (Review Focus 1)

```swift
@MainActor @Test func survivesASampleRateChangeWhileNotesAreHeld() async throws {
    let dev = FakeOutput(rate: 48000), sys = AudioSystem(device: dev)
    var p = Patch.initial; p.params[.filterCutoff] = .number(500)
    let e = sys.makeEngine(patch: p); try await sys.start(); e.noteOn(60, velocity: 100, time: nil); dev.render(seconds: 0.1)
    var interrupted = false; let sub = sys.onInterruption { interrupted = true }
    let before = sys.currentTime; dev.changeRate(to: 44100); dev.render(seconds: 0.5)
    #expect(interrupted && sys.state == .running && sys.sampleRate == 44100 && sys.currentTime >= before)
    #expect(e.voiceStates().isEmpty && peak(dev.lastBlock) == 0)
    e.noteOn(60, velocity: 100, time: nil); dev.render(seconds: 0.2); #expect(peak(dev.lastBlock) > 0)
    #expect(e.currentPatch().params.number(.filterCutoff) == 500); _ = sub
}
```

- [ ] **Steps 2–4:** fail, implement, `T SynthAudioTests` passes. Manually: unplug headphones during a held note; connect Bluetooth; sleep and wake.
- [ ] **Step 5:** `git commit -m "feat(mac): Core Audio host with device-change recovery"`

### Task M20: Sequencer driver

**Files:** Create `Sources/SynthAudio/{SequencerDriver,TickTimer,ActivityAssertion}.swift`; tests — **Reference:** `audio/sequencer.ts`, `timer.ts`, `sequencer.audio.test.ts`.

**Interfaces — Consumes:** M6, M17, M19. **Produces:** `protocol TickTimer: Sendable { func start(_ tick: @escaping @Sendable () -> Void); func stop() }` (`DispatchTickTimer`: strict 25 ms on a `userInteractive` queue; `ManualTickTimer`); `@MainActor final class SequencerDriver: TransportDriver` with `init(system:timer:activity:bus:)`, `update(project: PlanProject, slots: [String: UInt8])`, `update(metronome: Bool)`.

- The plan lives on the scheduler queue and reads the latest `Sendable` project snapshot, so a busy main thread cannot delay notes. Lookahead 0.1 s, start lead 0.05 s.
- `stop` and `seek` bump the epoch before anything else. Display events go to the bus on the main actor when heard (device latency subtracted; ignored if ≥ 0.5 s). The sequencer never routes notes through the bus.
- While running, hold `ProcessInfo.beginActivity([.userInitiated, .latencyCritical])`; end it on stop, song end and interruption.

- [ ] **Step 1: Failing tests** (Review Focus 3 and 5)

```swift
@MainActor @Test func nothingQueuedSoundsAfterStop() {
    let h = SequencerHarness.sixteenths(metronome: true); h.play(); h.render(seconds: 0.5)
    h.driver.stop(); h.render(seconds: 0.05)                 // 30 ms release
    #expect(peak(h.render(seconds: 0.5)) == 0)               // includes notes and clicks queued ahead
}
@MainActor @Test(arguments: [Cut.seek, .panic]) func nothingStaleSoundsAfterSeekOrPanic(_ cut: Cut) {
    let h = SequencerHarness.oneNote(at: 960); h.play(); h.render(seconds: 0.45)   // note queued, not yet heard
    h.apply(cut); #expect(peak(h.render(seconds: 0.4)) == 0)          // seek jumps past the note; panic targets its track
}
@MainActor @Test func sixteenBarsStartWithin1ms() { #expect(SequencerHarness.sixteenths(bars: 16).onsetErrors().max()! < 0.001) }
@MainActor @Test func mainThreadStallDoesNotMoveNotes() { #expect(SequencerHarness.realTimer().onsetErrorsWhileBlockingMain(for: .milliseconds(500)).max()! < 0.001) }
@MainActor @Test func holdsAnActivityOnlyWhilePlaying() { let h = SequencerHarness.sixteenths(); h.play(); #expect(h.activity.isHeld); h.driver.stop(); #expect(!h.activity.isHeld) }
```

- [ ] **Steps 2–4:** fail, implement, pass with all ported cases.
- [ ] **Step 5:** `git commit -m "feat(mac): sample-accurate sequencer"`

## Phase 4: User interface

Port layout, labels, tooltips, messages and keyboard behaviour from the named components. Give every control the accessibility identifier equal to its parameter id (or the web's `data-testid`), an accessibility label equal to its web accessible name, and an accessibility value equal to `formatValue`. UI tests assert on the test probe and accessibility, not pixels. Run them with `make mac-uitest`.

### Task M21: Theme and control kit

**Files:** Create `Sources/SynthUI/{AppServices.swift,Theme/{Theme,Motion}.swift,Components/{ControlModels,KnobView,LevelSlider,ToggleControl,SegmentedControl,SelectControl,NumericReadout,ParamControl,SectionBox,HelpButton,WaveIcon,ScrollWheelCatcher}.swift}`; tests `Tests/SynthUITests/{ThemeTests,ControlTests}.swift`
**Reference:** `ui/theme/*`, `ui/components/*` and their tests.

**Interfaces — Consumes:** M2, M8, M16–M18. **Produces:**
- `@MainActor public struct AppServices`: `engine, host, bus, app, patch, project, history, presets, help, tabs, transport, projectFiles, persistence, tryThis, pianoRollEdit, pianoRollView, notes, keyboard, content, startAudio, stopAudio` (protocols and store types only), injected through `.environment(\.services, …)`
- `Theme` with `bg, surface, surface2, border, text, textMuted, accent, accentContrast, accentSoft, focus, danger`; radius 8. Light: `#f3f0ea #fffdf9 #ebe7df #8a8478 #1d1b18 #55504a #0b6e6e #ffffff #cfe8e6 #1a4fd6 #b3261e`. Dark: `#14161a #1e2126 #2a2e35 #8a909b #ecebe8 #a9adb4 #4fd1c5 #0b1f1d #20413f #8fb3ff #ff8a80`. Follows the system appearance.
- `View.helpTarget(_ helpID: String)` (records which help entry a view belongs to, for highlighting and "?"); every control, section, the tempo field and transport apply it
- `ParamControl(id:value:onChange:variant:icons:disabled:)`, `ReadoutModel` (edit / draft / commit / cancel / error, unit-testable)
- Behaviour: vertical drag (⇧ fine), scroll wheel, double-click reset, arrows, Page Up/Down, Home, End, Return edits the value; segmented controls are radio groups with arrow keys; 48 pt knob.

- [ ] **Step 1: Failing tests**

```swift
@Test(arguments: [Theme.light, Theme.dark]) func textPairsMeetAA(_ t: Theme) {
    for (fg, bg) in t.textPairs { #expect(contrastRatio(fg, bg) >= 4.5) }     // pairs as in theme.test.ts
}
@MainActor @Test func anUnreadableValueKeepsTheFieldOpen() {
    let m = ReadoutModel(spec: Registry.def(.filterCutoff).continuous!, value: 8000) { _ in }
    m.begin(); m.draft = "loud"; m.submit()
    #expect(m.isEditing && m.error == "Enter a frequency such as 440, 2.5k or 8 kHz.")
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all readout, component and control-logic cases; add a SwiftUI preview gallery (replaces `#kit`).
- [ ] **Step 5:** `git commit -m "feat(mac): theme and control kit"`

### Task M22: App shell, composition root, menus, presets and test probe

**Files:** Create `App/{CompositionRoot,AppCommands,TestProbe}.swift`, `Sources/SynthUI/Shell/{RootView,TopBar,TabBar,TabBody,PresetMenu,UndoRedoButtons,AudioButton,MasterVolume,TempoField,FilePanels}.swift`, `UITests/{AppDriver,SmokeUITests,TabsUITests,UndoUITests}.swift`
**Reference:** `app/runtime.ts` (**wiring order matters**), `ui/{App,Workspace,TopBar,PresetMenu}.tsx`, `ui/history/*`, `layout.css`; `PresetMenu.test.tsx`, `history-ui.test.tsx`, `tabs.spec.ts`, `undo.spec.ts`.

**Interfaces — Consumes:** M16–M21. **Produces:** `AppDriver` (XCUITest helper: `launch(dataDir:)`, `probe() -> ProbeState`, `relaunch()`); `@MainActor protocol FilePanels { func chooseOpen() async -> URL?; func chooseSave(defaultName: String) async -> URL? }` (UI tests inject paths with `--open-path` / `--save-path`). Launch arguments `--ui-testing --null-audio --data-dir <path>`. The probe is an invisible element `test-probe` (only under `--ui-testing`) whose value is JSON `ProbeState { audio, tab, masterVolumeDb, octave, velocity, project, selectedTrackID, heldPitches, voiceCount, transport: { phase, position, metronome, countIn }, selection, noteCount, pianoRollViewport, help: { open, current }, presetID }`.

- Composition order: restore the project before track engines are built; bind patch ↔ project before the history store exists; then engines, selected engine, note router, transport + sequencer, interruption handler (stop transport, `releaseAll`), audio-off → stop transport.
- Layout: top bar, tab bar, scrolling tab body with the help drawer beside it, pinned footer (output strip right of the keyboard when width ≥ 1240, above it otherwise).
- Audio button: "Start audio" / "Starting…" / "Audio on"; turning off stops the transport, waits 50 ms, then stops the host. Every text field commits as the web one does.
- Menus: File (New ⌘N, Open… ⌘O, Save… ⌘S, Import preset…, Export preset…), Edit (Undo ⌘Z, Redo ⇧⌘Z with the history label; while a text field is focused, ⌘Z goes to the field), Transport, Help. Closing the window quits; `applicationShouldTerminate` calls `flushSynchronously()`; resigning active calls `flush()`.

- [ ] **Step 1: Failing UI test**

```swift
func testSelectedTabIsRememberedAndNothingScrollsAt1280x720() throws {
    let app = AppDriver.launch(windowSize: .init(width: 1280, height: 720))
    app.tab("Effects").click(); app.relaunch()
    XCTAssertEqual(app.probe().tab, "effects")
    XCTAssertTrue(app.element("screen-keyboard").isHittable); XCTAssertTrue(app.element("output-strip").isHittable)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with ported tab, undo and preset-menu cases (including Save as…, Restore, Delete, Import errors).
- [ ] **Step 5:** `git commit -m "feat(mac): app shell, presets, menus and UI test harness"`

### Task M23: Synth panels

**Files:** Create `Sources/SynthUI/Synth/{SynthPanel,Connector,OscillatorsPanel,MixerPanel,FilterPanel,EnvelopePanels,LfoPanel,VoicingPanel,EffectsPanels,PatchBinding}.swift`; `UITests/NumericEntryUITests.swift`
**Reference:** `ui/synth/*`, `SynthPanel.test.tsx`, `numeric-entry.spec.ts`.

**Interfaces — Consumes:** M21, M22. **Produces:** `SynthPanel(tab: TabID?)`; plot placeholders `PlotSlot(.filter | .ampEnvelope | .filterEnvelope | .lfo)` filled by M24.

- Sections and connectors in signal-flow order per tab (`Tabs.all`). Pulse width disabled unless the waveform is pulse; LFO and delay show the division picker instead of rate/time when synced.

- [ ] **Step 1: Failing UI test**

```swift
func testTypingIntoCutoffMovesPatchAndPlaysNoNote() {
    let app = AppDriver.launch(); app.tab("Shape").click(); app.typeValue("filter-cutoff", "2.5k")
    XCTAssertEqual(app.probe().project.tracks[0].patch.params.number(.filterCutoff), 2500)
    XCTAssertEqual(app.probe().heldPitches, [])
}
```

- [ ] **Steps 2–4:** fail, implement, pass; a unit test asserts every patch `ParamID` appears on exactly one tab. **Step 5:** `git commit -m "feat(mac): synth panels"`

### Task M24: Visualisers and plots

**Files:** Create `Sources/SynthUI/Visualisers/{FrameClock,CanvasView,Scope,Spectrum,Meter,FilterPlot,EnvelopePlot,LfoPlot,OutputStrip}.swift`; tests; `UITests/VisualiserUITests.swift`
**Reference:** `ui/visualisers/*`, `visualisers.spec.ts`, `plots.spec.ts`.

**Interfaces — Consumes:** M8, M21, M22. **Produces:** `@MainActor final class FrameClock { func subscribe(_ f: @escaping (Double) -> Void) -> Subscription; var subscriberCount: Int; func takeStats() -> FrameCost }` — one display link, idle with no subscribers or when hidden, `dt` capped at 0.1 s. Each view's drawing is a pure `draw(into: CGContext, size:, theme:, input:)`.

- Scope: triggered on the latest note's period at the patch's master tune. Spectrum: log axis, note and decade labels. Meter: latched CLIP button, red above −3 dB. Filter plot: −36…+24 dB, 160 points, up to 4 voice curves (alpha 0.55 held, 0.25 released). Envelope dots per voice; LFO phase marker.

- [ ] **Step 1: Failing test**

```swift
@MainActor @Test func heldSawIsStationaryOnTheScope() {
    let a = ScopeFixture.saw(hz: 220, frameOffset: 0), b = ScopeFixture.saw(hz: 220, frameOffset: 137)
    #expect(maxPointDistance(Scope.tracePoints(a), Scope.tracePoints(b)) < 0.75)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with ported visualiser cases including draw time under 4 ms per frame for all visualisers. **Step 5:** `git commit -m "feat(mac): scope, spectrum, meter and plots"`

### Task M25: Computer keyboard and on-screen keyboard

**Files:** Create `Sources/SynthUI/Keyboard/{KeyMonitor,FocusTraitsProvider,KeyCapLabels,ScreenKeyboardView,KeyboardZone}.swift`; tests; `UITests/KeyboardUITests.swift`
**Reference:** `ui/keyboard/*`, `keyboard.spec.ts`.

**Interfaces — Consumes:** M4, M17, M22. **Produces:** `KeyMonitor(player:window:)` (local `NSEvent` monitor for `keyDown`, `keyUp`, `flagsChanged`); `protocol FocusTraitsProviding { var focusTraits: FocusTraits { get } }` adopted by focused views; `KeyCapLabels` (`TISCopyCurrentKeyboardLayoutInputSource` + `UCKeyTranslate`, US fallback, refresh on input-source change).

- ⌘, ⌃ or ⌥ combinations never play. "?" never plays. Esc priority: close help drawer → close popover → cancel a piano-roll drag or selection → cancel a text edit → panic.
- Release everything when: ⌘ goes down, the window or app resigns key/active, a menu begins tracking, a sheet or panel opens, the app hides.
- 88 keys (white 24×104, black 15×64), scroll buttons ±240, follows the octave (no animation under Reduce Motion), drag glissando, mouse-down starts audio.

- [ ] **Step 1: Failing tests** (Review Focus 2)

```swift
@MainActor @Test(arguments: Interruption.allCases)   // commandDown, windowResignKey, appResignActive, menuBeginTracking, sheetBegins, appHide
func noStuckNotesWhenTheSystemSwallowsKeyUp(_ i: Interruption) {
    let h = KeyMonitorHarness(); h.down(0x06); h.shift(down: true)
    h.post(i)
    #expect(h.player.heldPitches == [] && h.events.contains(.sustain(false)))
}
```

- [ ] **Steps 2–4:** fail, implement, pass with ported keyboard UI cases. Manually check AZERTY and QWERTZ input sources. **Step 5:** `git commit -m "feat(mac): computer and on-screen keyboards"`

### Task M26: Help drawer, Try this and diagrams

**Files:** Create `Sources/SynthUI/Help/{HelpDrawer,BlockTextView,HelpIndexView,TryThisCards,Highlight,Diagrams/{Harmonics,Adsr,LfoTarget,Beating,Unison,FilterSweep}}.swift`; tests; `UITests/HelpUITests.swift`
**Reference:** `ui/help/*`, `help.spec.ts`.

**Interfaces — Consumes:** M9, M16, M21 (`helpTarget`), M22. **Produces:** `HelpDrawer`, hosted by `RootView`.

- Drawer beside the content, never over it. Back, forward, Index, close; per-entry scroll position; opening focuses the title; opening an entry switches to its tab and outlines its controls; closing returns focus. "?" opens help for the focused control, else the index.
- Rich text in `NSTextView`: `help:` links navigate; `term:` links underlined with a tooltip on hover and a popover on keyboard activation. "Try this" cards follow the "Try this" heading; presets and (for controls) related lists as in the web.
- Reduce Motion: each diagram draws one informative frame.

- [ ] **Step 1: Failing UI test**

```swift
func testQuestionMarkOpensFocusedControlsHelpAndEscClosesIt() {
    let app = AppDriver.launch(); app.tab("Shape").click(); app.focus("filter-cutoff"); app.type("?")
    XCTAssertEqual(app.probe().help.current, "filter-cutoff")
    app.type(.escape); XCTAssertFalse(app.probe().help.open)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all 13 help cases; a unit test renders every diagram named in the content and every control id has a `helpTarget`. **Step 5:** `git commit -m "feat(mac): help drawer, experiments and diagrams"`

### Task M27: Track list and arrangement overview

**Files:** Create `Sources/SynthUI/Composer/{CompositionTab,TrackList,TrackRow,TrackFader,TrackOverview}.swift`; `UITests/TrackUITests.swift`
**Reference:** `ui/composer/tracks/*`, `composer.css`, `TrackList.test.tsx`, `track-list.spec.ts`, `tracks.spec.ts`.

**Interfaces — Consumes:** M4, M16, M21, M22. **Produces:** `CompositionTab` with a `PianoRollSlot` filled by M29; fader spec −60…+6 dB, default 0.

- Rename (40 characters; Return commits, Esc reverts), M, S, move up/down keeping focus, duplicate, delete, "Add track" disabled at 8 with the web's reason text, mini-note overview that also selects. Reordering is by the move buttons, as today.

- [ ] **Step 1: Failing UI test**

```swift
func testEachTrackKeepsItsOwnSoundAndAddStopsAtEight() {
    let app = AppDriver.launch(); app.tab("Composition").click()
    for _ in 1..<8 { app.button("Add track").click() }
    XCTAssertEqual(app.probe().project.tracks.count, 8); XCTAssertFalse(app.button("Add track").isEnabled)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with ported track cases. **Step 5:** `git commit -m "feat(mac): track list and overview"`

### Task M28: Transport controls and project menu

**Files:** Create `Sources/SynthUI/Shell/{TransportControls,TransportShortcuts,ProjectMenu,UnsavedConfirm}.swift`; `App/Info.plist` (modify); `UITests/{TransportUITests,PersistenceUITests}.swift`
**Reference:** `ui/{TransportControls,ProjectMenu}.tsx`, `ProjectMenu.test.tsx`, `transport.spec.ts`, `persistence.spec.ts`.

**Interfaces — Consumes:** M17, M18, M20, M22 (`FilePanels`).

- Play starts audio if needed. Space and Home act only when no button, slider, tab or text field is focused. Position readout refreshes 10 times a second and is not announced.
- Project popover: name, unsaved state, New (confirm when unsaved), Open file…, Save file…, messages, autosave status and dismissible notice. Files default to `<slug>.synthlab.json` and the open panel accepts JSON. A save that fails to write shows an error and leaves the project unsaved.

- [ ] **Step 1: Failing UI test**

```swift
func testSpaceTogglesPlaybackButNotWhileTypingTheProjectName() {
    let app = AppDriver.launch(); app.type(" "); XCTAssertEqual(app.probe().transport.phase, "playing")
    app.type(" "); app.button("Project").click(); app.field("Project name").click(); app.type(" ")
    XCTAssertEqual(app.probe().transport.phase, "stopped")
}
```

- [ ] **Steps 2–4:** fail, implement, pass with ported transport, persistence and project-menu cases. **Step 5:** `git commit -m "feat(mac): transport and project files UI"`

### Task M29: Piano roll view and editing

**Files:** Create `Sources/SynthUI/Composer/PianoRoll/{PianoRollView,PianoRollNSView,PianoRollDrawing,PianoRollInput,EditToolbar,StatusAnnouncer,ViewToolbar}.swift`; tests; `UITests/{PianoRollUITests,PianoRollEditingUITests}.swift`
**Reference:** `ui/composer/piano-roll/*` and tests, `piano-roll.spec.ts`, `piano-roll-editing.spec.ts`.

**Interfaces — Consumes:** M7, M17, M24, M25, M27. **Produces:** `PianoRollDrawing.draw(_ scene: Scene, in: CGContext, size:, theme:) -> FrameStats` (`keyWidth = 56`, `rulerHeight = 24`; piano keys `#f6f3ec` / `#2a2a2e`).

- Flipped `NSView`, redrawn from `FrameClock` only when inputs change. Pointer → tick/pitch → `PianoRollEditStore`; right and other buttons ignored; a drag with no button down, or a lost capture, cancels.
- Scroll: `dx = −scrollingDeltaX`, `dy = −scrollingDeltaY`, `deltaMode` lines when not precise; ⌘/⌃ scroll and pinch zoom time at the pointer, ⌥ zooms pitch, ⇧ scrolls sideways. Scrolling during a drag refreshes the preview.
- Responder actions `copy:`, `cut:`, `paste:`, `selectAll:`, `delete:` and ⌘D map to `EditAction`; the view reports `ownsArrows` and `suppressesShiftSustain`; edit and view keys never reach the keyboard player.
- Piano column auditions with glissando. Status messages are posted as VoiceOver announcements and shown as in the web. Help text is the web's with "Command" for "Control or Command" and "Option" for "Alt". Accessibility label "Piano roll grid for <track>, N notes".

- [ ] **Step 1: Failing tests**

```swift
@MainActor @Test func trackpadScrollDirectionMatchesTheSystem() {
    let h = PianoRollHarness(); let y = h.view.viewport.scrollY
    h.scroll(deltaY: -48, precise: true)             // content moves up → lower pitches
    #expect(h.view.viewport.scrollY == y + 48)
}
```
and, in UI tests:
```swift
func testClickAddsASnappedNoteAndUndoRemovesIt() {
    let app = AppDriver.launch(); app.tab("Composition").click(); app.clickCell(tick: 970, pitch: 60)
    XCTAssertEqual(app.probe().project.tracks[0].notes.map(\.start), [960])
    app.type("z", modifiers: .command); XCTAssertEqual(app.probe().noteCount, 0)
}
```

- [ ] **Steps 2–4:** fail, implement, pass with all piano-roll view (14), editing (26), toolbar and status cases.
- [ ] **Step 5:** `git commit -m "feat(mac): piano roll"`

## Phase 5: Release

### Task M30: Accessibility, layout and appearance audit

**Files:** Create `UITests/{AccessibilityUITests,LayoutUITests}.swift`, `docs/macos-accessibility.md`; fix findings where they occur.

- [ ] **Step 1: Failing test**

```swift
func testEveryScreenPassesTheSystemAudit() throws {
    let app = AppDriver.launch()
    for tab in ["Sound", "Shape", "Modulation", "Effects", "Composition"] { app.tab(tab).click(); try app.xc.performAccessibilityAudit() }
    app.button("Help").click(); try app.xc.performAccessibilityAudit()
}
```

- [ ] **Step 2:** Run; record failures. **Step 3:** Fix them (no blanket ignores). Add layout cases from `tabs.spec.ts` at 1280×720 and 1280×800, with and without the drawer.
- [ ] **Step 4:** Tests pass. Manually, with VoiceOver and Full Keyboard Access: reach and operate every control, edit a note, read a help entry; check light, dark, Increase Contrast and Reduce Motion. Record results in the doc.
- [ ] **Step 5:** `git commit -m "fix(mac): accessibility and layout audit"`

### Task M31: Performance, capacity and latency

**Files:** Create `Sources/SynthBench/main.swift`, `Tests/SynthDSPTests/CapacityTests.swift`; modify `docs/performance.md` (new "macOS" section), `Makefile` (`mac-bench`)
**Reference:** `audio/testing/benchmark.ts`, `bench/main.ts`, PRD §7.4.

**Interfaces — Produces:** `runOfflineBenchmark(tracks:voices:seconds:) -> BenchmarkResult { audioSeconds, renderSeconds, xRealtime, worstQuantumMs }`; `swift run -c release SynthBench [--live 600]` also reporting device overloads and output latency.

- [ ] **Step 1: Failing test** (release configuration)

```swift
@Test func eightByEightWithAllEffectsHasHeadroom() {
    let r = runOfflineBenchmark(tracks: 8, voices: 8, seconds: 10)
    #expect(r.xRealtime >= 4 && r.worstQuantumMs < 2.0)      // a quantum lasts 2.67 ms at 48 kHz
}
```

- [ ] **Steps 2–3:** Run `swift test -c release --filter Capacity`; profile with Instruments (Time Profiler, System Trace) and fix what misses.
- [ ] **Step 4:** On an M1 MacBook Air (owner runs it): 10-minute live 8×8 with no overloads; key-to-sound < 30 ms (loopback recording); 60 fps while playing; memory flat over 30 minutes. Record the table.
- [ ] **Step 5:** `git commit -m "perf(mac): capacity and latency measured"`

### Task M32: Packaging, documentation and parity sign-off

**Files:** Create `macos/scripts/release.sh`, `App/Assets.xcassets/AppIcon.appiconset` (placeholder until the owner supplies art), `docs/macos-parity.md`; modify `README.md`, `CLAUDE.md`, `.github/workflows/ci.yml` (UI tests)

- [ ] **Step 1:** Write `docs/macos-parity.md`: the matrix below with a column for result and evidence, plus every web test file mapped to its Swift counterpart.
- [ ] **Step 2:** Run `make check e2e mac-test mac-uitest`; all green. List any web case with no Swift counterpart; it must be zero apart from `bench.spec.ts` (M31) and `kit.spec.ts` demo-page cases covered by control tests.
- [ ] **Step 3:** `release.sh`: archive, Developer ID sign, `notarytool` submit and staple, produce `SynthLab-<version>.dmg`; version shown in About. Needs the owner's Apple Developer team id and keychain profile; run only with the owner's go-ahead.
- [ ] **Step 4:** `spctl -a -vv SynthLab.app` → "accepted, source=Notarized Developer ID". README gains install, build and **moving from the web app** steps (Project → Save file… and preset Export in the browser; Open and Import in the Mac app). Owner does a side-by-side listening and use pass.
- [ ] **Step 5:** `git commit -m "chore(mac): packaging, docs and parity sign-off"`

## Feature parity matrix

| Existing capability (PRD §) | Tasks |
| --- | --- |
| Oscillators A/B, pulse width, sub, noise, mixer (§3.1) | M2, M11, M12, M23 |
| Multimode filter, key tracking, response plot (§3.2) | M8, M12, M23, M24 |
| Amp and filter envelopes, velocity, moving dots (§3.3) | M12, M23, M24 |
| LFO: shapes, sync, destinations, retrigger, marker (§3.4) | M13, M23, M24 |
| Poly / mono / legato, voices, glide, master tune (§3.5) | M12, M13, M23 |
| Distortion, delay with ping-pong and sync, reverb (§3.6) | M14, M15, M23 |
| Master volume, limiter, scope, spectrum, meter with clip (§3.7) | M10, M22, M24 |
| Factory and user presets: load, edited, restore, save as, delete, import, export (§3.8) | M3, M16, M22, M28 |
| Typed values, drag, wheel, reset, keyboard control (§2) | M2, M21, M23 |
| Tabs, fixed layout, remembered tab, light and dark (§2) | M21, M22, M30 |
| Help buttons, drawer, history, index, glossary, "?" and Esc (§4.1) | M9, M26 |
| "Try this", A/B, undo; animated diagrams; help content and build check (§4.2–4.4) | M9, M16, M26 |
| Computer keyboard: layouts, octave, velocity, sustain, panic, live indicator (§5) | M4, M17, M25 |
| On-screen keyboard, key labels, note readout (§5.3) | M4, M25 |
| Project: tempo, signature, length, loop (§6.1) | M3, M6, M16, M22, M28 |
| Up to 8 tracks with own sound, mixer, reorder, overview (§6.2) | M4, M15, M17, M27 |
| Piano roll: rendering, ghost notes, zoom, editing, overlap rule, clipboard, keyboard-only entry, audition (§6.3) | M7, M17, M29 |
| Undo and redo across sounds and notes (§6.3) | M5, M16, M22 |
| Transport, loop, metronome, count-in, accurate scheduling (§6.4) | M6, M15, M20, M28 |
| Autosave, restore, backup, project files, unsaved prompt (§6.5) | M3, M18, M28 |
| Latency, capacity, smoothness, hearing safety, privacy (§7.4) | M10, M15, M31 |
| Screen-reader labels, announcements, contrast, reduced motion (§7.4) | M21, M26, M29, M30 |

**PRD items the web app does not have yet**, so this plan does not add them: controls for time signature, song length and loop range (§6.1; the model, file format and stores support them, M3 and M16, and today's UI exposes only tempo and loop on/off), and drag-to-reorder tracks (§6.2; today it is the move buttons). Say if either should be added to the Mac app.
