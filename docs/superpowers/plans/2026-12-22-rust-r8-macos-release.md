# Rust desktop port, Phase R8 (macOS release): implementation plan

Spec: `docs/rust-desktop-port-plan.md` (Phase R8, sections 4.2, 6, 8, and the "As built" notes of R4, R5 and R7, which defer items to R8).

## Global Constraints

- All code is in `desktop/` (plus `.github/workflows/` and docs). Do not change the JS app.
- Do not change `synth-core::contracts` or `synth-core::params`.
- Done means `cd desktop && cargo xtask check` passes (fmt, clippy pedantic with `-D warnings`, workspace tests, content check, `cargo deny`).
- `unsafe_code = "forbid"` everywhere except `synth-audio` and, if Task 4 needs it, one small new crate `synth-macos` (every `unsafe` block carries a `// SAFETY:` comment).
- No allocation, locking, logging or I/O on the audio thread.
- `synth-ui` must not depend on `synth-dsp` or `synth-audio`. macOS-only dependencies go under `[target.'cfg(target_os = "macos")'.dependencies]`; the workspace must still compile on Linux (cfg-gate macOS code, keep a portable fallback).
- External crate versions are pinned in `[workspace.dependencies]`; egui/eframe stay at `=0.38.1`. New licences must pass `desktop/deny.toml`; do not widen it without saying so in the report.
- British spelling in user-facing text. Every control has an accessible name.
- App name "Synth Lab", bundle identifier `com.github.babak4.synth-lab`, binary `synth-lab`, minimum macOS 11.0, project files `*.synthlab.json`.
- Do not play audible sound on this machine, do not change system settings, do not use the signing identities in the keychain (ad-hoc signing `-` only), do not push.
- Screen recording and UI scripting (System Events) are not permitted on this machine: do not try them. Verify the real app by launching it with `SYNTH_LAB_DATA_DIR` set to a scratch directory, reading its log/output, and `ps`; kill only processes you started. Say plainly in the report what was not verified.

## Task 1: Native open and save panels, and the document-edited dot

Deferred from R5.4 and R7.5: project Open / Save / Save as and preset Import / Export use typed paths today.

- On macOS use native panels (`rfd`), attached to the app window. Project panels filter `.synthlab.json` (json), preset panels `.json`; save panels suggest a file name from the project or preset name, ending in `.synthlab.json` or `.json`.
- A panel must not stall the app: the transport feeds the sequencer from the UI thread once per frame, so frames must keep running while a panel is open (use the async API and poll; never block the UI thread). Only one panel at a time.
- `synth-ui` stays headless and platform independent: it asks for a path through a small trait or action that `synth-app` implements. The typed-path fields remain as the fallback where no chooser exists (Linux, tests). Drag and drop of files keeps working.
- Opening a project while there are changes not saved to a file must behave the same as today's open path (keep or add the same confirmation New project uses; check `src/ui/composer/project/ProjectMenu.tsx` for the JS behaviour and follow it).
- Save writes to the current file without a panel; the first Save and Save as show the panel. Cancel does nothing.
- macOS native "document edited" dot in the window close button follows the unsaved state (winit `WindowExtMacOS::set_document_edited` or equivalent). Keep the existing title dot only where the native one is unavailable. If this cannot be done without `unsafe`, put it in the `synth-macos` crate (see Global Constraints).
- Tests: egui_kittest tests with a fake chooser for open, save, save as, cancel, import, export; existing tests still pass.

## Task 2: Native macOS menu bar

Deferred from R4.2. Build the native menu bar in `synth-app` (macOS only, crate `muda`) from the existing `synth_ui::shell::MENUS` table, with the same labels and shortcuts.

