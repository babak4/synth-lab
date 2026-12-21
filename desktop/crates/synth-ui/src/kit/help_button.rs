//! The round "?" button beside a control or section (ports `src/ui/components/HelpButton.tsx`).
//!
//! A click is recorded in the context and read back with [`take_help_request`]; the app opens the
//! entry in the help drawer (R6.2). Controls also record their help id while focused
//! ([`note_focused_help`]), so the `?` key can open help for the focused control
//! ([`focused_help_id`]), as `data-help-for` did in the JS app. While the drawer shows an entry
//! ([`set_described_help`]), the controls and sections it describes draw an outline
//! ([`outline_if_described`]), as `.help-highlight` did.

use egui::{Context, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, Widget, WidgetInfo};

use crate::theme;

fn request_id() -> Id {
    Id::unique("synth-ui::help-request")
}

fn focused_id() -> Id {
    Id::unique("synth-ui::focused-help")
}

fn described_id() -> Id {
    Id::unique("synth-ui::described-help")
}

/// Sets the help entry the drawer shows (`None` when it is closed or on the index), so the
/// controls it describes outline themselves. Call it once a frame, before the panel draws.
pub fn set_described_help(ctx: &Context, help_id: Option<&str>) {
    ctx.data_mut(|d| {
        if let Some(id) = help_id {
            d.insert_temp(described_id(), id.to_owned());
        } else {
            d.remove::<String>(described_id());
        }
    });
}

/// Whether the drawer's entry describes `help_id`.
pub fn is_described(ctx: &Context, help_id: &str) -> bool {
    ctx.data(|d| d.get_temp::<String>(described_id())).is_some_and(|id| id == help_id)
}

/// Outlines `rect` in the accent colour when the drawer's entry describes `help_id`.
pub fn outline_if_described(ui: &Ui, rect: Rect, help_id: &str) {
    if is_described(ui.ctx(), help_id) {
        let p = theme::palette(ui.ctx());
        ui.painter().rect_stroke(
            rect.expand(3.0),
            theme::radius::LARGE,
            Stroke::new(theme::FOCUS_RING_WIDTH, p.accent),
            StrokeKind::Outside,
        );
    }
}

/// Records that the widget behind `response` explains itself with `help_id` while it has focus.
pub fn note_focused_help(ui: &Ui, response: &Response, help_id: &'static str) {
    if response.has_focus() {
        ui.ctx().data_mut(|d| d.insert_temp(focused_id(), (response.id, help_id)));
    }
}

/// The help id of the focused control, if the focused widget recorded one.
pub fn focused_help_id(ctx: &Context) -> Option<&'static str> {
    let (widget, help_id) = ctx.data(|d| d.get_temp::<(Id, &'static str)>(focused_id()))?;
    (ctx.memory(egui::Memory::focused) == Some(widget)).then_some(help_id)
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
        note_focused_help(ui, &response, self.help_id);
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
