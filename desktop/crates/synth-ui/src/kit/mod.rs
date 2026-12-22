//! The control kit (ports `src/ui/components/`, plan R4.1): knob, slider, toggle, segmented
//! control, select, help button and numeric readout, plus [`ParamControl`], which picks one of
//! them from a registry parameter.
//!
//! Every widget edits a value in place (`&mut f64`, `&mut &'static str`, `&mut bool` or
//! `&mut ParamValue`) and returns an [`egui::Response`] whose `changed()` is set when the value
//! changed. Each reports its role, its registry label as its accessible name, and its value
//! through accesskit, so screen readers and `egui_kittest` queries find it by name.
//!
//! The visible caption above a control (its short label) is painted, not a widget, so the
//! control itself is the only node with that name.

mod continuous;
mod help_button;
pub mod logic;
mod param_control;
mod readout;
mod segmented;
mod select;
mod toggle;

#[cfg(test)]
mod tests;

pub use continuous::{Knob, Slider};
pub use help_button::{
    HelpButton, focused_help_id, is_described, note_focused_help, outline_if_described, set_described_help,
    take_help_request,
};
pub use param_control::{EnumVariant, ParamControl};
pub use readout::NumericReadout;
pub use segmented::Segmented;
pub use select::Select;
pub use toggle::Toggle;

use egui::accesskit::Live;
use egui::style::ScrollAnimation;
use egui::{
    Align2, Context, Event, Id, Key, Modifiers, Painter, Rect, Response, RichText, Role, Sense, StrokeKind,
    Ui, UiBuilder,
};

use crate::theme::{self, FOCUS_RING_WIDTH};

/// Makes `response`, a label, a polite live region: a screen reader reads its text when it appears
/// or changes. A label's text is its accessible name, which is what gets read.
pub fn live_polite(ui: &Ui, response: &Response) {
    ui.ctx().accesskit_node_builder(response.id, |b| b.set_live(Live::Polite));
}

/// A line of status text in a `Status` node named `name`, with `text` as its value. The label
/// inside is the polite live region, because a screen reader announces a live node's name, which
/// must therefore be the text. `announced` replaces what is announced, for a caller that has to
/// make a repeated message differ.
pub fn status_text(ui: &mut Ui, name: &str, text: RichText, announced: Option<String>) -> Response {
    let spoken = announced.unwrap_or_else(|| text.text().to_owned());
    let region = UiBuilder::new()
        .id_salt(("synth-ui::status", name))
        .accessibility_role(Role::Status)
        .accessibility_label(name);
    let inner = ui.scope_builder(region, |ui| {
        let label = ui.label(text);
        live_polite(ui, &label);
        ui.ctx().accesskit_node_builder(label.id, |b| b.set_value(spoken.clone()));
        label
    });
    ui.ctx().accesskit_node_builder(inner.response.id, |b| b.set_value(spoken));
    inner.inner
}

/// A line cut short with "…" at `width`, so that a long message cannot push anything off the
/// window. The whole text stays its accessible name, which a live region reads, and shows on
/// hover.
pub fn short_label(ui: &mut Ui, text: RichText, width: f32) -> Response {
    ui.scope(|ui| {
        ui.set_max_width(width);
        ui.add(egui::Label::new(text).truncate())
    })
    .inner
}

/// Draws a group of widgets that goes to the next row of a wrapping row as a whole, rather than
/// running off the edge of the window. Whether it fits is judged by the width it had last frame.
pub fn unbroken(ui: &mut Ui, id_salt: &str, add: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with(("synth-ui::unbroken", id_salt));
    let room = ui.available_size_before_wrap().x;
    // A group wider than a whole row has nowhere better to go.
    let at_row_start = room >= ui.max_rect().width() - 0.5;
    let wraps = |width: f32| width > room && !at_row_start;
    let wrapped = ui.data(|d| d.get_temp::<f32>(id)).is_some_and(wraps);
    if wrapped {
        ui.end_row();
    }
    let width = ui.horizontal_top(add).response.rect.width();
    ui.data_mut(|d| d.insert_temp(id, width));
    if wraps(width) != wrapped {
        ui.ctx().request_discard("a group in a wrapping row no longer fits where it was");
    }
}

/// Where [`paint_focus`] records the widget it ringed this pass.
fn ringed_id() -> Id {
    Id::unique("synth-ui::focus-ringed")
}

