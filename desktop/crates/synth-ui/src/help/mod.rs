//! The help and teaching layer (ports `src/ui/help/`, plan R6): the help drawer with back,
//! forward, the index and close; entries drawn from their Markdown; "Try this" cards; and the
//! animated concept diagrams.
//!
//! Like the shell, the drawer owns no app state. It draws from a [`DrawerModel`] and returns what
//! the user asked for as [`HelpAction`]s, which the app applies to its `HelpStore`,
//! `TryThisStore` and `PresetStore`. The app also owns the keys: `?` opens help for the focused
//! control (or the index) and Esc closes the drawer before the keyboard player can take it as
//! "all notes off".

pub mod diagrams;
pub mod render;

#[cfg(test)]
mod tests;

use egui::{Button, Frame, RichText, Role, ScrollArea, Ui, UiBuilder, WidgetInfo};
use synth_content::{EntryKind, HelpContent, HelpEntry, build_index};
use synth_core::contracts::Preset;
use synth_state::{AbSide, HelpStore, INDEX_ID, TryThisStore};

use crate::kit;
use crate::theme;

/// What the drawer draws from.
#[derive(Debug, Clone, Copy)]
pub struct DrawerModel<'a> {
    pub content: &'a HelpContent,
    pub help: &'a HelpStore,
    pub try_this: &'a TryThisStore,
    /// The factory presets, for "Hear it in a preset".
    pub presets: &'a [Preset],
}

/// A request from the drawer to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum HelpAction {
    Open(String),
    Back,
    Forward,
    Close,
    /// Remember how far the entry is scrolled, to restore it when the entry is shown again.
    SaveScroll(String, f32),
    /// Load a factory preset that demonstrates the entry.
    SelectPreset(String),
    /// "Set it up" on the experiment `index` of `entry_id`.
    TrySetUp {
        entry_id: String,
        index: usize,
    },
    TryToggle,
    TryPlay,
    TryUndo,
}

/// The title the drawer shows for `id`.
pub fn title<'a>(content: &'a HelpContent, id: &'a str) -> &'a str {
    if id == INDEX_ID { "Help index" } else { content.entry(id).map_or(id, |e| e.front.title.as_str()) }
}

/// Draws the drawer's content; the shell gives it its place beside the tab body.
pub fn drawer(ui: &mut Ui, model: &DrawerModel<'_>) -> Vec<HelpAction> {
    let mut actions = Vec::new();
    let Some(current) = model.help.current() else { return actions };
    let region = ui.vertical(|ui| {
        header(ui, model.help, current, &mut actions);
        ui.separator();
        let heading =
            ui.label(RichText::new(title(model.content, current)).size(theme::font::HEADING).strong());
        heading.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title(model.content, current)));

        // Restore the saved position when the entry changes; egui keeps it while the entry stays.
        let shown_id = ui.scope_id().with("help-shown");
        let changed = ui.data(|d| d.get_temp::<String>(shown_id)).as_deref() != Some(current);
        ui.data_mut(|d| d.insert_temp(shown_id, current.to_owned()));
        let mut area = ScrollArea::vertical().id_salt("help-body").auto_shrink([false, false]);
        if changed {
            area = area.vertical_scroll_offset(model.help.scroll(current));
        }
        let output = area.show(ui, |ui| {
            if current == INDEX_ID {
                index(ui, model.content, &mut actions);
            } else if let Some(entry) = model.content.entry(current) {
                entry_body(ui, model, entry, &mut actions);
            } else {
                ui.label(format!("There is no help entry called “{current}”."));
            }
            kit::reveal_focused(ui);
        });
        let y = output.state.clamped_offset().y;
        if !changed && y != model.help.scroll(current) {
            actions.push(HelpAction::SaveScroll(current.to_owned(), y));
        }
    });
    region.response.widget_info(|| WidgetInfo::labeled(Role::Complementary, true, "Help"));
    actions
}

fn header(ui: &mut Ui, help: &HelpStore, current: &str, actions: &mut Vec<HelpAction>) {
    ui.horizontal(|ui| {
        let mut button = |ui: &mut Ui, text: &str, name: &str, enabled: bool, action: HelpAction| {
            let response = ui.add_enabled(enabled, Button::new(text));
            response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
            if response.clicked() {
                actions.push(action);
            }
        };
        button(ui, "Back", "Back", help.can_back(), HelpAction::Back);
        button(ui, "Forward", "Forward", help.can_forward(), HelpAction::Forward);
        button(ui, "Index", "Index", current != INDEX_ID, HelpAction::Open(INDEX_ID.to_owned()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            button(ui, "×", "Close help", true, HelpAction::Close);
        });
    });
}

