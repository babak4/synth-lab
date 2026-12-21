//! A titled panel section with a help button and an optional "More" area (ports
//! `src/ui/components/Section.tsx` and `src/ui/synth/sections.ts`).
//!
//! The section is an accesskit region named by its registry title; the visible title is painted,
//! so the region is the only node with that name. Title and help id come from
//! [`synth_core::params::SECTIONS`], so they cannot drift from the registry.

use egui::{
    Align, Frame, Id, Layout, Response, Role, Sense, Stroke, Ui, UiBuilder, Vec2, Widget as _, WidgetInfo,
};
use synth_core::params::{SECTIONS, SectionDef, SectionId};

use crate::kit::HelpButton;
use crate::theme::{self, font, radius, space};

/// The registry entry of a section: title and help id (the JS `sectionProps`).
///
/// # Panics
/// If `id` has no entry in [`SECTIONS`], which the registry tests rule out.
pub fn section_def(id: SectionId) -> &'static SectionDef {
    SECTIONS.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("unknown section {}", id.id()))
}

/// What a drawn section reports back.
#[derive(Debug)]
pub struct SectionResponse {
    /// The whole framed section.
    pub response: Response,
    /// Height of the frame without any stretching from [`Section::min_height`].
    pub natural_height: f32,
}

/// A framed section: title, help button, body, and an advanced "More" area hidden until opened
/// (PRD section 2: simple by default).
#[derive(Debug, Clone, Copy)]
#[must_use = "draw it with `show`"]
pub struct Section {
    def: &'static SectionDef,
    min_height: f32,
}

impl Section {
    pub fn new(id: SectionId) -> Self {
        Self { def: section_def(id), min_height: 0.0 }
    }

    /// Stretches the frame to at least this height (sections in a row share the tallest height).
    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = height;
        self
    }

    /// Draws the section. `state` is handed to the body, so it can borrow what the caller owns.
    pub fn show<T>(self, ui: &mut Ui, state: &mut T, body: impl FnOnce(&mut Ui, &mut T)) -> SectionResponse {
        self.draw(ui, state, body, None::<fn(&mut Ui, &mut T)>)
    }

    /// Draws the section with a "More" button that shows or hides `more` below the body.
    pub fn show_with_more<T>(
        self,
        ui: &mut Ui,
        state: &mut T,
        body: impl FnOnce(&mut Ui, &mut T),
        more: impl FnOnce(&mut Ui, &mut T),
    ) -> SectionResponse {
        self.draw(ui, state, body, Some(more))
    }

    fn draw<T>(
        self,
        ui: &mut Ui,
        state: &mut T,
        body: impl FnOnce(&mut Ui, &mut T),
        more: Option<impl FnOnce(&mut Ui, &mut T)>,
    ) -> SectionResponse {
        let def = self.def;
        let p = theme::palette(ui.ctx());
        let region = UiBuilder::new()
            .id_salt(("section", def.id.id()))
            .layout(Layout::top_down(Align::Min))
            .accessibility_role(Role::Region)
            .accessibility_label(def.title);
        let mut natural_height = 0.0;
        let response = ui
            .scope_builder(region, |ui| {
                let frame = Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(radius::LARGE)
                    .inner_margin(space::M + 2.0);
                let margins = frame.total_margin().sum().y;
                frame.show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(space::M);
                    header(ui, def);
                    body(ui, state);
                    if let Some(more) = more {
                        more_area(ui, def, state, more);
                    }
                    natural_height = ui.min_rect().height() + margins;
                    // Stretch to the row's height from the bottom (`set_min_height` counts from the cursor).
                    let missing = self.min_height - natural_height;
                    if missing > 0.0 {
                        ui.allocate_space(
                            Vec2::new(0.0, missing - ui.spacing().item_spacing.y).max(Vec2::ZERO),
                        );
                    }
                });
            })
            .response;
        set_bounds(ui, &response);
        crate::kit::outline_if_described(ui, response.rect, def.help_id);
        SectionResponse { response, natural_height }
    }
}

/// The painted title (the region carries the name) and the section's help button.
fn header(ui: &mut Ui, def: &'static SectionDef) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let p = theme::palette(ui.ctx());
        let galley = ui.painter().layout_no_wrap(
            def.title.to_owned(),
            egui::FontId::proportional(font::BODY + 1.0),
            p.text,
        );
        let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, p.text);
        HelpButton::new(def.help_id, def.title).ui(ui);
    });
}

fn more_area<T>(ui: &mut Ui, def: &'static SectionDef, state: &mut T, more: impl FnOnce(&mut Ui, &mut T)) {
    let open_id = Id::unique(("section-more-open", def.id.id()));
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let label = if open { "Less" } else { "More" };
    let response = ui.button(label);
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(open_id, open));
    }
    let label = if open { "Less" } else { "More" };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    ui.ctx().accesskit_node_builder(response.id, |b| b.set_expanded(open));
    if open {
        more(ui, state);
    }
}

/// Gives a container's accesskit node its rect (egui only sets bounds on widgets), so screen
/// readers can point at the section and tests can check the layout.
pub(super) fn set_bounds(ui: &Ui, response: &Response) {
    let r = response.rect;
    ui.ctx().accesskit_node_builder(response.id, |b| {
        b.set_bounds(egui::accesskit::Rect {
            x0: r.min.x.into(),
            y0: r.min.y.into(),
            x1: r.max.x.into(),
            y1: r.max.y.into(),
        });
    });
}
