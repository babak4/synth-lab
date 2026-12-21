//! Transport controls (plan R7.2; ports `src/ui/TransportControls.tsx` and `transport.css`): return
//! to start, play/stop, loop, metronome, count-in, tempo and the bar.beat position readout.
//!
//! [`transport_bar`] draws the controls from a [`TransportModel`] and returns [`TransportAction`]s;
//! [`unclaimed_keys`] adds Space (play/stop) and Home (return to start) when no widget wanted them.
//! Neither touches a store; [`TransportAction::apply`] maps each action to its one store call.

use egui::{Context, Event, Key, Modifiers, RichText, Role, Ui, WidgetInfo};
use synth_core::contracts::{TimeSignature, TransportState};
use synth_core::transport::format_bar_beat;
use synth_state::{ProjectStore, TransportStore};

use super::tracks::{Icon, commit_field, icon_button};
use crate::theme;

/// What the transport bar shows. Read it from the stores once per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransportModel {
    pub state: TransportState,
    /// `TransportStore::position()`, in song ticks.
    pub position_ticks: f64,
    pub time_signature: TimeSignature,
    /// Project tempo in BPM.
    pub tempo: f64,
    /// The project's loop switch (`loop_region.enabled`).
    pub loop_on: bool,
    pub metronome: bool,
    pub count_in: bool,
}

impl TransportModel {
    pub fn from_stores(transport: &TransportStore, project: &ProjectStore) -> Self {
        let p = project.project();
        TransportModel {
            state: transport.state(),
            position_ticks: transport.position(),
            time_signature: p.time_signature,
            tempo: p.tempo,
            loop_on: p.loop_region.enabled,
            metronome: transport.metronome(),
            count_in: transport.count_in(),
        }
    }

    pub fn running(&self) -> bool {
        self.state != TransportState::Stopped
    }
}

/// What the user asked of the transport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportAction {
    /// `TransportStore::toggle(project)`: play if stopped, stop if running. Start audio first if
    /// it is off (the click or key press is the user gesture).
    Toggle,
    /// `TransportStore::return_to_start()`.
    ReturnToStart,
    /// `TransportStore::set_loop(&mut project_store, on)`.
    SetLoop(bool),
    /// `TransportStore::set_metronome(on)`.
    SetMetronome(bool),
    /// `TransportStore::set_count_in(on)`.
    SetCountIn(bool),
    /// `ProjectStore::set_tempo(bpm)` (it rounds and clamps).
    SetTempo(f64),
}

impl TransportAction {
    /// Applies the action to the stores (the one call it is named after).
    pub fn apply(self, transport: &mut TransportStore, project: &mut ProjectStore) {
        match self {
            TransportAction::Toggle => transport.toggle(project.project()),
            TransportAction::ReturnToStart => transport.return_to_start(),
            TransportAction::SetLoop(on) => transport.set_loop(project, on),
            TransportAction::SetMetronome(on) => transport.set_metronome(on),
            TransportAction::SetCountIn(on) => transport.set_count_in(on),
            TransportAction::SetTempo(bpm) => project.set_tempo(bpm),
        }
    }
}

/// The accessible name of the position readout.
pub const POSITION_LABEL: &str = "Position (bar.beat)";
pub const TEMPO_LABEL: &str = "Tempo (BPM)";

