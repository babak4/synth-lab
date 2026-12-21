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

use egui::{Align2, Event, Key, Modifiers, Rect, Response, Sense, StrokeKind, Ui};

use crate::theme::{self, FOCUS_RING_WIDTH};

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
        let p = theme::palette(ui.ctx());
        ui.painter().rect_stroke(
            rect.expand(2.0),
            corner,
            egui::Stroke::new(FOCUS_RING_WIDTH, p.focus),
            StrokeKind::Outside,
        );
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
