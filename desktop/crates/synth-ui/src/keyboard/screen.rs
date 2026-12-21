//! The keyboard zone and its on-screen keyboard (plan R5.6; ports
//! `src/ui/keyboard/KeyboardZone.tsx` and `ScreenKeyboard.tsx`).
//!
//! The zone shows the "keyboard live" indicator, the notes playing, the octave and velocity
//! sliders, a help button and "All notes off", above an 88-key keyboard that scrolls to keep the
//! keys the laptop can reach in view. The keys play with the mouse or touch: a note on press,
//! a glissando when dragging across keys (the key left is released, the key entered plays), and
//! a release on button up or on leaving the keys. Held notes light up, whichever source holds
//! them. Like the shell, the zone owns no app state: it draws a [`KeyboardZoneModel`] and returns
//! [`KeyboardZoneAction`]s.

use egui::accesskit::Role;
use egui::scroll_area::ScrollSource;
use egui::{Align2, Color32, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use synth_core::contracts::events::{AppEvent, NoteSource};
use synth_core::contracts::time::Seconds;
use synth_core::keyboard::{
    BASE_PITCH, DEFAULT_DIMENSIONS, FULL_RANGE, KeyboardLayout, default_label, labels_for_octave,
    layout_keys, pitch_at,
};
use synth_core::params::ParamId;
use synth_core::pitch::note_name;

use crate::kit::{HelpButton, Slider};
use crate::theme;

/// What the zone draws, filled by the app from its stores.
#[derive(Debug, Clone, Default)]
pub struct KeyboardZoneModel {
    /// Pitches sounding from any source (`NotesStore::held`), lowest first.
    pub held: Vec<u8>,
    /// The last note played (`NotesStore::last`), shown when nothing is held.
    pub last: Option<u8>,
    pub octave: i32,
    pub velocity: u8,
    /// `AppStore::keyboard_live`.
    pub live: bool,
    /// Audio-clock time, stamped on the notes the on-screen keys play.
    pub now: Seconds,
}

/// What the user did in the zone. The app hands events to the bus and settings to `AppStore`.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyboardZoneAction {
    /// A note on or off from the on-screen keys (`NoteSource::Onscreen`), or a panic from
    /// "All notes off".
    Event(AppEvent),
    /// The octave or velocity slider moved: `AppStore::set_global(id, value)`.
    SetGlobal(ParamId, f64),
    /// A key was pressed with the mouse: a user gesture, so the app can start audio if it is off.
    Gesture,
}

/// The accessible name of the note readout.
pub const NOTE_READOUT_LABEL: &str = "Notes playing";
/// The accessible name of the on-screen keyboard.
pub const SCREEN_KEYBOARD_LABEL: &str =
    "On-screen piano keyboard. Click or touch keys to play, or use the computer keyboard.";

/// Draws the keyboard zone: controls row, then the on-screen keyboard.
pub fn keyboard_zone(ui: &mut Ui, model: &KeyboardZoneModel) -> Vec<KeyboardZoneAction> {
    let mut actions = Vec::new();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(theme::space::L, theme::space::M);
        live_indicator(ui, model.live);
        note_readout(ui, model);
        let mut octave = f64::from(model.octave);
        if ui.add(Slider::new(ParamId::KbdOctave, &mut octave).no_help()).changed() {
            actions.push(KeyboardZoneAction::SetGlobal(ParamId::KbdOctave, octave));
        }
        let mut velocity = f64::from(model.velocity);
        if ui.add(Slider::new(ParamId::KbdVelocity, &mut velocity).no_help()).changed() {
            actions.push(KeyboardZoneAction::SetGlobal(ParamId::KbdVelocity, velocity));
        }
        ui.add(HelpButton::new("keyboard", "Keyboard"));
        if ui.button("All notes off").clicked() {
            actions.push(KeyboardZoneAction::Event(AppEvent::Panic { audio_time: model.now }));
        }
    });
    actions.extend(screen_keyboard(ui, model));
    actions
}

