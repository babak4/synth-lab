//! Keyboard player tests, ported from `src/ui/keyboard/keyboard-player.test.ts`. Each test feeds
//! raw egui input through a `Context`, with the player run before and after the widgets as the app
//! runs it.

use egui::{Context, Event, Id, Key, Modifiers, RawInput, Ui};
use synth_core::contracts::events::{AppEvent, NoteSource};
use synth_core::contracts::time::Seconds;
use synth_core::params::ParamId;
use synth_state::AppStore;

use super::KeyboardPlayer;
use crate::kit::Slider;

#[derive(Debug, Clone, PartialEq)]
enum Logged {
    On(u8, u8),
    Off(u8),
    Sustain(bool),
    Panic,
}

/// What the test draws between the two player passes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Scene {
    Empty,
    TextField,
    Slider,
    Button,
}

struct Rig {
    ctx: Context,
    player: KeyboardPlayer,
    app: AppStore,
    log: Vec<Logged>,
    modifiers: Modifiers,
    focused: bool,
    scene: Scene,
    /// Events left in the input after both passes, as a widget drawn later would see them.
    leftover: Vec<Event>,
}

const TEXT_ID: &str = "test-text";
const BUTTON_ID: &str = "test-button";

impl Rig {
    fn new() -> Self {
        let mut rig = Rig {
            ctx: Context::default(),
            player: KeyboardPlayer::new(),
            app: AppStore::new(),
            log: Vec::new(),
            modifiers: Modifiers::NONE,
            focused: true,
            scene: Scene::Empty,
            leftover: Vec::new(),
        };
        rig.frame(Vec::new());
        rig
    }

    fn frame(&mut self, events: Vec<Event>) {
        let raw = RawInput { events, focused: self.focused, ..RawInput::default() };
        let Rig { ctx, player, app, log, scene, leftover, .. } = self;
        let scene = *scene;
        let mut emitted = Vec::new();
        let out = ctx.run_ui(raw, |ui| {
            emitted.extend(player.handle(ui.ctx(), app, Seconds(1.5)));
            draw(ui, scene);
            emitted.extend(player.handle_unclaimed(ui.ctx(), app, Seconds(1.5)));
            *leftover = ui.input(|i| i.events.clone());
        });
        discard(out);
        for e in emitted {
            log.push(match e {
                AppEvent::NoteOn { pitch, velocity, source, audio_time, .. } => {
                    assert_eq!(source, NoteSource::Keyboard);
                    assert_eq!(audio_time, Seconds(1.5), "stamped with the audio clock");
                    Logged::On(pitch, velocity)
                }
                AppEvent::NoteOff { pitch, source, .. } => {
                    assert_eq!(source, NoteSource::Keyboard);
                    Logged::Off(pitch)
                }
                AppEvent::Sustain { down, .. } => Logged::Sustain(down),
                AppEvent::Panic { .. } => Logged::Panic,
                other => panic!("unexpected {other:?}"),
            });
        }
    }

    /// Shows `scene` and gives its widget focus.
    fn show(&mut self, scene: Scene) {
        self.scene = scene;
        self.frame(Vec::new());
        let id = match scene {
            Scene::Empty => None,
            Scene::TextField => Some(Id::unique(TEXT_ID)),
            Scene::Button => Some(Id::unique(BUTTON_ID)),
            Scene::Slider => self.ctx.data(|d| d.get_temp::<Id>(Id::unique("slider-id"))),
        };
        if let Some(id) = id {
            self.ctx.memory_mut(|m| m.request_focus(id));
        }
        for _ in 0..3 {
            self.frame(Vec::new());
        }
    }

    fn key(&mut self, key: Key, physical: Key, pressed: bool, repeat: bool) {
        let modifiers = self.modifiers;
        self.frame(vec![Event::Key { key, physical_key: Some(physical), pressed, repeat, modifiers }]);
    }

    /// Shift (and the other modifiers) reach egui as a modifier change, not as keys.
    fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
    }

    fn press(&mut self, key: Key) {
        self.key(key, key, true, false);
    }

    fn release(&mut self, key: Key) {
        self.key(key, key, false, false);
    }

    fn ons(&self) -> usize {
        self.log.iter().filter(|l| matches!(l, Logged::On(..))).count()
    }

    fn offs(&self) -> Vec<u8> {
        self.log.iter().filter_map(|l| if let Logged::Off(p) = l { Some(*p) } else { None }).collect()
    }

    fn key_left(&self, key: Key) -> bool {
        self.leftover.iter().any(|e| matches!(e, Event::Key { key: k, .. } if *k == key))
    }
}

/// Nothing paints in these tests; drop the frame's texture updates as a renderer would apply them.
fn discard(mut out: egui::FullOutput) {
    out.textures_delta.clear();
}

