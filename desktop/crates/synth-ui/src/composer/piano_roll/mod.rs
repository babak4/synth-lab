//! The piano roll (ports `src/ui/composer/piano-roll/`: `PianoRoll.tsx`, `draw.ts`,
//! `EditToolbar.tsx`, `StatusRegion.tsx`, `useAudition.ts`; plan R7.3, R7.4).
//!
//! The selected track's notes: pitch up the side, bars and beats along the top, other tracks as
//! ghost notes, the loop shaded and the playhead. Mouse: click an empty cell to add a note, drag to
//! draw a longer one, drag a note to move it, drag its right edge to resize, Alt bypasses snap, Shift
//! click or a box (select tool, or Shift in the draw tool) selects. Keys (while the grid has focus):
//! see [`HELP_TEXT`]. Every edit goes through `synth_state::piano_roll::PianoRollEdit`, which runs it
//! through the editor's history as one undo step. Messages go to a polite accesskit status line.
//!
//! # Wiring in the app
//!
//! The app owns one [`PianoRollState`] (it survives tab switches) and, each frame the Composition tab
//! is shown:
//!
//! ```ignore
//! let actions = piano_roll(ui, &mut editor, &mut piano_state, &PianoRollModel {
//!     playhead_tick: Some(transport.position()),
//! });
//! for a in actions {
//!     match a {
//!         // Same route as the on-screen keyboard: note events on the selected track's engine.
//!         PianoRollAction::Audition { pitch, on: true } => note_on(pitch, app.keyboard_velocity()),
//!         PianoRollAction::Audition { pitch, on: false } => note_off(pitch),
//!     }
//! }
//! ```
//!
//! `piano_roll` calls `editor.sync()` itself after each edit. When the tab is hidden, call
//! [`PianoRollState::release_all`] and send the note-offs it returns, so no audition note rings on.
//!
//! The keyboard player runs before the widgets and takes its note keys first. The piano roll takes
//! the arrows, Enter, Delete, Backspace, Escape, Page Up and Down, + - [ ] and its Ctrl or Cmd
//! shortcuts only while its grid has focus, so the player's unclaimed pass never sees them then.

mod draw;
#[cfg(test)]
mod tests;

pub use draw::{FrameStats, KEY_WIDTH, RULER_HEIGHT, css_colour, grid_size};

use egui::accesskit::{Live, Role};
use egui::{
    Button, Color32, Event, EventFilter, Key, Rect, Response, Sense, StrokeKind, Ui, Vec2, WidgetInfo, vec2,
};
use synth_core::contracts::Note;
use synth_core::piano_roll::edit_keys::{EditKeyContext, interpret_edit_key};
use synth_core::piano_roll::gesture::{dragged, row_at};
use synth_core::piano_roll::hit_test::hit_test;
use synth_core::piano_roll::input::{
    DeltaMode, KeyPress, Modifiers as PrModifiers, Wheel, interpret_key, interpret_wheel,
};
use synth_core::piano_roll::notes::NoteIndex;
use synth_core::piano_roll::snap::{
    DIVISIONS, Division, LengthChange, SNAP_OPTIONS, division_name, length_ticks, snap_id,
};
use synth_core::piano_roll::viewport::{Axis, ZOOM_STEP, content_ticks_for, x_to_tick, y_to_pitch};
use synth_state::Editor;
use synth_state::piano_roll::{PianoRollEdit, PianoRollView, Pointer, Tool};

use crate::theme::{self, FOCUS_RING_WIDTH};

/// How long a placed or transposed note sounds, in seconds (`PREVIEW_MS`).
pub const PREVIEW_SECONDS: f64 = 0.22;
/// Smallest height of the grid widget (ruler included).
pub const MIN_HEIGHT: f32 = 200.0;
/// Height used when the space below is unbounded (inside a vertical scroll area).
pub const DEFAULT_HEIGHT: f32 = 420.0;

