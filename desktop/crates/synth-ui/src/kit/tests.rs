//! Widget tests through the accessibility tree (ports `src/ui/components/components.test.tsx` and
//! `NumericReadout.test.tsx`). Widgets are found by role and accessible name, as in
//! testing-library, and driven with simulated pointer and key events.

use egui::{Key, Modifiers, Role, accesskit::Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::params::{ParamId, ParamValue};

use super::{
    HelpButton, Knob, NumericReadout, ParamControl, Segmented, Select, Slider, Toggle, take_help_request,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Knob,
    Slider,
}

#[derive(Debug)]
struct Num {
    param: ParamId,
    kind: Kind,
    value: f64,
    disabled: bool,
    /// Frames in which the widget reported `changed()`.
    changes: usize,
    /// Whether a handler after the widget still saw a Z key press.
    saw_z: bool,
    wants_keyboard: bool,
}

fn numeric(kind: Kind, param: ParamId, value: f64, disabled: bool) -> Harness<'static, Num> {
    let state = Num { param, kind, value, disabled, changes: 0, saw_z: false, wants_keyboard: false };
    let mut harness = Harness::new_ui_state(
        |ui, s: &mut Num| {
            let response = match s.kind {
                Kind::Knob => ui.add(Knob::new(s.param, &mut s.value).disabled(s.disabled)),
                Kind::Slider => ui.add(Slider::new(s.param, &mut s.value).disabled(s.disabled)),
            };
            if response.changed() {
                s.changes += 1;
            }
            s.saw_z |= ui.input(|i| i.key_pressed(Key::Z));
            s.wants_keyboard = ui.ctx().egui_wants_keyboard_input();
        },
        state,
    );
    harness.run();
    harness
}

fn knob(param: ParamId, value: f64) -> Harness<'static, Num> {
    numeric(Kind::Knob, param, value, false)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

// ─── components.test.tsx ─────────────────────────────────────────────────────────────────

#[test]
fn knob_is_a_slider_named_by_the_registry_label_with_formatted_value() {
    let h = knob(ParamId::FilterCutoff, 8000.0);
    let node = h.get_by_role_and_label(Role::Slider, "Cutoff");
    let n = node.accesskit_node();
    assert_eq!(n.value().as_deref(), Some("8.00 kHz"));
    assert_eq!(n.numeric_value(), Some(8000.0));
    assert_eq!(n.min_numeric_value(), Some(20.0));
    assert_eq!(n.max_numeric_value(), Some(20000.0));
}

#[test]
fn knob_responds_to_arrows_end_and_double_click_reset() {
    let mut h = knob(ParamId::MixOscA, 0.5);
    h.get_by_role_and_label(Role::Slider, "Oscillator A level").focus();
    h.run();
    h.key_press(Key::ArrowUp);
    h.run();
    assert!(close(h.state().value, 0.52), "{}", h.state().value);
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowUp);
    h.run();
    assert!(close(h.state().value, 0.525), "fine step: {}", h.state().value);
    h.key_press(Key::End);
    h.run();
    assert_eq!(h.state().value, 1.0);
    // Two clicks 0.1 s apart (the harness clock otherwise stands still).
    h.input_mut().time = Some(10.0);
    h.get_by_role_and_label(Role::Slider, "Oscillator A level").click();
    h.step();
    h.input_mut().time = Some(10.1);
    h.get_by_role_and_label(Role::Slider, "Oscillator A level").click();
    h.run();
    assert_eq!(h.state().value, 0.8, "registry default");
    assert!(h.state().changes >= 4);
}

#[test]
fn knob_does_not_swallow_unrelated_keys() {
    let mut h = knob(ParamId::MixOscA, 0.5);
    h.get_by_role_and_label(Role::Slider, "Oscillator A level").focus();
    h.run();
    h.key_press(Key::Z);
    h.run();
    assert!(h.state().saw_z, "the keyboard player must still see Z");
    assert_eq!(h.state().value, 0.5);
    assert_eq!(h.state().changes, 0);
}