fn live_indicator(ui: &mut Ui, live: bool) {
    let p = theme::palette(ui.ctx());
    let text = if live {
        "Keyboard live: play with your computer keys"
    } else {
        "Click the page to play with your computer keys"
    };
    let colour = if live { p.text } else { p.text_muted };
    let galley =
        ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(theme::font::LABEL), colour);
    let led = 9.0;
    let size = vec2(led + theme::space::S + galley.size().x, galley.size().y.max(led));
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(
        pos2(rect.min.x + led / 2.0, rect.center().y),
        led / 2.0,
        if live { p.accent } else { p.border },
    );
    painter.galley(
        pos2(rect.min.x + led + theme::space::S, rect.center().y - galley.size().y / 2.0),
        galley,
        colour,
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Status, true, text));
}

fn note_readout(ui: &mut Ui, model: &KeyboardZoneModel) {
    let text = if model.held.is_empty() {
        model.last.map_or_else(|| "–".to_owned(), |p| note_name(f64::from(p)))
    } else {
        model.held.iter().map(|&p| note_name(f64::from(p))).collect::<Vec<_>>().join(" ")
    };
    let p = theme::palette(ui.ctx());
    let galley = ui.painter().layout_no_wrap(text.clone(), FontId::monospace(theme::font::BODY), p.text);
    let size = vec2(galley.size().x.max(64.0), galley.size().y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().galley(rect.left_top(), galley, p.text);
    response.widget_info(|| WidgetInfo::labeled(Role::Status, true, NOTE_READOUT_LABEL));
    ui.ctx().accesskit_node_builder(response.id, |b| b.set_value(text));
}

/// What the mouse is doing on the keys, kept in egui memory between frames.
#[derive(Debug, Clone, Copy, Default)]
struct Gesture {
    /// The button went down on the keys and is still down.
    active: bool,
    /// The pitch the pointer is holding (`None` once it left the keys).
    pitch: Option<u8>,
    /// The octave the keyboard was last scrolled for.
    scrolled_for: Option<i32>,
    /// A scroll button asked for this offset.
    pending_offset: Option<f32>,
}

const SCROLL_STEP: f32 = 240.0;

/// The 88-key on-screen keyboard with scroll buttons. Returns its note events.
pub fn screen_keyboard(ui: &mut Ui, model: &KeyboardZoneModel) -> Vec<KeyboardZoneAction> {
    let layout = layout_keys(FULL_RANGE.0, FULL_RANGE.1, DEFAULT_DIMENSIONS);
    let id = ui.make_persistent_id("synth-ui::screen-keyboard");
    let mut g: Gesture = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut actions = Vec::new();
    // Keep the keys the laptop can reach in view as the octave changes; the scroll buttons move it
    // by a fixed step from the next frame.
    let mut force_offset = g.pending_offset.take();
    if g.scrolled_for != Some(model.octave) {
        let base = (i32::from(BASE_PITCH) + 12 * model.octave).clamp(0, 127) as u8;
        force_offset = Some((layout.x_of(base) - 24.0).max(0.0));
        g.scrolled_for = Some(model.octave);
    }

    ui.horizontal(|ui| {
        let left = ui.button("<");
        left.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Scroll keyboard left"));
        let right_w = 32.0;
        let width = (ui.available_width() - right_w).max(0.0);
        let mut offset = 0.0;
        ui.allocate_ui(vec2(width, layout.height + 12.0), |ui| {
            // A solid bar below the keys: a floating one would cover the bottom of the white keys.
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            let mut area = egui::ScrollArea::horizontal()
                .id_salt(id.with("scroll"))
                .scroll_source(ScrollSource::SCROLL_BAR | ScrollSource::MOUSE_WHEEL);
            if let Some(x) = force_offset {
                area = area.horizontal_scroll_offset(x);
            }
            let out = area.show(ui, |ui| keys(ui, id, &layout, model, &mut g, &mut actions));
            offset = out.inner_rect.min.x - out.inner.min.x;
        });
        let right = ui.button(">");
        right.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Scroll keyboard right"));
        if left.clicked() {
            g.pending_offset = Some((offset - SCROLL_STEP).max(0.0));
        } else if right.clicked() {
            g.pending_offset = Some(offset + SCROLL_STEP);
        }
    });
    if g.pending_offset.is_some() {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, g));
    actions
}