/// Accessible description of the grid (the JS visually hidden help paragraph).
pub const HELP_TEXT: &str = "Editing: click an empty cell to add a note of the current length, drag to draw a longer one, drag a note to move it, \
drag its right edge to resize, hold Alt (Option on a Mac) to bypass snap, Shift click or drag a box to select. \
With notes selected: up and down arrows transpose, Shift for an octave, left and right arrows nudge by the snap step, \
Delete removes, Control or Command with D duplicates, C, X and V copy, cut and paste at the playhead, A selects all, Escape deselects. \
Keyboard entry: press Enter to place a cursor, arrow keys move it, Enter adds a note or selects the note under it, Escape finishes. \
With nothing selected and no cursor, arrow keys scroll, Page Up and Page Down scroll a page of pitches, plus and minus zoom time, \
left and right square brackets zoom pitch. Control and mouse wheel zooms time, \
Alt and mouse wheel zooms pitch, Shift and mouse wheel scrolls sideways.";

/// Accessible name of the status line.
pub const STATUS_LABEL: &str = "Piano roll status";

/// What the app supplies each frame besides the editor.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PianoRollModel {
    /// Transport position in ticks (playhead, paste target, first keyboard cursor); `None` hides the
    /// playhead and uses tick 0.
    pub playhead_tick: Option<f64>,
}

/// What the app must do after a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PianoRollAction {
    /// Start (`on`) or stop a note on the selected track's engine: a key in the piano column, or the
    /// short preview of a placed or moved note.
    Audition { pitch: u8, on: bool },
}

#[derive(Debug, Clone, Copy)]
struct Press {
    origin: egui::Pos2,
    moved: bool,
}

/// The cached note indexes, rebuilt only when the project changes.
#[derive(Debug, Default)]
struct IndexCache {
    key: Option<(u64, String)>,
    track: Option<NoteIndex>,
    others: Vec<(Color32, NoteIndex)>,
}

/// The piano roll's state: view and edit stores plus what the widget tracks between frames.
#[derive(Debug, Default)]
pub struct PianoRollState {
    pub view: PianoRollView,
    pub edit: PianoRollEdit,
    press: Option<Press>,
    /// Pitch held in the piano column.
    held: Option<u8>,
    /// The short preview sounding, and when it stops (egui input time).
    preview: Option<(u8, f64)>,
    seen_audition: u64,
    cache: IndexCache,
    last_frame: FrameStats,
    frames: u64,
}

impl PianoRollState {
    /// What the last frame drew.
    pub fn last_frame(&self) -> FrameStats {
        self.last_frame
    }

    /// Frames drawn so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Stops every audition note (call when the piano roll is hidden).
    pub fn release_all(&mut self) -> Vec<PianoRollAction> {
        let mut out = Vec::new();
        if let Some(pitch) = self.held.take() {
            out.push(PianoRollAction::Audition { pitch, on: false });
        }
        if let Some((pitch, _)) = self.preview.take() {
            out.push(PianoRollAction::Audition { pitch, on: false });
        }
        out
    }

    fn index(&mut self, editor: &Editor) {
        let key = (editor.project.project_revision(), editor.project.selected_track_id().to_owned());
        if self.cache.key.as_ref() == Some(&key) {
            return;
        }
        let project = editor.project.project();
        let selected = editor.project.selected_track();
        self.cache.track = Some(NoteIndex::new(&selected.notes));
        self.cache.others = project
            .tracks
            .iter()
            .filter(|t| t.id != selected.id)
            .map(|t| (css_colour(&t.colour), NoteIndex::new(&t.notes)))
            .collect();
        self.cache.key = Some(key);
    }
}

/// Draws the piano roll for the selected track, filling the space left (at least [`MIN_HEIGHT`];
/// [`DEFAULT_HEIGHT`] when the height is unbounded, as inside a scroll area).
pub fn piano_roll(
    ui: &mut Ui,
    editor: &mut Editor,
    state: &mut PianoRollState,
    model: &PianoRollModel,
) -> Vec<PianoRollAction> {
    let mut actions = Vec::new();
    state.edit.sync(&editor.project);
    ui.vertical(|ui| {
        view_toolbar(ui, editor, state);
        edit_toolbar(ui, &mut state.edit);
        let height = ui.available_height();
        let height = if height.is_finite() { height.max(MIN_HEIGHT) } else { DEFAULT_HEIGHT };
        let size = vec2(ui.available_width().max(KEY_WIDTH + 40.0), height);
        grid(ui, size, editor, state, model, &mut actions);
        status_line(ui, &state.edit);
    });
    audition_requests(ui, state, &mut actions);
    actions
}

