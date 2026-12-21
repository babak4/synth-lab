//! Keyboard zone tests (plan R5.6): the on-screen keys play with the mouse, glissando across keys,
//! release on button up and on leaving the keys, light up held notes, and the zone's controls
//! (note readout, sliders, "All notes off") report what they do.

use egui::Vec2;
use egui::accesskit::Toggled;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::contracts::events::{AppEvent, NoteSource};
use synth_core::contracts::time::Seconds;
use synth_core::params::ParamId;
use synth_ui::keyboard::{KeyboardZoneAction, KeyboardZoneModel, NOTE_READOUT_LABEL, keyboard_zone};

#[derive(Default)]
struct State {
    model: KeyboardZoneModel,
    actions: Vec<KeyboardZoneAction>,
}

fn harness(model: KeyboardZoneModel) -> Harness<'static, State> {
    let mut h = Harness::builder().with_size(Vec2::new(1280.0, 260.0)).build_ui_state(
        |ui, s: &mut State| {
            let actions = keyboard_zone(ui, &s.model);
            s.actions.extend(actions);
        },
        State { model, actions: Vec::new() },
    );
    h.run();
    h.state_mut().actions.clear();
    h
}

#[derive(Debug, PartialEq)]
enum Note {
    On(u8, u8),
    Off(u8),
}

fn notes(h: &mut Harness<'_, State>) -> Vec<Note> {
    std::mem::take(&mut h.state_mut().actions)
        .into_iter()
        .filter_map(|a| match a {
            KeyboardZoneAction::Event(AppEvent::NoteOn { pitch, velocity, source, .. }) => {
                assert_eq!(source, NoteSource::Onscreen);
                Some(Note::On(pitch, velocity))
            }
            KeyboardZoneAction::Event(AppEvent::NoteOff { pitch, source, .. }) => {
                assert_eq!(source, NoteSource::Onscreen);
                Some(Note::Off(pitch))
            }
            _ => None,
        })
        .collect()
}

fn centre(h: &Harness<'_, State>, label: &str) -> egui::Pos2 {
    h.get_by_label(label).rect().center()
}

/// A point low on a white key, below the black keys.
fn white_low(h: &Harness<'_, State>, label: &str) -> egui::Pos2 {
    let r = h.get_by_label(label).rect();
    egui::pos2(r.center().x, r.max.y - 4.0)
}

#[test]
fn every_key_is_a_button_named_by_its_note() {
    let h = harness(KeyboardZoneModel::default());
    for name in ["A0", "C4", "C#4", "C8"] {
        assert_eq!(h.get_by_label(name).accesskit_node().role(), egui::accesskit::Role::Button, "{name}");
    }
    assert!(h.query_by_label("G#0").is_none(), "88 keys, A0 to C8");
}

#[test]
fn a_click_plays_the_key_and_letting_go_releases_it() {
    let mut h = harness(KeyboardZoneModel { velocity: 80, ..KeyboardZoneModel::default() });
    let c4 = white_low(&h, "C4");
    h.hover_at(c4);
    h.drag_at(c4);
    h.run();
    let gesture = h.state().actions.contains(&KeyboardZoneAction::Gesture);
    assert!(gesture, "a click is a user gesture");
    assert_eq!(notes(&mut h), [Note::On(60, 80)]);
    h.drop_at(c4);
    h.run();
    assert_eq!(notes(&mut h), [Note::Off(60)]);
}

#[test]
fn dragging_across_keys_is_a_glissando() {
    let mut h = harness(KeyboardZoneModel { velocity: 96, ..KeyboardZoneModel::default() });
    let (c4, d4, e4) = (white_low(&h, "C4"), white_low(&h, "D4"), white_low(&h, "E4"));
    h.hover_at(c4);
    h.drag_at(c4);
    h.run();
    h.hover_at(d4);
    h.run();
    h.hover_at(e4);
    h.run();
    h.drop_at(e4);
    h.run();
    assert_eq!(
        notes(&mut h),
        [Note::On(60, 96), Note::Off(60), Note::On(62, 96), Note::Off(62), Note::On(64, 96), Note::Off(64)]
    );
}

#[test]
fn a_black_key_wins_over_the_white_below_it() {
    let mut h = harness(KeyboardZoneModel { velocity: 96, ..KeyboardZoneModel::default() });
    let cs4 = centre(&h, "C#4");
    h.hover_at(cs4);
    h.drag_at(cs4);
    h.run();
    assert_eq!(notes(&mut h), [Note::On(61, 96)]);
}

#[test]
fn leaving_the_keys_while_dragging_releases_the_note() {
    let mut h = harness(KeyboardZoneModel { velocity: 96, ..KeyboardZoneModel::default() });
    let c4 = white_low(&h, "C4");
    h.hover_at(c4);
    h.drag_at(c4);
    h.run();
    h.hover_at(egui::pos2(c4.x, c4.y + 80.0)); // below the keys
    h.run();
    assert_eq!(notes(&mut h), [Note::On(60, 96), Note::Off(60)]);
    h.hover_at(c4); // coming back with the button still down does not replay
    h.run();
    h.drop_at(c4);
    h.run();
    assert_eq!(notes(&mut h), []);
}

#[test]
fn held_notes_light_up_and_show_in_the_readout() {
    let h = harness(KeyboardZoneModel { held: vec![60, 64], ..KeyboardZoneModel::default() });
    assert_eq!(h.get_by_label("C4").accesskit_node().toggled(), Some(Toggled::True));
    assert_eq!(h.get_by_label("D4").accesskit_node().toggled(), Some(Toggled::False));
    assert_eq!(h.get_by_label(NOTE_READOUT_LABEL).value().as_deref(), Some("C4 E4"));
    let h = harness(KeyboardZoneModel { last: Some(69), ..KeyboardZoneModel::default() });
    assert_eq!(h.get_by_label(NOTE_READOUT_LABEL).value().as_deref(), Some("A4"));
}

#[test]
fn all_notes_off_is_panic_and_the_sliders_set_the_globals() {
    let mut h = harness(KeyboardZoneModel {
        octave: 0,
        velocity: 96,
        now: Seconds(2.0),
        ..KeyboardZoneModel::default()
    });
    h.get_by_label("All notes off").click();
    h.run();
    assert!(
        h.state().actions.contains(&KeyboardZoneAction::Event(AppEvent::Panic { audio_time: Seconds(2.0) }))
    );
    h.state_mut().actions.clear();
    h.get_by_label("Octave").focus();
    h.run();
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert!(h.state().actions.contains(&KeyboardZoneAction::SetGlobal(ParamId::KbdOctave, 1.0)));
    h.get_by_label("Help: Keyboard");
    h.get_by_label("Click the page to play with your computer keys");
    let h = harness(KeyboardZoneModel { live: true, ..KeyboardZoneModel::default() });
    h.get_by_label("Keyboard live: play with your computer keys");
}