fn focus_ring(painter: &Painter, rect: Rect, corner: u8, colour: egui::Color32) {
    painter.rect_stroke(
        rect.expand(2.0),
        corner,
        egui::Stroke::new(FOCUS_RING_WIDTH, colour),
        StrokeKind::Outside,
    );
}

/// The widget that had the focus when the last frame ended.
fn last_focused_id() -> Id {
    Id::unique("synth-ui::last-focused")
}

/// Scrolls to a widget that has just taken the focus, so that the focus can be seen (egui does
/// not do this itself). Call it inside a scroll area, after the area's contents.
pub fn reveal_focused(ui: &Ui) {
    let ctx = ui.ctx();
    let Some(id) = ctx.memory(egui::Memory::focused) else { return };
    if ctx.data(|d| d.get_temp::<Option<Id>>(last_focused_id())) == Some(Some(id)) {
        return;
    }
    let Some(response) = ctx.read_response(id) else { return };
    if response.layer_id == ui.layer_id() && ui.min_rect().contains(response.rect.center()) {
        ui.scroll_to_rect_animation(response.rect.expand(8.0), None, ScrollAnimation::none());
        ctx.request_repaint();
    }
}

/// Rings the focused widget when it did not paint its own ring, so that focus is visible on the
/// stock egui widgets too (their own focus stroke is thin, and missing on text fields). Call it
/// once, after every widget has been drawn.
pub fn ring_focused(ctx: &Context) {
    let focused = ctx.memory(egui::Memory::focused);
    ctx.data_mut(|d| d.insert_temp(last_focused_id(), focused));
    let Some(id) = focused else { return };
    if ctx.data(|d| d.get_temp::<(Id, u64)>(ringed_id())) == Some((id, ctx.cumulative_pass_nr())) {
        return;
    }
    let Some(response) = ctx.read_response(id) else { return };
    // Nothing of it is on screen.
    if !response.interact_rect.is_positive() {
        return;
    }
    let painter = ctx.layer_painter(response.layer_id).with_clip_rect(response.interact_rect.expand(8.0));
    focus_ring(&painter, response.rect, theme::radius::MEDIUM, theme::palette(ctx).focus);
}

/// Removes the key presses `handled` accepts from this frame's input and returns them, so other
/// handlers (the keyboard player, shortcuts) do not see them. Other keys are left alone.
pub(crate) fn take_keys(ui: &Ui, mut handled: impl FnMut(Key) -> bool) -> Vec<(Key, Modifiers)> {
    ui.input_mut(|i| {
        let mut taken = Vec::new();
        i.events.retain(|e| match e {
            Event::Key { key, pressed: true, modifiers, .. } if handled(*key) => {
                taken.push((*key, *modifiers));
                false
            }
            Event::Key { key, pressed: false, .. } if handled(*key) => false,
            _ => true,
        });
        taken
    })
}

/// Keeps arrow keys on a focused value control instead of letting egui move focus with them.
pub(crate) fn lock_arrows(ui: &Ui, response: &Response) {
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() },
            );
        });
    }
}

/// Paints the focus ring (`:focus-visible` in `theme.css`) around a focused widget.
pub(crate) fn paint_focus(ui: &Ui, response: &Response, rect: Rect, corner: u8) {
    if response.has_focus() {
        focus_ring(ui.painter(), rect, corner, theme::palette(ui.ctx()).focus);
        let ringed = (response.id, ui.ctx().cumulative_pass_nr());
        ui.ctx().data_mut(|d| d.insert_temp(ringed_id(), ringed));
    }
}

/// The caption row above a control: its short label, painted so it adds no accessible node (the
/// control carries the full label), and a help button.
pub(crate) fn caption(ui: &mut Ui, text: &str, help: Option<(&'static str, &'static str)>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::space::XS;
        let p = theme::palette(ui.ctx());
        let galley = ui.painter().layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(theme::font::LABEL),
            p.text_muted,
        );
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, p.text_muted);
        if let Some((help_id, label)) = help {
            ui.add(HelpButton::new(help_id, label));
        }
    });
}

/// Paints `text` centred in `rect`.
pub(crate) fn paint_text(ui: &Ui, rect: Rect, text: &str, size: f32, colour: egui::Color32) {
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(size), colour);
}
