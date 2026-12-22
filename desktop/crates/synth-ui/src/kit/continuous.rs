//! Knob and slider for continuous parameters (ports `src/ui/components/Knob.tsx` and
//! `Slider.tsx`).
//!
//! Both: vertical drag (knob) or horizontal click-and-drag (slider), Shift for fine drag, mouse
//! wheel, arrow keys, Page Up/Down, Home/End, double click resets to the registry default, Enter
//! opens the [`NumericReadout`] editor. Keys other than those are left for the keyboard player.

use std::f32::consts::PI;

use egui::{
    Align, Direction, Event, Id, Key, Layout, Pos2, Response, Sense, Shape, Stroke, Ui, Vec2, Widget,
    WidgetInfo, accesskit, epaint::PathStroke,
};
use synth_core::params::scale::{format_value, value_to_norm};
use synth_core::params::{Continuous, ParamDef, ParamId, ParamValue};

use super::NumericReadout;
use super::logic::{
    KNOB_START_DEG, KNOB_SWEEP_DEG, drag_norm_delta, increment_value, key_value, knob_angle, slider_max,
    slider_position, slider_value, wheel_value,
};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    Dial,
    Track,
}

/// A rotary knob for a continuous parameter, with caption, help button and numeric readout.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct Knob<'a>(Control<'a>);

/// A horizontal slider for a continuous parameter, with caption, help button and numeric readout.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct Slider<'a>(Control<'a>);

#[derive(Debug)]
struct Control<'a> {
    def: &'static ParamDef,
    value: &'a mut f64,
    help: bool,
    disabled: bool,
    compact: bool,
}

impl<'a> Control<'a> {
    fn new(param: ParamId, value: &'a mut f64) -> Self {
        let def = param.def();
        assert!(def.continuous().is_some(), "{param} is not a continuous parameter");
        Self { def, value, help: true, disabled: false, compact: false }
    }
}

impl<'a> Knob<'a> {
    /// Panics if `param` is not continuous.
    pub fn new(param: ParamId, value: &'a mut f64) -> Self {
        Self(Control::new(param, value))
    }

    /// Hides the help button, when the parent already provides one.
    pub fn no_help(mut self) -> Self {
        self.0.help = false;
        self
    }

    /// Shown but inert, e.g. pulse width while the waveform is not pulse.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.0.disabled = disabled;
        self
    }
}

impl<'a> Slider<'a> {
    /// Panics if `param` is not continuous.
    pub fn new(param: ParamId, value: &'a mut f64) -> Self {
        Self(Control::new(param, value))
    }

    /// Hides the help button, when the parent already provides one.
    pub fn no_help(mut self) -> Self {
        self.0.help = false;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.0.disabled = disabled;
        self
    }

    /// Caption, track and readout side by side, for a row with little height to spare.
    pub fn compact(mut self) -> Self {
        self.0.compact = true;
        self
    }
}

impl Widget for Knob<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        show(ui, self.0, Body::Dial)
    }
}

impl Widget for Slider<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        show(ui, self.0, Body::Track)
    }
}

fn control_id(ui: &Ui, def: &ParamDef) -> Id {
    ui.make_persistent_id(def.id)
}

fn show(ui: &mut Ui, control: Control<'_>, body: Body) -> Response {
    let Control { def, value, help, disabled, compact } = control;
    let c = def.continuous().expect("checked in new");
    let id = control_id(ui, def);
    let readout_id = id.with("readout");
    let direction = if compact { Direction::LeftToRight } else { Direction::TopDown };
    let layout = Layout::from_main_dir_and_cross_align(direction, Align::Min);
    let layout = if compact { layout.with_cross_align(Align::Center) } else { layout };
    ui.allocate_ui_with_layout(Vec2::ZERO, layout, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(theme::space::XS);
        let enabled = ui.is_enabled() && !disabled;
        super::caption(ui, def.short_label.unwrap_or(def.label), help.then_some((def.help_id, def.label)));
        let mut response = match body {
            Body::Dial => dial(ui, id, c, value, enabled),
            Body::Track => track(ui, id, c, value, if compact { COMPACT_TRACK } else { TRACK }, enabled),
        };
        if response.has_focus() && enabled && !super::take_keys(ui, |k| k == Key::Enter).is_empty() {
            NumericReadout::edit(ui.ctx(), readout_id);
        }
        let text = format_value(def, ParamValue::Number(*value));
        response.widget_info(|| WidgetInfo::slider(enabled, *value, def.label));
        ui.ctx().accesskit_node_builder(response.id, |b| {
            b.set_value(text.clone());
            b.set_min_numeric_value(c.min);
            b.set_max_numeric_value(c.max);
            if c.step > 0.0 {
                b.set_numeric_value_step(c.step);
            }
            b.set_orientation(match body {
                Body::Dial => accesskit::Orientation::Vertical,
                Body::Track => accesskit::Orientation::Horizontal,
            });
            if enabled {
                b.add_action(accesskit::Action::SetValue);
                b.add_action(accesskit::Action::Increment);
                b.add_action(accesskit::Action::Decrement);
            }
        });
        let readout = ui.add(NumericReadout::new(param_of(def), value).id(readout_id).disabled(!enabled));
        if readout.changed() {
            response.mark_changed();
        }
        response
    })
    .inner
}

fn param_of(def: &ParamDef) -> ParamId {
    ParamId::from_id(def.id).expect("registry definition")
}