#[test]
fn knob_wheel_and_drag() {
    let mut h = knob(ParamId::MixOscA, 0.5);
    let dial = h.get_by_role_and_label(Role::Slider, "Oscillator A level");
    dial.hover();
    let rect = dial.rect();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    h.run();
    assert!(close(h.state().value, 0.52), "wheel up: {}", h.state().value);

    let c = rect.center();
    h.drag_at(c);
    h.run();
    h.hover_at(c - egui::vec2(0.0, 18.0));
    h.run();
    h.drop_at(c - egui::vec2(0.0, 18.0));
    h.run();
    assert!(close(h.state().value, 0.62), "18 pt up is 10% of travel: {}", h.state().value);
}

#[test]
fn knob_help_button_requests_its_help_id() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    h.get_by_role_and_label(Role::Button, "Help: Cutoff").click();
    h.run();
    assert_eq!(take_help_request(&h.ctx), Some("filter-cutoff"));
    assert_eq!(take_help_request(&h.ctx), None);
}

#[test]
fn slider_is_labelled_with_a_formatted_value() {
    let mut h = numeric(Kind::Slider, ParamId::AmpEnvAttack, 0.005, false);
    let node = h.get_by_role_and_label(Role::Slider, "Amp attack");
    assert_eq!(node.accesskit_node().value().as_deref(), Some("5.00 ms"));
    node.focus();
    h.run();
    h.key_press(Key::End);
    h.run();
    assert_eq!(h.state().value, 5.0);
}

#[test]
fn toggle_is_a_switch_that_reports_its_state() {
    let mut h = Harness::new_ui_state(|ui, v: &mut bool| _ = ui.add(Toggle::new(ParamId::LfoSync, v)), false);
    h.run();
    let sw = h.get_by_role_and_label(Role::Switch, "LFO tempo sync");
    assert_eq!(sw.accesskit_node().toggled(), Some(Toggled::False));
    sw.click();
    h.run();
    assert!(*h.state());
    assert_eq!(
        h.get_by_role_and_label(Role::Switch, "LFO tempo sync").accesskit_node().toggled(),
        Some(Toggled::True)
    );
}

fn segmented(value: &'static str) -> Harness<'static, &'static str> {
    let mut h = Harness::new_ui_state(
        |ui, v: &mut &'static str| _ = ui.add(Segmented::new(ParamId::OscAWaveform, v)),
        value,
    );
    h.run();
    h
}

#[test]
fn segmented_is_a_radio_group_with_arrow_navigation() {
    let mut h = segmented("sawtooth");
    let _ = h.get_by_role_and_label(Role::RadioGroup, "Waveform A");
    let saw = h.get_by_role_and_label(Role::RadioButton, "Sawtooth");
    assert_eq!(saw.accesskit_node().toggled(), Some(Toggled::True));
    assert_eq!(
        h.get_by_role_and_label(Role::RadioButton, "Sine").accesskit_node().toggled(),
        Some(Toggled::False)
    );
    saw.focus();
    h.run();
    h.key_press(Key::ArrowRight);
    h.run();
    assert_eq!(*h.state(), "square");
    assert!(h.get_by_role_and_label(Role::RadioButton, "Square").is_focused(), "focus follows the selection");

    let mut h = segmented("sawtooth");
    h.get_by_role_and_label(Role::RadioButton, "Sawtooth").focus();
    h.run();
    h.key_press(Key::ArrowLeft);
    h.run();
    assert_eq!(*h.state(), "triangle");
    h.key_press(Key::End);
    h.run();
    assert_eq!(*h.state(), "pulse");

    let mut h = segmented("sawtooth");
    h.get_by_role_and_label(Role::RadioButton, "Sine").click();
    h.run();
    assert_eq!(*h.state(), "sine");
}

#[test]
fn select_lists_the_registry_options() {
    let mut h = Harness::new_ui_state(
        |ui, v: &mut &'static str| _ = ui.add(Select::new(ParamId::LfoDestination, v)),
        "cutoff",
    );
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Destination").click();
    h.run();
    for label in ["Pitch", "Cutoff", "Amp", "Pulse width"] {
        let _ = h.get_by_label(label);
    }
    h.get_by_label("Pitch").click();
    h.run();
    assert_eq!(*h.state(), "pitch");
}

#[test]
fn help_button_alone_records_its_id() {
    let mut h = Harness::new_ui(|ui| _ = ui.add(HelpButton::new("filter", "Filter")));
    h.run();
    h.get_by_role_and_label(Role::Button, "Help: Filter").click();
    h.run();
    assert_eq!(take_help_request(&h.ctx), Some("filter"));
}