fn draw(ui: &mut Ui, scene: Scene) {
    match scene {
        Scene::Empty => {}
        Scene::TextField => {
            let mut text = String::new();
            ui.add(egui::TextEdit::singleline(&mut text).id(Id::unique(TEXT_ID)));
        }
        Scene::Slider => {
            let mut v = 1000.0;
            let r = ui.add(Slider::new(ParamId::FilterCutoff, &mut v));
            ui.data_mut(|d| d.insert_temp(Id::unique("slider-id"), r.id));
        }
        Scene::Button => {
            let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(20.0, 20.0));
            ui.interact(rect, Id::unique(BUTTON_ID), egui::Sense::click());
        }
    }
}

// playing notes

#[test]
fn a_key_down_is_a_note_on_at_the_keys_pitch_and_the_keyboard_velocity() {
    let mut r = Rig::new();
    r.press(Key::Q);
    r.release(Key::Q);
    assert_eq!(r.log, [Logged::On(60, 96), Logged::Off(60)]);
}

#[test]
fn ignores_auto_repeat() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.key(Key::Z, Key::Z, true, true);
    r.key(Key::Z, Key::Z, true, true);
    r.press(Key::Z);
    assert_eq!(r.ons(), 1);
}

#[test]
fn plays_chords_and_releases_each_key_independently() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.press(Key::C);
    r.press(Key::B);
    r.release(Key::C);
    assert_eq!(r.player.held_pitches(), [48, 55]);
    assert_eq!(r.log.last(), Some(&Logged::Off(52)));
}

#[test]
fn consumes_note_keys_and_leaves_other_keys_alone() {
    let mut r = Rig::new();
    r.press(Key::Slash);
    assert!(!r.key_left(Key::Slash), "a note key is consumed");
    r.press(Key::A);
    assert!(r.key_left(Key::A), "a key that is not a note is left for others");
    r.press(Key::Space);
    r.press(Key::Tab);
    assert_eq!(r.ons(), 1);
}

#[test]
fn does_not_play_with_ctrl_cmd_or_alt_held() {
    let mut r = Rig::new();
    for m in [Modifiers::CTRL, Modifiers::MAC_CMD, Modifiers::ALT, Modifiers::COMMAND] {
        r.frame(vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: m,
        }]);
    }
    assert!(r.log.is_empty(), "{:?}", r.log);
}

#[test]
fn flags_the_first_gesture_once() {
    let mut r = Rig::new();
    r.press(Key::ArrowLeft);
    assert!(!r.player.take_first_gesture());
    r.press(Key::Z);
    r.release(Key::Z);
    r.press(Key::X);
    assert!(r.player.take_first_gesture());
    assert!(!r.player.take_first_gesture());
}

#[test]
fn maps_by_physical_key_whatever_character_it_types() {
    let mut r = Rig::new();
    // AZERTY: the QWERTY "Q" position types "a"; QWERTZ: the "Z" position types "y".
    r.key(Key::A, Key::Q, true, false);
    r.key(Key::Y, Key::Z, true, false);
    assert_eq!(r.log, [Logged::On(60, 96), Logged::On(48, 96)]);
    r.key(Key::A, Key::Q, false, false);
    assert_eq!(r.offs(), [60]);
}

#[test]
fn overlapping_manuals_sound_a_pitch_once_until_both_keys_are_up() {
    let mut r = Rig::new();
    r.press(Key::Comma);
    r.press(Key::Q);
    assert_eq!(r.ons(), 1);
    r.release(Key::Comma);
    assert_eq!(r.offs(), Vec::<u8>::new());
    r.release(Key::Q);
    assert_eq!(r.offs(), [60]);
}

// octave and velocity

#[test]
fn left_and_right_shift_the_octave_clamped() {
    let mut r = Rig::new();
    r.press(Key::ArrowRight);
    assert_eq!(r.app.kbd_octave(), 1);
    r.press(Key::Z);
    assert_eq!(r.log.last(), Some(&Logged::On(60, 96)));
    for _ in 0..10 {
        r.press(Key::ArrowRight);
    }
    assert_eq!(r.app.kbd_octave(), 2);
    for _ in 0..10 {
        r.press(Key::ArrowLeft);
    }
    assert_eq!(r.app.kbd_octave(), -3);
}

#[test]
fn a_note_released_after_the_octave_changed_ends_the_pitch_it_started() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.press(Key::ArrowRight);
    r.press(Key::ArrowRight);
    r.release(Key::Z);
    assert_eq!(r.log, [Logged::On(48, 96), Logged::Off(48)]);
}

#[test]
fn up_and_down_step_velocity_by_16() {
    let mut r = Rig::new();
    r.press(Key::ArrowUp);
    assert_eq!(r.app.kbd_velocity(), 112);
    r.press(Key::ArrowDown);
    r.press(Key::ArrowDown);
    assert_eq!(r.app.kbd_velocity(), 80);
    for _ in 0..20 {
        r.press(Key::ArrowDown);
    }
    assert_eq!(r.app.kbd_velocity(), 1);
    r.press(Key::Z);
    assert_eq!(r.log.last(), Some(&Logged::On(48, 1)));
}

#[test]
fn arrow_keys_are_left_to_a_focused_slider_but_letters_still_play() {
    let mut r = Rig::new();
    r.show(Scene::Slider);
    r.press(Key::ArrowRight);
    r.press(Key::ArrowUp);
    assert_eq!(r.app.kbd_octave(), 0);
    assert_eq!(r.app.kbd_velocity(), 96);
    r.press(Key::Z);
    assert_eq!(r.ons(), 1);
}