fn named(response: &Response, role: Role, label: &str, selected: Option<bool>) {
    match selected {
        Some(on) => response.widget_info(|| WidgetInfo::selected(role, true, on, label)),
        None => response.widget_info(|| WidgetInfo::labeled(role, true, label)),
    }
}

fn button(ui: &mut Ui, text: &str, label: &str, tip: &str, selected: Option<bool>) -> bool {
    let response = ui.add(Button::new(text).selected(selected.unwrap_or(false))).on_hover_text(tip);
    named(&response, Role::Button, label, selected);
    response.clicked()
}

fn view_toolbar(ui: &mut Ui, editor: &Editor, state: &mut PianoRollState) {
    let track = editor.project.selected_track();
    ui.horizontal_wrapped(|ui| {
        let (r, painter) = ui.allocate_painter(vec2(10.0, 10.0), Sense::hover());
        painter.rect_filled(r.rect, 2.0, css_colour(&track.colour));
        ui.strong(&track.name);
        ui.separator();
        let view = &mut state.view;
        if button(ui, "Time -", "Zoom time out", "Zoom time out (-)", None) {
            view.zoom(Axis::X, 1.0 / ZOOM_STEP, None);
        }
        if button(ui, "Time +", "Zoom time in", "Zoom time in (+)", None) {
            view.zoom(Axis::X, ZOOM_STEP, None);
        }
        if button(ui, "Pitch -", "Zoom pitch out", "Zoom pitch out ([)", None) {
            view.zoom(Axis::Y, 1.0 / ZOOM_STEP, None);
        }
        if button(ui, "Pitch +", "Zoom pitch in", "Zoom pitch in (])", None) {
            view.zoom(Axis::Y, ZOOM_STEP, None);
        }
        if button(ui, "Fit to notes", "Fit to notes", "Fit the view to the notes (F)", None) {
            view.fit(&track.notes);
        }
        let ghost = view.ghost_notes();
        if button(ui, "Ghost notes", "Ghost notes", "Show the other tracks' notes faintly", Some(ghost)) {
            view.set_ghost_notes(!ghost);
        }
    });
}

fn short(d: Division) -> &'static str {
    match d {
        Division::Whole => "1/1",
        Division::Half => "1/2",
        Division::Quarter => "1/4",
        Division::Eighth => "1/8",
        Division::Sixteenth => "1/16",
        Division::ThirtySecond => "1/32",
    }
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn edit_toolbar(ui: &mut Ui, edit: &mut PianoRollEdit) {
    ui.horizontal_wrapped(|ui| {
        let draw = edit.tool == Tool::Draw;
        if button(ui, "Draw", "Draw", "Draw: click to add a note, drag to draw its length", Some(draw)) {
            edit.set_tool(Tool::Draw);
        }
        if button(ui, "Select", "Select", "Select: drag on empty space to select with a box", Some(!draw)) {
            edit.set_tool(Tool::Select);
        }
        ui.separator();
        let current = snap_id(edit.snap);
        let label = SNAP_OPTIONS.iter().find(|o| o.id == current).map_or("", |o| o.label);
        egui::ComboBox::from_label("Snap").selected_text(label).show_ui(ui, |ui| {
            for o in &SNAP_OPTIONS {
                if ui.selectable_label(o.id == current, o.label).clicked() {
                    edit.set_snap(o.setting);
                }
            }
        });
        ui.separator();
        for d in DIVISIONS {
            let name = division_name(d);
            let len =
                length_ticks(synth_core::piano_roll::snap::LengthSetting { division: d, ..edit.length });
            let label = format!("{} note ({})", capitalised(name), short(d));
            let tip = format!("{name} note ({len} ticks)");
            if button(ui, short(d), &label, &tip, Some(edit.length.division == d)) {
                edit.set_length(LengthChange { division: Some(d), ..Default::default() });
            }
        }
        let dotted = edit.length.dotted;
        if button(ui, "Dotted", "Dotted", "Dotted: one and a half times as long", Some(dotted)) {
            edit.set_length(LengthChange { dotted: Some(!dotted), ..Default::default() });
        }
        let triplet = edit.length.triplet;
        if button(ui, "Triplet", "Triplet", "Triplet: two thirds as long", Some(triplet)) {
            edit.set_length(LengthChange { triplet: Some(!triplet), ..Default::default() });
        }
        if !edit.selection.is_empty() {
            ui.weak(format!("{} selected", edit.selection.len()));
        }
    });
}