/// The transport group. Returns the actions of this frame.
pub fn transport_bar(ui: &mut Ui, model: &TransportModel) -> Vec<TransportAction> {
    let mut actions = Vec::new();
    let p = theme::palette(ui.ctx());
    let group = ui.horizontal(|ui| {
        if icon_button(ui, Icon::Home, true, None, "Return to start", "Return to start (Home)") {
            actions.push(TransportAction::ReturnToStart);
        }
        let running = model.running();
        let (icon, name, tip) =
            if running { (Icon::Stop, "Stop", "Stop (Space)") } else { (Icon::Play, "Play", "Play (Space)") };
        if icon_button(ui, icon, true, None, name, tip) {
            actions.push(TransportAction::Toggle);
        }
        let tip = if model.loop_on { "Loop on" } else { "Loop off" };
        if icon_button(ui, Icon::Loop, true, Some(model.loop_on), "Loop", tip) {
            actions.push(TransportAction::SetLoop(!model.loop_on));
        }
        let tip = if model.metronome { "Metronome on" } else { "Metronome off" };
        if icon_button(ui, Icon::Metronome, true, Some(model.metronome), "Metronome", tip) {
            actions.push(TransportAction::SetMetronome(!model.metronome));
        }
        let tip = if model.count_in { "One-bar count-in on" } else { "One-bar count-in off" };
        if super::tracks::toggle_button(ui, RichText::new("1 2 3 4").small(), model.count_in, "Count-in", tip)
        {
            actions.push(TransportAction::SetCountIn(!model.count_in));
        }

        ui.add_space(theme::space::M);
        let shown = format!("{}", model.tempo.round());
        let id = ui.make_persistent_id("synth-ui::transport::tempo");
        if let Some(typed) = commit_field(ui, id, &shown, TEMPO_LABEL, 40.0, 6)
            && typed.trim() != shown
            && let Ok(bpm) = typed.trim().parse::<f64>()
            && bpm.is_finite()
        {
            actions.push(TransportAction::SetTempo(bpm));
        }
        ui.label(RichText::new("BPM").small().color(p.text_muted));

        ui.add_space(theme::space::M);
        // A timer is not a live region, so screen readers do not announce every beat.
        let text = format_bar_beat(model.position_ticks, model.time_signature);
        let readout = ui.label(RichText::new(&text).monospace().size(16.0));
        ui.ctx().accesskit_node_builder(readout.id, |b| {
            b.set_role(Role::Timer);
            b.set_label(POSITION_LABEL);
            b.set_value(text.clone());
        });
    });
    group.response.widget_info(|| WidgetInfo::labeled(Role::Group, true, "Transport"));
    actions
}

/// Space (play/stop) and Home (return to start) that no widget took. Call after every widget has
/// been drawn. Nothing happens while a text field has focus; Space also leaves alone a focused
/// control (a focused button presses on Space). Repeats and modified keys are ignored. The keys
/// used are removed from the input so nothing later sees them.
pub fn unclaimed_keys(ctx: &Context) -> Vec<TransportAction> {
    if ctx.egui_wants_keyboard_input() {
        return Vec::new();
    }
    let focused = ctx.memory(|m| m.focused().is_some());
    let mut actions = Vec::new();
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            let Event::Key { key, pressed: true, repeat: false, modifiers, .. } = e else { return true };
            if *modifiers != Modifiers::NONE && *modifiers != Modifiers::SHIFT {
                return true;
            }
            match key {
                Key::Space if !focused => actions.push(TransportAction::Toggle),
                Key::Home => actions.push(TransportAction::ReturnToStart),
                _ => return true,
            }
            false
        });
    });
    actions
}

#[cfg(test)]
mod tests {
    use egui::accesskit::Toggled;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use synth_core::contracts::{PPQ, Project};

    use super::*;

    struct State {
        transport: TransportStore,
        project: ProjectStore,
        actions: Vec<TransportAction>,
    }