#[test]
fn arrows_on_a_focused_button_still_change_the_octave() {
    let mut r = Rig::new();
    r.show(Scene::Button);
    r.press(Key::ArrowRight);
    assert_eq!(r.app.kbd_octave(), 1);
}

// sustain and panic

#[test]
fn shift_is_a_sustain_pedal() {
    let mut r = Rig::new();
    r.set_modifiers(Modifiers::SHIFT);
    r.press(Key::Z); // Shift held still plays
    assert_eq!(r.log, [Logged::Sustain(true), Logged::On(48, 96)]);
    assert!(r.player.sustain());
    r.set_modifiers(Modifiers::NONE);
    assert_eq!(r.log.last(), Some(&Logged::Sustain(false)));
}

#[test]
fn esc_is_panic_and_the_player_forgets_what_was_held() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.press(Key::C);
    r.press(Key::Escape);
    assert_eq!(r.log.last(), Some(&Logged::Panic));
    assert_eq!(r.player.held_pitches(), Vec::<u8>::new());
    r.release(Key::Z);
    assert!(r.offs().is_empty(), "late key-ups must not produce stray note-offs");
    r.key(Key::Escape, Key::Escape, true, true);
    assert_eq!(r.log.iter().filter(|l| **l == Logged::Panic).count(), 1, "a repeated Esc is ignored");
}

#[test]
fn esc_claimed_by_a_widget_is_not_panic() {
    let mut r = Rig::new();
    let out = r.ctx.run_ui(
        RawInput {
            events: vec![Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..RawInput::default()
        },
        |ui| {
            r.log.extend(
                r.player.handle(ui.ctx(), &mut r.app, Seconds(0.0)).into_iter().map(|_| Logged::Panic),
            );
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)); // e.g. the help drawer closing
            r.log.extend(
                r.player
                    .handle_unclaimed(ui.ctx(), &mut r.app, Seconds(0.0))
                    .into_iter()
                    .map(|_| Logged::Panic),
            );
        },
    );
    discard(out);
    assert!(r.log.is_empty(), "{:?}", r.log);
}

// the "?" key

#[test]
fn question_mark_never_plays_a_note() {
    let mut r = Rig::new();
    r.set_modifiers(Modifiers::SHIFT);
    r.key(Key::Questionmark, Key::Slash, true, false); // US: Shift + /
    r.key(Key::Questionmark, Key::Comma, true, false); // AZERTY: Shift + ,
    assert_eq!(r.ons(), 0);
    assert!(r.key_left(Key::Questionmark), "left for help");
    r.key(Key::Questionmark, Key::Slash, false, false);
    assert_eq!(r.offs(), Vec::<u8>::new());
}

#[test]
fn a_plain_slash_still_plays() {
    let mut r = Rig::new();
    r.press(Key::Slash);
    assert_eq!(r.log.last(), Some(&Logged::On(64, 96)));
}

// typing fields and focus

#[test]
fn does_not_play_while_typing_in_a_text_field() {
    let mut r = Rig::new();
    r.show(Scene::TextField);
    assert!(r.ctx.text_edit_focused());
    r.press(Key::Z);
    r.press(Key::ArrowRight);
    r.set_modifiers(Modifiers::SHIFT);
    assert!(r.log.is_empty(), "{:?}", r.log);
    assert_eq!(r.app.kbd_octave(), 0);
}

#[test]
fn esc_in_a_text_field_cancels_the_edit_not_the_sound() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.show(Scene::TextField);
    r.press(Key::Escape);
    assert!(!r.log.contains(&Logged::Panic));
}

#[test]
fn a_key_pressed_on_the_page_and_released_in_a_text_field_still_ends_its_note() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.show(Scene::TextField);
    r.release(Key::Z);
    assert_eq!(r.log, [Logged::On(48, 96), Logged::Off(48)]);
}

#[test]
fn releases_every_note_and_the_pedal_when_the_window_loses_focus() {
    let mut r = Rig::new();
    r.press(Key::Z);
    r.press(Key::C);
    r.set_modifiers(Modifiers::SHIFT);
    r.focused = false;
    r.frame(vec![Event::WindowFocused(false)]);
    let mut offs = r.offs();
    offs.sort_unstable();
    assert_eq!(offs, [48, 52]);
    assert_eq!(r.log.last(), Some(&Logged::Sustain(false)));
    assert_eq!(r.player.held_pitches(), Vec::<u8>::new());
}

#[test]
fn the_live_flag_follows_window_focus_and_text_fields() {
    let mut r = Rig::new();
    assert!(r.app.keyboard_live());
    r.show(Scene::TextField);
    assert!(!r.app.keyboard_live());
    r.show(Scene::Empty); // the text field is gone, and its focus with it
    assert!(r.app.keyboard_live());
    r.focused = false;
    r.frame(vec![Event::WindowFocused(false)]);
    assert!(!r.app.keyboard_live());
}
