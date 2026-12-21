//! A radio group for enum parameters with few options (ports `src/ui/components/Segmented.tsx`).
//!
//! Only the selected segment is a Tab stop (the roving tabindex of the web version); arrows,
//! Home and End move the selection and the focus with it.

use egui::{
    CornerRadius, FontId, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, Widget, WidgetInfo,
};
use synth_core::params::{ParamDef, ParamId, ParamKind};

use super::logic::segment_index;
use crate::theme::{self, font, radius, space};

/// One button per option, in a radio group named by the parameter's label.
#[derive(Debug)]
#[must_use = "add it with `ui.add`"]
pub struct Segmented<'a> {
    def: &'static ParamDef,
    value: &'a mut &'static str,
    help: bool,
    disabled: bool,
}

impl<'a> Segmented<'a> {
    /// Panics if `param` is not an enum parameter.
    pub fn new(param: ParamId, value: &'a mut &'static str) -> Self {
        let def = param.def();
        assert!(matches!(def.kind, ParamKind::Enum { .. }), "{param} is not an enum parameter");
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

impl Widget for Segmented<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { def, value, help, disabled } = self;
        let ParamKind::Enum { options, .. } = def.kind else { unreachable!("checked in new") };
        let id = ui.make_persistent_id(def.id);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            let enabled = ui.is_enabled() && !disabled;
            super::caption(
                ui,
                def.short_label.unwrap_or(def.label),
                help.then_some((def.help_id, def.label)),
            );
            let group = UiBuilder::new()
                .id_salt((def.id, "group"))
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .accessibility_role(Role::RadioGroup)
                .accessibility_label(def.label);
            ui.scope_builder(group, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let p = theme::palette(ui.ctx());
                let current = options.iter().position(|o| o.value == *value).unwrap_or(0);
                let mut next = None;
                let mut union: Option<Response> = None;
                for (i, option) in options.iter().enumerate() {
                    let galley = ui.painter().layout_no_wrap(
                        option.label.to_owned(),
                        FontId::proportional(font::LABEL),
                        p.text,
                    );
                    let size = Vec2::new((galley.size().x + 16.0).max(36.0), galley.size().y + 10.0);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let selected = i == current;
                    let sense = match (enabled, selected) {
                        (false, _) => Sense::hover(),
                        (true, true) => Sense::click(),
                        // Clickable but not a Tab stop: only the selected segment is.
                        (true, false) => Sense::CLICK,
                    };
                    let response = ui.interact(rect, id.with(i), sense);
                    if response.clicked() && !selected {
                        next = Some(i);
                    }
                    if response.has_focus() {
                        super::lock_arrows(ui, &response);
                        for (key, _) in super::take_keys(ui, |k| segment_index(0, 2, k).is_some()) {
                            next = segment_index(next.unwrap_or(current), options.len(), key);
                        }
                    }
                    if ui.is_rect_visible(rect) {
                        let (fill, text) =
                            if selected { (p.accent, p.accent_contrast) } else { (p.surface, p.text) };
                        let fill =
                            if response.hovered() && enabled && !selected { p.accent_soft } else { fill };
                        let m = radius::MEDIUM;
                        let corner = CornerRadius {
                            nw: if i == 0 { m } else { 0 },
                            sw: if i == 0 { m } else { 0 },
                            ne: if i + 1 == options.len() { m } else { 0 },
                            se: if i + 1 == options.len() { m } else { 0 },
                        };
                        ui.painter().rect(rect, corner, fill, Stroke::new(1.0, p.border), StrokeKind::Inside);
                        let colour = if enabled { text } else { p.text_muted };
                        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, colour);
                        super::paint_focus(ui, &response, rect, m);
                    }
                    response.widget_info(|| {
                        WidgetInfo::selected(Role::RadioButton, enabled, selected, option.label)
                    });
                    union = Some(match union {
                        Some(u) => u.union(response),
                        None => response,
                    });
                }
                let mut response = union.expect("an enum has options");
                if let Some(j) = next.filter(|&j| j != current) {
                    *value = options[j].value;
                    response.mark_changed();
                    // The newly selected segment becomes the Tab stop and keeps the focus.
                    ui.memory_mut(|m| m.request_focus(id.with(j)));
                }
                response
            })
            .inner
        })
        .inner
    }
}