/// The polite live status line. An identical message twice in a row gets a zero-width space on
/// alternate messages, so a screen reader reads it again.
fn status_line(ui: &mut Ui, edit: &PianoRollEdit) {
    let mut text = edit.status.clone();
    if edit.status_seq % 2 == 1 {
        text.push('\u{200b}');
    }
    let response = ui.add(egui::Label::new(egui::RichText::new(edit.status.as_str()).weak().small()));
    response.widget_info(|| WidgetInfo::labeled(Role::Status, true, STATUS_LABEL));
    ui.ctx().accesskit_node_builder(response.id, |b| {
        b.set_live(Live::Polite);
        b.set_value(text);
    });
}

/// Mouse and key modifiers in the core's shape (`meta` is Cmd).
fn pr_mods(m: egui::Modifiers) -> PrModifiers {
    PrModifiers { ctrl: m.ctrl || (m.command && !m.mac_cmd), meta: m.mac_cmd, shift: m.shift, alt: m.alt }
}

/// The DOM `KeyboardEvent.key` name the core's key maps expect, for the keys the piano roll uses.
fn dom_key(key: Key, shift: bool) -> Option<&'static str> {
    Some(match key {
        Key::ArrowUp => "ArrowUp",
        Key::ArrowDown => "ArrowDown",
        Key::ArrowLeft => "ArrowLeft",
        Key::ArrowRight => "ArrowRight",
        Key::Enter => "Enter",
        Key::Escape => "Escape",
        Key::Delete => "Delete",
        Key::Backspace => "Backspace",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Plus => "+",
        Key::Equals => {
            if shift {
                "+"
            } else {
                "="
            }
        }
        Key::Minus => "-",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::A => "a",
        Key::C => "c",
        Key::D => "d",
        Key::F => "f",
        Key::V => "v",
        Key::X => "x",
        _ => return None,
    })
}