- When the native menu is installed, the shell does not draw its in-window menu bar, and no shortcut fires twice. Elsewhere the in-window menu stays as it is.
- Menu clicks and accelerators reach the same code path as `ShellAction::Menu`, and wake the app (request a repaint) when it is idle.
- Quit (menu and Cmd+Q) closes through the window so autosave is flushed. Also make sure that quitting from the Dock or logging out (which calls `terminate:`) does not lose the last edit; check what eframe does on that path and test or explain it.
- Undo/Redo enablement follows `can_undo`/`can_redo`. While a text field is focused, Cmd+Z / Shift+Cmd+Z edit the text, not the project.
- Cmd+X, C, V, A must still work in text fields and in the piano roll with the native menu installed (menu key equivalents are consumed before winit sees them). The Edit menu should offer Cut, Copy, Paste and Select all if they can be made to work through egui; otherwise leave them out and say so.
- The app menu also has the standard Hide, Hide others, Show all and Services items; there is a Window menu with Minimise and Zoom. About shows name and version.
- Toggle full screen works from the menu.
- The mapping from menu item ids to `MenuCommand` and the routing rules (text-field focus, enablement) are plain functions with unit tests. The menu itself cannot be tested headlessly.

## Task 3: App bundle (R8.1)

`cargo xtask bundle` builds `desktop/target/bundle/Synth Lab.app` and `desktop/target/bundle/Synth-Lab-<version>.dmg` using macOS's own tools (`iconutil`, `plutil`, `lipo`, `codesign`, `hdiutil`), with no extra cargo tools to install.