/// Draws the keys and runs the pointer gesture. Returns the keyboard's rectangle.
fn keys(
    ui: &mut Ui,
    id: Id,
    layout: &KeyboardLayout,
    model: &KeyboardZoneModel,
    g: &mut Gesture,
    actions: &mut Vec<KeyboardZoneAction>,
) -> Rect {
    let (rect, response) = ui.allocate_exact_size(vec2(layout.width, layout.height), Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(Role::Group, true, SCREEN_KEYBOARD_LABEL));

    // The gesture: press plays, dragging across keys is a glissando, leaving or letting go releases.
    let clip = ui.clip_rect();
    let (pos, primary_down) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
    let under =
        pos.filter(|p| clip.contains(*p)).and_then(|p| pitch_at(layout, p.x - rect.min.x, p.y - rect.min.y));
    let now = model.now;
    let start = |pitch: u8, actions: &mut Vec<KeyboardZoneAction>| {
        actions.push(KeyboardZoneAction::Gesture);
        actions.push(KeyboardZoneAction::Event(AppEvent::NoteOn {
            pitch,
            velocity: model.velocity,
            source: NoteSource::Onscreen,
            audio_time: now,
            track_id: None,
        }));
    };
    let end = |pitch: u8, actions: &mut Vec<KeyboardZoneAction>| {
        actions.push(KeyboardZoneAction::Event(AppEvent::NoteOff {
            pitch,
            source: NoteSource::Onscreen,
            audio_time: now,
            track_id: None,
        }));
    };
    if !g.active {
        if primary_down && response.is_pointer_button_down_on() {
            g.active = true;
            g.pitch = under;
            if let Some(p) = under {
                start(p, actions);
            }
        }
    } else if primary_down {
        if let Some(cur) = g.pitch
            && under != Some(cur)
        {
            end(cur, actions); // glissando: let go of the key we left…
            g.pitch = under;
            if let Some(p) = under {
                start(p, actions); // …and play the one we entered
            }
        }
    } else {
        if let Some(cur) = g.pitch.take() {
            end(cur, actions);
        }
        g.active = false;
    }

    // Drawing: whites, then blacks on top. Each key is an accessible button named by its note.
    let labels = labels_for_octave(model.octave, default_label);
    let p = theme::palette(ui.ctx());
    let held = |pitch: u8| model.held.binary_search(&pitch).is_ok();
    for black in [false, true] {
        for k in layout.keys.iter().filter(|k| k.black == black) {
            let r = Rect::from_min_size(rect.min + vec2(k.x, k.y), vec2(k.w, k.h));
            let key = ui.interact(r, id.with(("key", k.pitch)), Sense::hover());
            let down = held(k.pitch);
            key.widget_info(|| WidgetInfo::selected(Role::Button, true, down, note_name(f64::from(k.pitch))));
            if !ui.is_rect_visible(r) {
                continue;
            }
            let painter = ui.painter();
            let fill = match (black, down) {
                (false, false) => Color32::from_rgb(0xfd, 0xfd, 0xfb),
                (false, true) => p.accent_soft,
                (true, false) => Color32::from_rgb(0x1d, 0x1d, 0x1d),
                (true, true) => p.accent,
            };
            painter.rect(r, if black { 2 } else { 0 }, fill, Stroke::new(1.0, p.text), StrokeKind::Inside);
            if let Some(label) = labels.get(&k.pitch) {
                let colour = if black { Color32::from_gray(0xee) } else { Color32::from_gray(0x44) };
                painter.text(
                    pos2(r.center().x, r.max.y - 6.0),
                    Align2::CENTER_BOTTOM,
                    label,
                    FontId::proportional(10.0),
                    colour,
                );
            }
            if !black && k.pitch % 12 == 0 {
                painter.text(
                    pos2(r.center().x, r.max.y - 22.0),
                    Align2::CENTER_BOTTOM,
                    note_name(f64::from(k.pitch)),
                    FontId::proportional(9.0),
                    Color32::from_gray(0x77),
                );
            }
        }
    }
    rect
}
