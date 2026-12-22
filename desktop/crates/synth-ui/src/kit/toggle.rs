//! An on/off switch for a bool parameter (ports `src/ui/components/Toggle.tsx`).

use egui::{
    CornerRadius, FontId, Pos2, Response, Role, Sense, Stroke, StrokeKind, Ui, Vec2, Widget, WidgetInfo,
};
use synth_core::params::{ParamDef, ParamId, ParamKind};

use super::HelpButton;
use crate::theme::{self, font, space};

/// A pill-shaped switch with an LED, named by the parameter's label.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct Toggle<'a> {
    def: &'static ParamDef,
    value: &'a mut bool,
    help: bool,
    disabled: bool,
}

impl<'a> Toggle<'a> {
    /// Panics if `param` is not a bool parameter.
    pub fn new(param: ParamId, value: &'a mut bool) -> Self {
        let def = param.def();
        assert!(matches!(def.kind, ParamKind::Bool { .. }), "{param} is not a bool parameter");
        Self { def, value, help: true, disabled: false }
    }

    /// Hides the help button, when the parent already provides one.
    pub fn no_help(mut self) -> Self {
        self.help = false;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Widget for Toggle<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { def, value, help, disabled } = self;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            let enabled = ui.is_enabled() && !disabled;
            let p = theme::palette(ui.ctx());
            let galley =
                ui.painter().layout_no_wrap(def.label.to_owned(), FontId::proportional(font::BODY), p.text);
            let size = Vec2::new(galley.size().x + 8.0 + space::S + 20.0, galley.size().y.max(18.0) + 10.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let sense = if enabled { Sense::click() } else { Sense::hover() };
            let mut response = ui.interact(rect, ui.make_persistent_id(def.id), sense);
            if response.clicked() {
                *value = !*value;
                response.mark_changed();
            }
            if ui.is_rect_visible(rect) {
                let fill = if response.hovered() && enabled { p.accent_soft } else { p.surface_2 };
                let corner = CornerRadius::same(u8::MAX);
                ui.painter().rect(rect, corner, fill, Stroke::new(1.0, p.border), StrokeKind::Inside);
                let led = Pos2::new(rect.left() + 14.0, rect.center().y);
                // Filled when on, hollow when off: the state does not rest on colour alone.
                if *value {
                    ui.painter().circle_filled(led, 4.0, p.accent);
                } else {
                    ui.painter().circle_stroke(led, 3.25, Stroke::new(1.5, p.text_muted));
                }
                let text_pos = Pos2::new(led.x + 4.0 + space::S, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(text_pos, galley, if enabled { p.text } else { p.text_muted });
                super::paint_focus(ui, &response, rect, u8::MAX);
            }
            response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, *value, def.label));
            if help {
                ui.add(HelpButton::new(def.help_id, def.label));
            }
            response
        })
        .inner
    }
}