- Universal binary (`aarch64-apple-darwin` + `x86_64-apple-darwin`) by default; `--native` builds the host architecture only. Release profile (add sensible `[profile.release]` settings: LTO, one codegen unit, strip). `MACOSX_DEPLOYMENT_TARGET=11.0`. If a target is not installed, say which `rustup target add` to run (and add `targets` to `rust-toolchain.toml` if that is the cleaner way).
- `Info.plist`: bundle id, name, version from the workspace, minimum macOS 11.0, category music, high resolution, copyright, and a document type for project files. macOS matches document types by the last extension only, so `.synthlab.json` cannot be claimed like a single extension: declare the app as an alternate editor for JSON (never the default handler for all JSON files), or a better scheme you can verify; document what Finder does in the report. Validate with `plutil -lint`.
- Icon: original artwork generated by code in `xtask` (for example a waveform on a rounded square, following Apple's icon grid), written as an `.iconset` and converted with `iconutil`. No third-party images.
- Ad-hoc signature by default so the bundle runs on Apple silicon. The `.dmg` contains the app and an `/Applications` link.
- The plist generation and argument handling are unit tested. Verify the result: `codesign --verify --deep --strict`, `lipo -info`, `hdiutil verify`, and that the bundled binary starts and stays up (launch it, wait, `ps`, kill). `check` must not require macOS.

## Task 4: Open project files from Finder

A double-clicked (or "Open With", or dropped on the Dock icon) `.synthlab.json` file opens in the app, at launch and while it is running. A path given as a command line argument opens too.

- macOS delivers these as an open-documents event, not as arguments. winit 0.30.13 installs its own `NSApplication` delegate, so do not replace it. Check the winit source in `~/.cargo/registry` and pick a mechanism that works both at launch and later (for example `NSAppleEventManager` for `aevt/odoc`, installed from a will-finish-launching observer, or adding `application:openURLs:` to the delegate class). This code lives in the new crate `synth-macos`, with a safe API such as a receiver of paths plus a wake callback.
- Opening goes through the same path as Open/drag-and-drop, including the unsaved-changes confirmation and the error message for an unreadable file. A file opened at launch wins over the restored autosave only through that same confirmation rule.
- Test end to end with the bundle from Task 3: `open -a "<path to Synth Lab.app>" file.synthlab.json` with the app not running and with it running, using a scratch `SYNTH_LAB_DATA_DIR` (`open --env`), and prove the file was loaded from the autosave `project.json` or the log. Do not leave the bundle registered as a handler afterwards (`lsregister -u`).

## Task 5: Signing, notarisation and release CI (R8.2)

- `cargo xtask bundle --sign "<identity>"` signs with hardened runtime and a secure timestamp (entitlements only if actually needed). `--notarise` submits the `.dmg` with `xcrun notarytool submit --wait`, staples it with `xcrun stapler`, and verifies with `spctl`. Credentials come from a keychain profile (`NOTARY_PROFILE`) or from `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD`. Secrets are never printed (also not in an error that echoes the command line). `--notarise` without `--sign` or without credentials fails early with a clear message.
- `.github/workflows/desktop-release.yml` on `macos-latest`: on a `desktop-v*` tag, import the Developer ID certificate from secrets into a temporary keychain, build the universal bundle, sign, notarise, staple and attach the `.dmg` to the run (and to a draft GitHub release). A tag without the secrets fails with a message naming them. `workflow_dispatch` without secrets builds an ad-hoc artifact clearly named unsigned. The temporary keychain is removed in an `always()` step. Use least-privilege `permissions`. Secrets reach scripts through `env`, never interpolated into the script text.
- Document the secrets and the one-time human steps in `desktop/RELEASING.md`.
- Tests: unit tests for the command construction and the early failures. Verify ad-hoc signing with hardened runtime locally (`--sign -`) and that the app still starts. Real signing and notarisation need the owner's Developer ID and are not run here.

## Task 6: Accessibility pass (R8.3)

VoiceOver itself needs a person. Do everything that can be checked automatically and fix what fails.

- An egui_kittest audit that walks the accessibility tree of the whole app (`synth-app` with mock audio) on every tab, with the help drawer and each menu/popup panel open: every interactive node has a non-empty name, the right role and, where it has one, a value; no two controls in the same region have the same name (track rows include the track name); Tab/Shift+Tab reach every control in visual order with no keyboard trap; focus is visible.
- Status text (piano roll status line, autosave notice, errors, audio state) is exposed as a polite live region.
- Contrast tests on the theme tokens in both palettes, per WCAG 2.1: 4.5:1 for text, 3:1 for large text and for the non-text parts that carry state (focus ring, knob arc, toggles, piano roll notes). Fix tokens that fail; if a token is shared with the JS `theme.css` and a test pins them together, keep that test meaningful and document each difference.
- Add `desktop/ACCESSIBILITY.md`: what is checked automatically, and a short VoiceOver script for the person to run.

## Task 7: Performance (R8.4)

The plan asks for an M1 Air: 8×8 voices with all effects, no xruns at a 256-frame buffer, idle CPU near zero, a 30-minute memory soak. This machine is an Apple M3 MacBook Air, so results are recorded as M3; the M1 run stays open.

- The live benchmark gets options to request a buffer size and to be silent (`--buffer 256`, `--mute`: master gain 0, the same DSP work). Muted runs must be truly silent from the first callback. Report the buffer size actually granted. Always use `--mute` here.
- The benchmark can report resident memory over a long run (sampled from outside with `ps` is fine; add a small script under `desktop/scripts/` if useful).
- Measure: offline bench; live muted bench at 256 and 128 frames; idle CPU and memory of the bundled app after 1 minute untouched; CPU while the app plays nothing but has audio on. Find and fix anything that repaints continuously when idle. Start the 30-minute soak (live, muted, 256 frames) in the background and record RSS over time.
- Record everything in `docs/performance.md` under "Desktop". If a target is missed, profile and fix, or report it plainly.

## Task 8: Docs (R8.5)

- `README.md` and `CLAUDE.md`: how to build, test, bundle, sign and release the desktop app; where its data lives; the desktop architecture in a few lines in `CLAUDE.md`.
- `docs/rust-desktop-port-plan.md`: an "As built (R8)" section in the style of the earlier ones, listing what is done, every deviation, and what still needs a person (Developer ID signing and notarisation, VoiceOver, M1 run, on-screen checks of menus, panels and Finder opening, M2/M3 listening).
- Every command in the docs is run or checked against the code.
