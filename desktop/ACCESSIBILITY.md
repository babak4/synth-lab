# Accessibility

What the desktop app is checked for, and the part only a person can check.

## Checked automatically

`cargo xtask check` runs these with everything else. No audio device is opened.

### The accessibility tree and the keyboard

`crates/synth-app/src/app/accessibility.rs` runs the whole app under `egui_kittest` and walks the
accessibility tree on every tab, with each in-window menu, the preset list and its dialogs, the
project panel, its questions and dialogs, the help drawer (beside the tab and over it) and the
choice lists open, at the default and the smallest window size. In each state:

- every control has a name, a role that says what it is and, where it has one, a value;
- every control can be reached from the keyboard (the exceptions are under "Left out on purpose");
- no two controls in one region share a name (track rows are named groups, "Track row 2: Bass"),
  except links of one name that lead to one place, which is checked on every help entry;
- Tab reaches every control, comes round again without a trap, and Shift+Tab is its reverse;
- Tab follows the reading order: menus, top bar, tabs, tab body, help drawer, keyboard and output;
- the focused control has a ring of the focus colour, on screen (the app scrolls to it).

Layout is checked at 1280×800 and 1280×720: with an edit, and with a saved preset of your own, the
top bar stays one row and no tab scrolls (the piano roll runs some 14 px past, as it did before the
accessibility work). At 1280 wide it also stays one row with a project notice, a preset message and
an audio error showing as well. A long message is cut short, in full on hover and to a screen
reader, and pushes nothing off the window at its normal or smallest width. Other combinations, and
narrower windows, may wrap the top bar.

Status text is in polite live regions: the piano roll status line, the autosave status and notice,
preset and project messages, audio errors, a value that could not be read, and the audio state.

### Contrast (WCAG 2.1, both palettes)

- Text is at least 4.5:1 on every fill it is drawn on, including muted and "weak" text.
- The focus ring, knob arc and pointer, toggle lamps, selected segments, level meter, piano roll
  note edges and on-screen keys are at least 3:1.

The tests are in `synth-ui`: `theme.rs`, and `composer/piano_roll/draw.rs` for the notes.

No token differs from the JS app's `theme.css`, so the test that pins them together is unchanged.
The desktop app differs from the JS app in how it uses them:

| Part | Desktop |
| --- | --- |
| Toggle lamp when off | a hollow ring in `text-muted` (lit and unlit fills were 1.7:1 apart) |
| Piano roll notes | edged in `text-muted` (from 4 px), selected ones in `text`, twice as wide |
| Weak text | `text-muted`, not egui's faded text colour |
| On-screen keys | fixed colours in `theme::piano_keys`: a held key is teal `#0f8b8b` |

### Left out on purpose

- The on-screen piano keys are not Tab stops: 88 of them would bury everything else, and the
  computer keyboard plays the notes. A screen reader can press them.
- The options of a segmented control and the tabs share one Tab stop each; the arrow keys reach
  the rest.
- Piano roll notes under 4 px wide or high have no edge, which would hide their colour and
  velocity. Zoom in to see them edged.
- egui's scroll bars have no accessible name and are not Tab stops; everything in a scroll area is
  reached with Tab, which scrolls to it.
- "Notes playing" and "Keyboard live" are not live regions: they would talk over the playing.
- Ghost notes (other tracks, drawn faintly behind the piano roll), disabled controls and decorative
  borders and grid lines are not held to a contrast ratio.
- Track colours are the user's data. The selected track is also marked by a ring in `text`.

## To check with VoiceOver

The tests read the tree the app builds; they do not hear it. Before a release, a person should run
this on a Mac with the built app (`cargo xtask bundle`). It takes the usual VoiceOver keys: VO is
Control+Option, and Command+F5 turns VoiceOver on and off.

1. **Start.** Open Synth Lab, turn VoiceOver on. Expect the window title, the project name followed by
   "Synth Lab".
2. **Menus.** VO+M, then the arrows: Synth Lab, File, Edit, View, Window and Help are read, with
   their shortcuts.
3. **Tab order.** Press Tab from the start: the audio button, project, preset controls, transport,
   master volume, Help drawer, the tabs, the tab's controls, then the keyboard. Each is read with
   its name and what it is. Nothing is read as just "button" or "group".
4. **A knob.** On the Sound tab, Tab to "Cutoff". Expect "Cutoff, slider" and its value in Hz. The
   up and down arrows change it, and the new value is read.
5. **A wrong value.** Press Enter on the knob, type `lots`, press Enter. Expect the error to be read.
6. **A toggle and a choice.** On Effects, Space on "Delay on": on and off are read. Open a list
   with Space and pick an item with the arrows and Return.
7. **Audio.** Press "Audio on" and again: "Audio is off", "Audio is on" are read by themselves.
8. **Keyboard.** VO to the on-screen keyboard and press VO+Space on "C4": one short note sounds.
9. **Composition.** Press "Add track". In each row the group ("Track row 2: ...") and each control are
   read with the track's name. Focus the piano roll grid and press Enter for a cursor, the arrows
   to move it, Enter to add a note: each step is read without moving VoiceOver.
10. **Autosave.** Change "Tempo (BPM)" and wait: "Saving…" and then "Saved" are read by themselves.
11. **Help.** Focus a control and press `?`: the drawer opens on its entry. VO through the headings,
    links and experiments, then press Esc: focus returns to the control.
12. **Panels.** Open Project, then Save as…; the panel that comes up is macOS's own. Cancel it.
13. **Focus.** At every step the focus ring is visible, in light and in dark appearance.

Note what was silent, read twice, read with the wrong name or out of order.