// ─── NumericReadout.test.tsx ─────────────────────────────────────────────────────────────

const CUTOFF_FIELD: &str = "Cutoff value";

fn open_cutoff(h: &mut Harness<'static, Num>) {
    h.get_by_label_contains("Edit Cutoff value").click();
    h.run();
}

fn field_text(h: &Harness<'static, Num>, name: &str) -> String {
    h.get_by_role_and_label(Role::TextInput, name).value().unwrap_or_default()
}

/// Replaces the field's text: select all, then type.
fn retype(h: &mut Harness<'static, Num>, name: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, name).focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_by_role_and_label(Role::TextInput, name).type_text(text);
    h.run();
}

#[test]
fn readout_is_a_button_that_says_it_can_be_edited() {
    let h = knob(ParamId::FilterCutoff, 8000.0);
    let _ = h.get_by_role_and_label(Role::Button, "Edit Cutoff value. Currently 8.00 kHz");
}

#[test]
fn enter_on_the_focused_knob_opens_the_editor() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    h.get_by_role_and_label(Role::Slider, "Cutoff").focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).is_focused());
}

#[test]
fn enter_on_a_focused_slider_opens_its_editor() {
    let mut h = numeric(Kind::Slider, ParamId::MixOscA, 0.8, false);
    h.get_by_role_and_label(Role::Slider, "Oscillator A level").focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    let _ = h.get_by_role_and_label(Role::TextInput, "Oscillator A level value");
}

#[test]
fn enter_does_nothing_on_a_disabled_knob() {
    let mut h = numeric(Kind::Knob, ParamId::OscAPulseWidth, 0.5, true);
    h.get_by_role_and_label(Role::Slider, "Pulse width A").focus();
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn click_opens_a_focused_field_with_the_whole_value_selected() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    assert_eq!(field_text(&h, CUTOFF_FIELD), "8.00 kHz");
    assert!(h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).is_focused());
    // Typing replaces the selection, so the whole value was selected.
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("2.5k");
    h.run();
    assert_eq!(field_text(&h, CUTOFF_FIELD), "2.5k");
}

#[test]
fn enter_commits_units_closes_and_returns_focus() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("2.5k");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(close(h.state().value, 2500.0));
    assert_eq!(h.state().changes, 1);
    assert!(h.query_by_role(Role::TextInput).is_none());
    assert!(h.get_by_label_contains("Edit Cutoff value").is_focused());
}

#[test]
fn escape_cancels_without_changing_anything() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("99");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().value, 8000.0);
    assert_eq!(h.state().changes, 0);
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn clicking_away_commits_a_readable_value() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("440");
    h.run();
    h.get_by_role_and_label(Role::Button, "Help: Cutoff").click();
    h.run();
    assert_eq!(h.state().value, 440.0);
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn an_unreadable_value_keeps_the_field_open_with_a_message() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("loud");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().value, 8000.0);
    let field = h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD);
    assert!(field.accesskit_node().data().invalid().is_some());
    let alert = h.get_by_role(Role::Alert).value().unwrap_or_default();
    assert!(alert.contains("frequency"), "{alert}");
    // Typing again clears the message.
    retype(&mut h, CUTOFF_FIELD, "1k");
    assert!(h.query_by_role(Role::Alert).is_none());
    h.key_press(Key::Enter);
    h.run();
    assert!(close(h.state().value, 1000.0));
}

#[test]
fn clicking_away_from_an_unreadable_value_drops_it() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("loud");
    h.run();
    h.get_by_role_and_label(Role::Button, "Help: Cutoff").click();
    h.run();
    assert_eq!(h.state().value, 8000.0);
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn out_of_range_values_are_clamped_like_dragging() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD).type_text("90k");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().value, 20000.0);
}

#[test]
fn committing_the_same_value_reports_no_change() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().changes, 0);
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn keystrokes_in_the_field_belong_to_the_field() {
    let mut h = knob(ParamId::FilterCutoff, 8000.0);
    open_cutoff(&mut h);
    assert!(h.state().wants_keyboard, "egui tells the keyboard player to keep out");
}