/// Input shared by the dial and the track: keys, wheel, double click and accesskit actions.
fn common_input(ui: &Ui, response: &mut Response, c: &Continuous, value: &mut f64) {
    let before = *value;
    super::lock_arrows(ui, response);
    if response.has_focus() {
        let keys = super::take_keys(ui, |k| key_value(c, 0.0, k, false).is_some());
        for (key, modifiers) in keys {
            if let Some(v) = key_value(c, *value, key, modifiers.shift) {
                *value = v;
            }
        }
    }
    if response.hovered() {
        let wheel: Vec<(f32, bool)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::MouseWheel { delta, modifiers, .. } if delta.y != 0.0 => {
                        Some((delta.y, modifiers.shift))
                    }
                    _ => None,
                })
                .collect()
        });
        for (dy, shift) in wheel {
            // egui's positive delta moves content down, i.e. the wheel turned up.
            *value = wheel_value(c, *value, f64::from(-dy), shift);
        }
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
    }
    if response.double_clicked() {
        *value = c.default;
    }
    let (inc, dec, set) = ui.input(|i| {
        (
            i.num_accesskit_action_requests(response.id, accesskit::Action::Increment),
            i.num_accesskit_action_requests(response.id, accesskit::Action::Decrement),
            i.accesskit_action_requests(response.id, accesskit::Action::SetValue)
                .filter_map(|r| match r.data {
                    Some(accesskit::ActionData::NumericValue(v)) => Some(v),
                    _ => None,
                })
                .last(),
        )
    });
    for _ in 0..inc {
        *value = increment_value(c, *value, true);
    }
    for _ in 0..dec {
        *value = increment_value(c, *value, false);
    }
    if let Some(v) = set {
        *value = synth_core::params::scale::quantise(c, v);
    }
    if *value != before {
        response.mark_changed();
    }
}

fn sense(enabled: bool) -> Sense {
    if enabled { Sense::click_and_drag() } else { Sense::hover() }
}

fn dial(ui: &mut Ui, id: Id, c: &Continuous, value: &mut f64, enabled: bool) -> Response {
    const SIZE: f32 = 48.0;
    const R: f32 = 19.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(SIZE), Sense::hover());
    let mut response = ui.interact(rect, id, sense(enabled));
    if enabled {
        let drag_id = id.with("drag-norm");
        if response.drag_started() {
            ui.data_mut(|d| d.insert_temp(drag_id, value_to_norm(c, *value)));
        }
        if response.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let norm = ui.data(|d| d.get_temp::<f64>(drag_id)).unwrap_or_else(|| value_to_norm(c, *value))
                + drag_norm_delta(f64::from(response.drag_delta().y), fine);
            let norm = norm.clamp(0.0, 1.0);
            ui.data_mut(|d| d.insert_temp(drag_id, norm));
            let v = synth_core::params::scale::norm_to_value(c, norm);
            if v != *value {
                *value = v;
                response.mark_changed();
            }
        }
        common_input(ui, &mut response, c, value);
    }

    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui.ctx());
        let centre = rect.center();
        let norm = value_to_norm(c, *value);
        let angle = knob_angle(norm) as f32;
        let arc = |from: f32, to: f32| -> Vec<Pos2> {
            let n = ((to - from).abs() / 6.0).ceil().max(1.0) as usize;
            (0..=n).map(|i| polar(centre, R, from + (to - from) * i as f32 / n as f32)).collect()
        };
        let (track, accent) = if enabled { (p.border, p.accent) } else { (p.surface_2, p.border) };
        let start = KNOB_START_DEG as f32;
        let painter = ui.painter();
        painter.add(Shape::line(arc(start, start + KNOB_SWEEP_DEG as f32), PathStroke::new(4.0, track)));
        if norm > 0.001 {
            painter.add(Shape::line(arc(start, angle), PathStroke::new(4.0, accent)));
        }
        painter.circle(centre, R - 5.0, p.surface_2, Stroke::new(1.0, p.border));
        painter.line_segment(
            [polar(centre, R - 9.0, angle), polar(centre, R - 2.0, angle)],
            Stroke::new(2.0, p.text),
        );
        super::paint_focus(ui, &response, rect, u8::MAX);
    }
    response
}

/// Polar point, 0 degrees = up, clockwise.
fn polar(centre: Pos2, r: f32, deg: f32) -> Pos2 {
    let rad = (deg - 90.0) * PI / 180.0;
    centre + Vec2::new(r * rad.cos(), r * rad.sin())
}

/// The slider track's length, and its length in a compact slider.
const TRACK: f32 = 120.0;
const COMPACT_TRACK: f32 = 80.0;

fn track(ui: &mut Ui, id: Id, c: &Continuous, value: &mut f64, length: f32, enabled: bool) -> Response {
    let size = Vec2::new(length, 20.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut response = ui.interact(rect, id, sense(enabled));
    let inner = rect.shrink2(Vec2::new(8.0, 0.0));
    let max = slider_max(c);
    if enabled {
        if (response.dragged() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let along = f64::from(((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0));
            let position = if c.step > 0.0 { (along * max).round() } else { along };
            let new = slider_value(c, position);
            if new != *value {
                *value = new;
                response.mark_changed();
            }
        }
        common_input(ui, &mut response, c, value);
    }
    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui.ctx());
        let along = (slider_position(c, *value) / max) as f32;
        let y = rect.center().y;
        let x = inner.left() + along * inner.width();
        let (track, accent) = if enabled { (p.border, p.accent) } else { (p.surface_2, p.border) };
        let painter = ui.painter();
        painter
            .line_segment([Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)], Stroke::new(4.0, track));
        painter.line_segment([Pos2::new(inner.left(), y), Pos2::new(x, y)], Stroke::new(4.0, accent));
        painter.circle(Pos2::new(x, y), 7.0, p.surface, Stroke::new(2.0, accent));
        super::paint_focus(ui, &response, rect, theme::radius::SMALL);
    }
    response
}