fn link(ui: &mut Ui, text: &str, id: &str, actions: &mut Vec<HelpAction>) {
    let p = theme::palette(ui.ctx());
    if ui.add(egui::Link::new(RichText::new(text).color(p.accent))).clicked() {
        actions.push(HelpAction::Open(id.to_owned()));
    }
}

/// Every entry, in the order the sound travels through the synth.
fn index(ui: &mut Ui, content: &HelpContent, actions: &mut Vec<HelpAction>) {
    ui.label("Every entry, in the order the sound travels through the synth.");
    for (n, group) in build_index().iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{}.", n + 1));
            link(ui, title(content, group.id), group.id, actions);
        });
        ui.indent(group.id, |ui| {
            for control in &group.controls {
                let text = content.entry(control.id).map_or(control.label, |e| e.front.title.as_str());
                link(ui, text, control.id, actions);
            }
        });
    }
}

/// Draws the "Try this" cards after the section entry's "Try this" heading.
struct TryThisCards<'m, 'a> {
    model: &'m DrawerModel<'a>,
    entry: &'a HelpEntry,
    actions: &'m mut Vec<HelpAction>,
}

impl render::AfterSection for TryThisCards<'_, '_> {
    fn after(&mut self, ui: &mut Ui, heading: &str) {
        if heading == "Try this" {
            try_this_cards(ui, self.model.try_this, self.entry, self.actions);
        }
    }
}

fn entry_body(ui: &mut Ui, model: &DrawerModel<'_>, entry: &HelpEntry, actions: &mut Vec<HelpAction>) {
    let opened = if entry.front.kind == EntryKind::Section {
        let mut cards = TryThisCards { model, entry, actions: &mut *actions };
        render::blocks(ui, &entry.blocks, &model.content.glossary, &mut cards)
    } else {
        render::blocks(ui, &entry.blocks, &model.content.glossary, &mut ())
    };
    if let Some(id) = opened {
        actions.push(HelpAction::Open(id));
    }

    let presets: Vec<&Preset> =
        entry.front.presets.iter().filter_map(|id| model.presets.iter().find(|p| &p.id == id)).collect();
    if !presets.is_empty() {
        ui.add_space(theme::space::M);
        ui.strong("Hear it in a preset");
        for preset in presets {
            let response = ui.button(&preset.name);
            if response.clicked() {
                actions.push(HelpAction::SelectPreset(preset.id.clone()));
            }
        }
    }
    if entry.front.kind == EntryKind::Control && !entry.front.related.is_empty() {
        ui.add_space(theme::space::M);
        ui.strong("Related");
        for id in &entry.front.related {
            link(ui, title(model.content, id), id, actions);
        }
    }
}

/// "Set it up", "A/B", "Play note" and "Undo" for each experiment of a section entry (JS
/// `TryThisCards.tsx`, plan R6.3).
fn try_this_cards(ui: &mut Ui, store: &TryThisStore, entry: &HelpEntry, actions: &mut Vec<HelpAction>) {
    let p = theme::palette(ui.ctx());
    for (i, t) in entry.front.try_this.iter().enumerate() {
        let active = store.is_active(&entry.front.id, i);
        let frame = Frame::group(ui.style()).fill(if active { p.accent_soft } else { p.surface });
        // Its buttons are its children in the accessibility tree, so each "Set it up" is told
        // apart by the experiment it is in.
        let card = UiBuilder::new()
            .id_salt(("synth-ui::help::experiment", i))
            .accessibility_role(Role::Article)
            .accessibility_label(format!("Experiment: {}", t.title));
        ui.scope_builder(card, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(&t.title);
                ui.label(&t.description);
                ui.horizontal(|ui| {
                    if ui.button("Set it up").clicked() {
                        actions.push(HelpAction::TrySetUp { entry_id: entry.front.id.clone(), index: i });
                    }
                    if active {
                        let side = match store.showing() {
                            AbSide::A => "A",
                            AbSide::B => "B",
                        };
                        let name = match store.showing() {
                            AbSide::B => "A/B: now hearing the experiment (B)",
                            AbSide::A => "A/B: now hearing your sound from before (A)",
                        };
                        let ab = ui.button(format!("A/B  {side}"));
                        ab.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
                        if ab.clicked() {
                            actions.push(HelpAction::TryToggle);
                        }
                        if ui.button("Play note").clicked() {
                            actions.push(HelpAction::TryPlay);
                        }
                        if ui.button("Undo").clicked() {
                            actions.push(HelpAction::TryUndo);
                        }
                    }
                });
            });
        });
    }
}
