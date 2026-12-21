//! The round "?" button beside a control or section (ports `src/ui/components/HelpButton.tsx`).
//!
//! There is no help drawer yet, so a click is recorded in the context and read back with
//! [`take_help_request`]; the shell (R4.2) and the help drawer (R6) open the entry.

use egui::{Context, Id, Response, Role, Sense, Stroke, Ui, Vec2, Widget, WidgetInfo};

use crate::theme;

fn request_id() -> Id {
    Id::unique("synth-ui::help-request")
}

/// The help id of the last help button clicked since the previous call, if any.
pub fn take_help_request(ctx: &Context) -> Option<&'static str> {
    ctx.data_mut(|d| d.remove_temp::<&'static str>(request_id()))
}

/// A help button for `help_id`, named "Help: {label}" for screen readers.
#[derive(Debug, Clone, Copy)]
#[must_use = "add it with `ui.add`"]
pub struct HelpButton {
    help_id: &'static str,
    label: &'static str,
}

impl HelpButton {
    pub fn new(help_id: &'static str, label: &'static str) -> Self {
        Self { help_id, label }
    }
}

impl Widget for HelpButton {
    fn ui(self, ui: &mut Ui) -> Response {
        const SIZE: f32 = 20.0;
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(SIZE), Sense::click());
        if response.clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(request_id(), self.help_id));
        }
        if ui.is_rect_visible(rect) {
            let p = theme::palette(ui.ctx());
            let fill = if response.hovered() { p.accent_soft } else { p.surface_2 };
            ui.painter().circle(rect.center(), SIZE / 2.0 - 0.5, fill, Stroke::new(1.0, p.border));
            super::paint_text(ui, rect, "?", theme::font::SMALL, p.text);
            super::paint_focus(ui, &response, rect, u8::MAX);
        }
        let name = format!("Help: {}", self.label);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
        response
    }
}