#[test]
fn a_disabled_control_cannot_be_edited() {
    let mut h = numeric(Kind::Knob, ParamId::OscAPulseWidth, 0.5, true);
    let button = h.get_by_label_contains("Edit Pulse width A value");
    assert!(button.accesskit_node().is_disabled());
    button.click();
    h.run();
    assert!(h.query_by_role(Role::TextInput).is_none());
}

#[test]
fn works_for_time_percent_and_db_controls() {
    let mut h = knob(ParamId::AmpEnvAttack, 0.005);
    h.get_by_label_contains("Edit Amp attack value").click();
    h.run();
    h.get_by_role(Role::TextInput).type_text("300 ms");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!((h.state().value - 0.3).abs() < 1e-9);

    let mut h = knob(ParamId::MasterVolume, -12.0);
    h.get_by_label_contains("Edit Master volume value").click();
    h.run();
    h.get_by_role(Role::TextInput).type_text("-6");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().value, -6.0);
}

#[test]
fn readout_on_a_slider_edits_the_same_way() {
    let mut h = numeric(Kind::Slider, ParamId::MixOscA, 0.8, false);
    h.get_by_label_contains("Edit Oscillator A level value").click();
    h.run();
    h.get_by_role(Role::TextInput).type_text("35");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!((h.state().value - 0.35).abs() < 1e-9);
}

#[test]
fn standalone_readout_opens_with_edit() {
    let id = egui::Id::unique("test-readout");
    let mut h = Harness::new_ui_state(
        move |ui, v: &mut f64| _ = ui.add(NumericReadout::new(ParamId::FilterCutoff, v).id(id)),
        8000.0,
    );
    h.run();
    NumericReadout::edit(&h.ctx, id);
    h.run();
    let _ = h.get_by_role_and_label(Role::TextInput, CUTOFF_FIELD);
}

// ─── ParamControl and the missing-name check ─────────────────────────────────────────────

#[test]
fn every_registry_parameter_gets_a_named_control() {
    let values: Vec<(ParamId, ParamValue)> =
        ParamId::ALL.iter().map(|&id| (id, id.def().default_value())).collect();
    let mut h = Harness::builder().with_size(egui::vec2(2400.0, 2400.0)).build_ui_state(
        |ui, values: &mut Vec<(ParamId, ParamValue)>| {
            ui.horizontal_wrapped(|ui| {
                for (id, value) in values.iter_mut() {
                    ui.push_id(id.id(), |ui| _ = ui.add(ParamControl::new(*id, value)));
                }
            });
        },
        values,
    );
    h.run();
    assert_eq!(h.unnamed_widgets(), Vec::<String>::new());
    for &id in ParamId::ALL {
        let def = id.def();
        let found = h.query_all_by_label(def.label).count();
        assert!(found >= 1, "{id}: no control named {:?}", def.label);
    }
    // Every node that takes input has a name, a role and (for value controls) a value.
    for node in h.root().children_recursive() {
        let n = node.accesskit_node();
        if egui::accessibility::is_input(n.role()) && !n.is_hidden() {
            assert!(n.label().is_some_and(|l| !l.is_empty()), "{:?} without a name", n.role());
        }
        if n.role() == Role::Slider {
            assert!(n.value().is_some() && n.numeric_value().is_some(), "{:?} without a value", n.label());
        }
    }
}

#[test]
fn param_control_edits_a_param_value() {
    let mut h = Harness::new_ui_state(
        |ui, v: &mut ParamValue| _ = ui.add(ParamControl::new(ParamId::LfoSync, v)),
        ParamValue::Bool(false),
    );
    h.run();
    h.get_by_role_and_label(Role::Switch, "LFO tempo sync").click();
    h.run();
    assert_eq!(*h.state(), ParamValue::Bool(true));

    let mut h = Harness::new_ui_state(
        |ui, v: &mut ParamValue| _ = ui.add(ParamControl::new(ParamId::FilterCutoff, v)),
        ParamValue::Number(8000.0),
    );
    h.run();
    h.get_by_role_and_label(Role::Slider, "Cutoff").focus();
    h.run();
    h.key_press(Key::End);
    h.run();
    assert_eq!(*h.state(), ParamValue::Number(20000.0));
}
