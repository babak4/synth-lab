//! Laptop keyboard to note events (plan R5.5; ports `src/ui/keyboard/keyboard-player.ts`, PRD §5).
//!
//! The player returns [`AppEvent`]s; the app puts them on the bus and the note router decides
//! which engine plays them. Pitches are decided at key-down and remembered per physical key, so a
//! key-up always releases exactly what its key-down started, even if the octave changed or focus
//! moved in between.
//!
//! It runs twice a frame:
//!
//! - [`KeyboardPlayer::handle`] **before** the widgets are drawn: note keys (consumed, so no
//!   widget also acts on them), Shift sustain, window focus and the "keyboard live" flag.
//! - [`KeyboardPlayer::handle_unclaimed`] **after** the widgets: the arrow keys (octave and
//!   velocity) and Esc (panic), but only those no widget took. That is how arrow owners are left
//!   alone: knobs, sliders, segmented controls and selects remove the arrows they use from the
//!   input while they have focus (`kit::take_keys`), and so does the shell's tab bar, so whatever
//!   arrows are still there belong to the player. It is the egui form of the DOM's
//!   `defaultPrevented` and `[data-arrow-owner]` checks, and needs no marker on the widgets.

use std::collections::{BTreeMap, HashMap};

use egui::{Context, Event, Key, Modifiers};
use synth_core::contracts::events::{AppEvent, NoteSource};
use synth_core::contracts::time::Seconds;
use synth_core::keyboard::{Step, clamp_octave, pitch_for_code, step_velocity};
use synth_core::params::ParamId;
use synth_state::AppStore;

/// The DOM `KeyboardEvent.code` of an egui key, for the keys the player maps. egui names keys by
/// the character on a US keyboard, so a physical key reads as its US cap.
pub fn code_of(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::A => "KeyA",
        Key::B => "KeyB",
        Key::C => "KeyC",
        Key::D => "KeyD",
        Key::E => "KeyE",
        Key::F => "KeyF",
        Key::G => "KeyG",
        Key::H => "KeyH",
        Key::I => "KeyI",
        Key::J => "KeyJ",
        Key::K => "KeyK",
        Key::L => "KeyL",
        Key::M => "KeyM",
        Key::N => "KeyN",
        Key::O => "KeyO",
        Key::P => "KeyP",
        Key::Q => "KeyQ",
        Key::R => "KeyR",
        Key::S => "KeyS",
        Key::T => "KeyT",
        Key::U => "KeyU",
        Key::V => "KeyV",
        Key::W => "KeyW",
        Key::X => "KeyX",
        Key::Y => "KeyY",
        Key::Z => "KeyZ",
        Key::Num0 => "Digit0",
        Key::Num1 => "Digit1",
        Key::Num2 => "Digit2",
        Key::Num3 => "Digit3",
        Key::Num4 => "Digit4",
        Key::Num5 => "Digit5",
        Key::Num6 => "Digit6",
        Key::Num7 => "Digit7",
        Key::Num8 => "Digit8",
        Key::Num9 => "Digit9",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        Key::Semicolon => "Semicolon",
        Key::OpenBracket => "BracketLeft",
        Key::CloseBracket => "BracketRight",
        Key::Equals => "Equal",
        Key::Minus => "Minus",
        Key::Quote => "Quote",
        _ => return None,
    })
}

/// Ctrl, Cmd or Alt: an OS or app shortcut, never a note.
fn is_shortcut(m: Modifiers) -> bool {
    m.ctrl || m.alt || m.mac_cmd || m.command
}

const ARROWS: [Key; 4] = [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown];

/// True where typing should type: a focused text field (including a readout being edited).
fn typing(ctx: &Context) -> bool {
    ctx.text_edit_focused()
}