#[allow(clippy::too_many_lines)]
fn grid(
    ui: &mut Ui,
    size: Vec2,
    editor: &mut Editor,
    state: &mut PianoRollState,
    model: &PianoRollModel,
    actions: &mut Vec<PianoRollAction>,
) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let rect: Rect = rect;
    let track = editor.project.selected_track();
    let count = track.notes.len();
    let name =
        format!("Piano roll grid for {}, {count} {}", track.name, if count == 1 { "note" } else { "notes" });
    response.widget_info(|| WidgetInfo::labeled(Role::Group, true, &name));
    ui.ctx().accesskit_node_builder(response.id, |b| b.set_description(HELP_TEXT));

    // Bounds.
    let project = editor.project.project();
    let farthest = track.notes.iter().map(|n| n.start.0 + n.duration.0).max().unwrap_or(0);
    state.view.set_content_ticks(content_ticks_for(project.length_bars, project.time_signature, farthest));
    state.view.set_size(grid_size(rect.width(), rect.height()));
    let playhead = model.playhead_tick.unwrap_or(0.0);

    // ---- keys (only while focused) ----
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, tab: false },
            );
        });
        let events = ui.input(|i| i.events.clone());
        for e in events {
            // On the desktop Cmd (or Ctrl) with C, X or V arrives as a clipboard event, from the
            // platform or from a native Edit menu, and never as a key press. The roll keeps its own
            // clip, so the text of a paste is not used.
            let (key, modifiers) = match e {
                Event::Key { key, pressed: true, modifiers, .. } => (key, modifiers),
                Event::Copy => (Key::C, egui::Modifiers::COMMAND),
                Event::Cut => (Key::X, egui::Modifiers::COMMAND),
                Event::Paste(_) => (Key::V, egui::Modifiers::COMMAND),
                _ => continue,
            };
            let Some(name) = dom_key(key, modifiers.shift) else { continue };
            let press = KeyPress { key: name, mods: pr_mods(modifiers) };
            let mut handled = false;
            if key == Key::Escape && state.press.is_some() && state.edit.cancel_gesture() {
                state.press = None;
                handled = true;
            } else {
                let ctx = EditKeyContext {
                    has_selection: !state.edit.selection.is_empty(),
                    cursor_active: state.edit.cursor.is_some(),
                };
                if let Some(action) = interpret_edit_key(&press, ctx) {
                    state.edit.run_action(action, editor, &mut state.view, playhead);
                    handled = true;
                } else if let Some(action) = interpret_key(&press, state.view.size()) {
                    let notes = editor.project.selected_track().notes.clone();
                    state.view.apply(action, &notes, None);
                    handled = true;
                }
            }
            if handled {
                ui.input_mut(|i| {
                    i.events.retain(|ev| {
                        *ev != e
                            && !matches!(ev, Event::Key { key: k, modifiers: m, .. } if *k == key && *m == modifiers)
                    });
                });
            }
        }
    }

    // ---- wheel ----
    if response.hovered() {
        let wheels: Vec<(egui::MouseWheelUnit, Vec2, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::MouseWheel { unit, delta, modifiers, .. } => Some((*unit, *delta, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        let pointer = ui.input(|i| i.pointer.hover_pos());
        for (unit, delta, modifiers) in wheels {
            let delta_mode = match unit {
                egui::MouseWheelUnit::Point => DeltaMode::Pixel,
                egui::MouseWheelUnit::Line => DeltaMode::Line,
                egui::MouseWheelUnit::Page => DeltaMode::Page,
            };
            let wheel = Wheel {
                delta_x: -f64::from(delta.x),
                delta_y: -f64::from(delta.y),
                delta_mode,
                mods: pr_mods(modifiers),
            };
            if let Some(action) = interpret_wheel(&wheel, state.view.size()) {
                let anchor = pointer.map(|p| {
                    (
                        f64::from((p.x - rect.left() - KEY_WIDTH).max(0.0)),
                        f64::from((p.y - rect.top() - RULER_HEIGHT).max(0.0)),
                    )
                });
                let notes = editor.project.selected_track().notes.clone();
                state.view.apply(action, &notes, anchor);
            }
        }
        // Keep the tab body from scrolling under the roll.
        ui.input_mut(|i| {
            i.smooth_scroll_delta = Vec2::ZERO;
        });
    }

    // ---- pointer ----
    let (pos, pressed, down, released, mods) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.modifiers,
        )
    });
    let to_pointer = |vp: &synth_core::piano_roll::viewport::Viewport, p: egui::Pos2| {
        let x = f64::from(p.x - rect.left() - KEY_WIDTH);
        let y = f64::from(p.y - rect.top() - RULER_HEIGHT);
        Pointer {
            tick: x_to_tick(vp, x),
            pitch: y_to_pitch(vp, y),
            row: row_at(y, vp.scroll_y, vp.row_height),
            alt: mods.alt,
            shift: mods.shift,
        }
    };
    let grid_rect = Rect::from_min_max(rect.min + vec2(KEY_WIDTH, RULER_HEIGHT), rect.max);
    let key_rect =
        Rect::from_min_max(rect.min + vec2(0.0, RULER_HEIGHT), rect.min + vec2(KEY_WIDTH, rect.height()));
    let key_pitch = |vp: &synth_core::piano_roll::viewport::Viewport, p: egui::Pos2| {
        y_to_pitch(vp, f64::from(p.y.clamp(key_rect.top(), key_rect.bottom()) - key_rect.top()))
    };

    if pressed
        && let Some(p) = pos
        && response.contains_pointer()
    {
        response.request_focus();
        let vp = state.view.viewport();
        if key_rect.contains(p) {
            let pitch = key_pitch(&vp, p);
            state.held = Some(pitch);
            actions.push(PianoRollAction::Audition { pitch, on: true });
        } else if grid_rect.contains(p) {
            state.press = Some(Press { origin: p, moved: false });
            if state.index_ready(editor) {
                let x = f64::from(p.x - grid_rect.left());
                let y = f64::from(p.y - grid_rect.top());
                let hit = state
                    .cache
                    .track
                    .as_ref()
                    .and_then(|idx| hit_test(idx, &vp, x, y))
                    .map(|h| (h.note.id.clone(), h.zone));
                state.edit.press(editor, hit.as_ref().map(|(id, z)| (id.as_str(), *z)), to_pointer(&vp, p));
            }
        }
    } else if let Some(p) = pos {
        let vp = state.view.viewport();
        if let Some(held) = state.held
            && down
        {
            let pitch = key_pitch(&vp, p);
            if pitch != held {
                actions.push(PianoRollAction::Audition { pitch: held, on: false });
                actions.push(PianoRollAction::Audition { pitch, on: true });
                state.held = Some(pitch);
            }
        }
        if let Some(pr) = &mut state.press
            && (down || released)
        {
            pr.moved |= dragged(f64::from(p.x - pr.origin.x), f64::from(p.y - pr.origin.y));
            let moved = pr.moved;
            state.edit.drag(editor, to_pointer(&vp, p), moved);
        }
    }
    if released || !down {
        if let Some(pitch) = state.held.take() {
            actions.push(PianoRollAction::Audition { pitch, on: false });
        }
        if state.press.take().is_some() {
            state.edit.release(editor);
        }
    }
    if state.press.is_some() || state.held.is_some() {
        ui.ctx().request_repaint();
    }

    // ---- hover cursor ----
    if state.press.is_none()
        && let Some(p) = ui.input(|i| i.pointer.hover_pos())
        && response.hovered()
        && grid_rect.contains(p)
        && state.index_ready(editor)
    {
        let vp = state.view.viewport();
        let hit = state.cache.track.as_ref().and_then(|idx| {
            hit_test(idx, &vp, f64::from(p.x - grid_rect.left()), f64::from(p.y - grid_rect.top()))
                .map(|h| h.zone)
        });
        let icon = match hit {
            Some(synth_core::piano_roll::hit_test::HitZone::Resize) => egui::CursorIcon::ResizeHorizontal,
            Some(synth_core::piano_roll::hit_test::HitZone::Body) => egui::CursorIcon::Grab,
            None if state.edit.tool == Tool::Draw => egui::CursorIcon::Crosshair,
            None => egui::CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    }

    // ---- paint ----
    state.index_ready(editor);
    let p = theme::palette(ui.ctx());
    let project = editor.project.project();
    let track = editor.project.selected_track();
    let preview = state.edit.preview.as_ref().filter(|pv| pv.track_id == track.id);
    let preview_index = preview.and_then(|pv| pv.notes.as_deref()).map(NoteIndex::new);
    let empty = NoteIndex::new(&[] as &[Note]);
    let notes = preview_index.as_ref().or(state.cache.track.as_ref()).unwrap_or(&empty);
    let selection: std::collections::HashSet<&str> =
        state.edit.selection.iter().map(String::as_str).collect();
    let is_selected = |id: &str| selection.contains(id);
    let scene = draw::Scene {
        project,
        track,
        notes,
        others: &state.cache.others,
        ghost: state.view.ghost_notes(),
        viewport: state.view.viewport(),
        content_ticks: state.view.content_ticks(),
        playhead_tick: model.playhead_tick,
        is_selected: &is_selected,
        sel_box: preview.and_then(|pv| pv.sel_box),
        cursor: state.edit.cursor.map(|c| (c.tick, c.pitch, length_ticks(state.edit.length))),
    };
    let painter = ui.painter_at(rect);
    state.last_frame = draw::paint(&painter, rect, p, &scene);
    state.frames += 1;
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            2.0,
            egui::Stroke::new(FOCUS_RING_WIDTH, p.focus),
            StrokeKind::Outside,
        );
    }
}

impl PianoRollState {
    /// Brings the note indexes up to date; always true (kept as a bool for use in conditions).
    fn index_ready(&mut self, editor: &Editor) -> bool {
        self.index(editor);
        true
    }
}

/// Turns new audition requests from the edit state into short previews, and ends a preview whose
/// time is up.
fn audition_requests(ui: &Ui, state: &mut PianoRollState, actions: &mut Vec<PianoRollAction>) {
    let now = ui.input(|i| i.time);
    if let Some(a) = state.edit.audition
        && a.seq != state.seen_audition
    {
        state.seen_audition = a.seq;
        if let Some((pitch, _)) = state.preview.take() {
            actions.push(PianoRollAction::Audition { pitch, on: false });
        }
        actions.push(PianoRollAction::Audition { pitch: a.pitch, on: true });
        state.preview = Some((a.pitch, now + PREVIEW_SECONDS));
    }
    if let Some((pitch, until)) = state.preview {
        if now >= until {
            state.preview = None;
            actions.push(PianoRollAction::Audition { pitch, on: false });
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(until - now));
        }
    }
}