    fn harness() -> Harness<'static, State> {
        let state = State {
            transport: TransportStore::new(),
            project: ProjectStore::new(Project::default()),
            actions: Vec::new(),
        };
        let mut h = Harness::builder().with_size(egui::Vec2::new(700.0, 120.0)).build_ui_state(
            |ui, s: &mut State| {
                let model = TransportModel::from_stores(&s.transport, &s.project);
                let mut actions = transport_bar(ui, &model);
                actions.extend(unclaimed_keys(ui.ctx()));
                for a in actions {
                    s.actions.push(a);
                    a.apply(&mut s.transport, &mut s.project);
                }
            },
            state,
        );
        h.run();
        h
    }

    fn click(h: &mut Harness<'static, State>, name: &str) {
        h.get_by_role_and_label(Role::Button, name).click();
        h.run();
    }

    fn pressed(h: &Harness<'static, State>, name: &str) -> Option<Toggled> {
        h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled()
    }

    #[test]
    fn play_stop_and_return_to_start() {
        let mut h = harness();
        click(&mut h, "Play");
        assert_eq!(h.state().transport.state(), TransportState::Playing);
        h.run();
        click(&mut h, "Stop");
        assert_eq!(h.state().transport.state(), TransportState::Stopped);
        h.state_mut().transport.seek(f64::from(PPQ) * 5.0);
        h.run();
        click(&mut h, "Return to start");
        assert_eq!(h.state().transport.start_tick(), 0.0);
        assert_eq!(
            h.state().actions,
            [TransportAction::Toggle, TransportAction::Toggle, TransportAction::ReturnToStart]
        );
    }

    #[test]
    fn switches_toggle_and_report_pressed_state() {
        let mut h = harness();
        assert_eq!(pressed(&h, "Loop"), Some(Toggled::True), "the default project loops");
        click(&mut h, "Loop");
        assert!(!h.state().project.project().loop_region.enabled);
        click(&mut h, "Metronome");
        assert!(h.state().transport.metronome());
        click(&mut h, "Count-in");
        assert!(h.state().transport.count_in());
        h.run();
        assert_eq!(pressed(&h, "Loop"), Some(Toggled::False));
        assert_eq!(pressed(&h, "Metronome"), Some(Toggled::True));
        assert_eq!(pressed(&h, "Count-in"), Some(Toggled::True));
    }

    #[test]
    fn tempo_takes_a_typed_value() {
        let mut h = harness();
        h.get_by_role_and_label(Role::TextInput, TEMPO_LABEL).focus();
        h.run();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run();
        h.get_by_role_and_label(Role::TextInput, TEMPO_LABEL).type_text("96");
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(h.state().project.project().tempo, 96.0);
        assert_eq!(h.state().actions, [TransportAction::SetTempo(96.0)]);
    }

    #[test]
    fn the_readout_is_a_named_timer_in_bar_beat() {
        let mut h = harness();
        h.state_mut().transport.seek(f64::from(PPQ) * 4.0 + f64::from(PPQ) * 2.0);
        h.run();
        let node = h.get_by_role_and_label(Role::Timer, POSITION_LABEL);
        assert_eq!(node.accesskit_node().value().as_deref(), Some("2.3"));
        let _ = h.get_by_role_and_label(Role::Group, "Transport");
    }

    #[test]
    fn space_and_home_work_when_nothing_has_focus() {
        let mut h = harness();
        h.key_press(Key::Space);
        h.run();
        assert_eq!(h.state().transport.state(), TransportState::Playing);
        h.key_press(Key::Space);
        h.run();
        assert_eq!(h.state().transport.state(), TransportState::Stopped);
        h.state_mut().transport.seek(1000.0);
        h.key_press(Key::Home);
        h.run();
        assert_eq!(h.state().transport.start_tick(), 0.0);
    }

    #[test]
    fn keys_are_left_to_a_focused_text_field_and_space_to_a_focused_button() {
        let mut h = harness();
        h.get_by_role_and_label(Role::TextInput, TEMPO_LABEL).focus();
        h.run();
        h.key_press(Key::Space);
        h.key_press(Key::Home);
        h.run();
        assert!(!h.state().actions.contains(&TransportAction::Toggle));
        assert!(!h.state().actions.contains(&TransportAction::ReturnToStart));

        let mut h = harness();
        h.get_by_role_and_label(Role::Button, "Metronome").focus();
        h.run();
        h.key_press(Key::Space);
        h.run();
        // The focused button took Space (it toggled the metronome), not the transport.
        assert!(!h.state().actions.contains(&TransportAction::Toggle));
    }
}