/// Plays notes from the laptop keyboard. The app owns one and calls [`handle`](Self::handle) and
/// [`handle_unclaimed`](Self::handle_unclaimed) every frame.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent flags, each tracking one input across frames")]
pub struct KeyboardPlayer {
    /// Physical key (code) to the pitch it started.
    down: HashMap<&'static str, u8>,
    /// How many keys hold each pitch (the manuals overlap, so two keys can make one note).
    holders: BTreeMap<u8, u32>,
    /// Shift was down at the end of the last frame.
    shift_was_down: bool,
    /// The sustain pedal came from Shift (so Shift-up lifts it).
    shift_sustain: bool,
    sustain: bool,
    gestured: bool,
    first_gesture: bool,
    window_focused: Option<bool>,
    /// A text field had focus, or a popup was open, at the end of the last frame. egui drops a
    /// text field's focus on Esc before the app runs, so the Esc that cancels an edit must be
    /// checked against the frame before.
    esc_blocked: bool,
}

impl KeyboardPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The pitches the laptop keyboard is holding, lowest first.
    pub fn held_pitches(&self) -> Vec<u8> {
        self.holders.keys().copied().collect()
    }

    /// Whether Shift is holding the sustain pedal.
    pub fn sustain(&self) -> bool {
        self.sustain
    }

    /// True once, after the first note key press: a key press is a user gesture, and the app uses
    /// it to start audio.
    pub fn take_first_gesture(&mut self) -> bool {
        std::mem::take(&mut self.first_gesture)
    }

    /// Run before the widgets: note keys, Shift sustain, window focus and the live flag. Note keys
    /// it handles are removed from the frame's input. Key-ups are never gated: whatever a key
    /// started, its release finishes, even inside a text field.
    pub fn handle(&mut self, ctx: &Context, app: &mut AppStore, now: Seconds) -> Vec<AppEvent> {
        let mut out = Vec::new();
        let typing = typing(ctx);
        let (events, modifiers, focused) = ctx.input(|i| (i.events.clone(), i.modifiers, i.focused));
        let mut consumed = vec![false; events.len()];
        let mut lost_focus = self.window_focused == Some(true) && !focused;

        for (event, consumed) in events.iter().zip(&mut consumed) {
            match *event {
                Event::WindowFocused(false) => lost_focus = true,
                Event::Key { key, physical_key, pressed, repeat, modifiers } => {
                    let Some(code) = code_of(physical_key.unwrap_or(key)) else { continue };
                    if !pressed {
                        if let Some(pitch) = self.down.remove(code) {
                            *consumed = true;
                            self.release(pitch, now, &mut out);
                        }
                        continue;
                    }
                    // "?" asks for help on the focused control; it must never play a note.
                    if typing || is_shortcut(modifiers) || key == Key::Questionmark {
                        continue;
                    }
                    let Some(pitch) = pitch_for_code(code, app.kbd_octave()) else { continue };
                    *consumed = true;
                    if repeat || self.down.contains_key(code) {
                        continue; // a held key is one note
                    }
                    if !self.gestured {
                        self.gestured = true;
                        self.first_gesture = true;
                    }
                    self.down.insert(code, pitch);
                    let n = self.holders.entry(pitch).or_insert(0);
                    *n += 1;
                    if *n == 1 {
                        out.push(AppEvent::NoteOn {
                            pitch,
                            velocity: app.kbd_velocity(),
                            source: NoteSource::Keyboard,
                            audio_time: now,
                            track_id: None,
                        });
                    }
                }
                _ => {}
            }
        }

        if lost_focus {
            out.extend(self.release_all(now));
        }

        // Shift is a modifier in egui, not a key, so sustain follows the modifier state: held
        // while either Shift is down.
        if modifiers.shift && !self.shift_was_down && !typing && !is_shortcut(modifiers) {
            self.shift_sustain = true;
            self.set_sustain(true, now, &mut out);
        } else if !modifiers.shift && self.shift_sustain {
            self.shift_sustain = false;
            self.set_sustain(false, now, &mut out);
        }
        self.shift_was_down = modifiers.shift;

        self.window_focused = Some(focused && !lost_focus);
        app.set_keyboard_live(focused && !lost_focus && !typing);

        if consumed.contains(&true) {
            ctx.input_mut(|i| {
                let mut n = 0;
                i.events.retain(|_| {
                    let keep = !consumed.get(n).copied().unwrap_or(false);
                    n += 1;
                    keep
                });
            });
        }
        out
    }

    /// Run after the widgets: the arrow keys and Esc that no widget took. ← → shift the octave,
    /// ↑ ↓ step the velocity, Esc is panic. Nothing happens while a text field has focus or a
    /// popup is open (Esc closes those instead).
    pub fn handle_unclaimed(&mut self, ctx: &Context, app: &mut AppStore, now: Seconds) -> Vec<AppEvent> {
        let mut out = Vec::new();
        let blocked_now = typing(ctx) || egui::Popup::is_any_open(ctx);
        let blocked = blocked_now || self.esc_blocked;
        self.esc_blocked = blocked_now;
        if blocked {
            return out;
        }
        let taken = ctx.input_mut(|i| {
            let mut taken = Vec::new();
            i.events.retain(|e| match *e {
                Event::Key { key, pressed: true, repeat, modifiers, .. }
                    if !is_shortcut(modifiers) && (key == Key::Escape || ARROWS.contains(&key)) =>
                {
                    taken.push((key, repeat));
                    false
                }
                _ => true,
            });
            taken
        });
        for (key, repeat) in taken {
            match key {
                Key::Escape if !repeat => out.extend(self.panic(now)),
                Key::ArrowLeft | Key::ArrowRight => {
                    let d = if key == Key::ArrowLeft { -1.0 } else { 1.0 };
                    let octave = clamp_octave(f64::from(app.kbd_octave()) + d);
                    app.set_global(ParamId::KbdOctave, f64::from(octave));
                }
                Key::ArrowUp | Key::ArrowDown => {
                    let dir = if key == Key::ArrowUp { Step::Up } else { Step::Down };
                    app.set_global(
                        ParamId::KbdVelocity,
                        f64::from(step_velocity(f64::from(app.kbd_velocity()), dir)),
                    );
                }
                _ => {}
            }
        }
        out
    }

    /// Releases everything this player holds (window blur, quitting). Notes end naturally.
    pub fn release_all(&mut self, now: Seconds) -> Vec<AppEvent> {
        let mut out: Vec<AppEvent> = std::mem::take(&mut self.holders)
            .into_keys()
            .map(|pitch| AppEvent::NoteOff {
                pitch,
                source: NoteSource::Keyboard,
                audio_time: now,
                track_id: None,
            })
            .collect();
        self.down.clear();
        self.shift_sustain = false;
        self.set_sustain(false, now, &mut out);
        out
    }

    /// Esc: stop every sound immediately, including ringing releases, and forget what was held.
    pub fn panic(&mut self, now: Seconds) -> Vec<AppEvent> {
        self.down.clear();
        self.holders.clear();
        self.shift_sustain = false;
        self.sustain = false;
        vec![AppEvent::Panic { audio_time: now }]
    }

    fn release(&mut self, pitch: u8, now: Seconds, out: &mut Vec<AppEvent>) {
        let Some(n) = self.holders.get_mut(&pitch) else { return };
        *n -= 1;
        if *n == 0 {
            self.holders.remove(&pitch);
            out.push(AppEvent::NoteOff {
                pitch,
                source: NoteSource::Keyboard,
                audio_time: now,
                track_id: None,
            });
        }
    }

    fn set_sustain(&mut self, down: bool, now: Seconds, out: &mut Vec<AppEvent>) {
        if down != self.sustain {
            self.sustain = down;
            out.push(AppEvent::Sustain { down, source: NoteSource::Keyboard, audio_time: now });
        }
    }
}
