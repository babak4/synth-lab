//! Piano-roll view and editing state (ports `src/state/piano-roll-view.ts` and
//! `src/state/piano-roll-edit.ts`, plan T5.3a, T5.3b, R7.3, R7.4).
//!
//! [`PianoRollView`] is the scroll, zoom, grid size and ghost-note toggle: never part of the project and
//! never undoable. [`PianoRollEdit`] is the editing UI state: tool, snap, note length, selection,
//! clipboard, keyboard cursor, the drag in progress and the text of the polite status line.
//!
//! The project only ever changes through one path, `commit`, which runs a note diff through the shared
//! undo stack (`editor.history`) as one step targeted at the selected track, then calls
//! [`Editor::sync`]. A drag never touches the project until it is released: while it lasts,
//! [`PianoRollEdit::preview`] holds the whole track as it would be, and the UI draws that. A change to
//! the project underneath (undo, a new project) drops the drag; [`PianoRollEdit::sync`] also keeps the
//! selection to notes that still exist on the selected track. Call it once a frame (the widget does).
//!
//! Where the TS store emitted an audition request, [`PianoRollEdit::audition`] changes its `seq`; the
//! UI plays the pitch briefly when it sees a new `seq`. All rules come from `synth_core::piano_roll`.

use std::collections::HashSet;

use synth_core::contracts::{Note, Project, Ticks, new_id};
use synth_core::history::Command;
use synth_core::piano_roll::describe::{count_notes, describe_note, describe_position, plural};
use synth_core::piano_roll::edit_keys::EditAction;
use synth_core::piano_roll::edit_ops::{
    Clip, add_note, delete_notes, duplicate_notes, make_clip, nudge_notes, paste_clip, transpose_notes,
};
use synth_core::piano_roll::gesture::{
    Box as SelBox, MoveStart, ResizeStart, click_duration, draw_start, drawn_duration, make_box, move_deltas,
    moved_notes, notes_in_box, resize_delta, resized_notes,
};
use synth_core::piano_roll::grid::beat_ticks;
use synth_core::piano_roll::hit_test::HitZone;
use synth_core::piano_roll::input::ViewAction;
use synth_core::piano_roll::overlap::{
    DEFAULT_VELOCITY, NoteDiff, NoteEdit, apply_diff, apply_edit, diff_notes, edit_limit, note_end,
};
use synth_core::piano_roll::snap::{
    DEFAULT_LENGTH, DEFAULT_SNAP, LengthChange, LengthSetting, SnapSetting, describe_length, grid_step,
    length_ticks, snap_floor, snap_round, snap_ticks, step_for, with_length,
};
use synth_core::piano_roll::viewport::{
    Axis, REVEAL_MARGIN_PX, Size, Viewport, clamp_viewport, default_viewport, fit_to_notes, reveal_cell,
    scroll_by, y_to_pitch, zoom_axis,
};
use synth_core::pitch::note_name;
use synth_core::transport::song_end_tick;

use crate::{Editor, ProjectStore};

// ---- view ----------------------------------------------------------------------------------------

const INITIAL_CONTENT: f64 = 8.0 * 3840.0;

/// Scroll, zoom, grid size and the ghost-note toggle. Survives switching tabs (the app owns it).
#[derive(Debug, Clone, PartialEq)]
pub struct PianoRollView {
    viewport: Viewport,
    size: Size,
    content_ticks: f64,
    ghost_notes: bool,
    /// Until the first real layout there is nothing to centre on.
    placed: bool,
    revision: u64,
}

impl Default for PianoRollView {
    fn default() -> Self {
        PianoRollView {
            viewport: Viewport { scroll_tick: 0.0, scroll_y: 0.0, px_per_tick: 0.1, row_height: 16.0 },
            size: Size::default(),
            content_ticks: INITIAL_CONTENT,
            ghost_notes: true,
            placed: false,
            revision: 0,
        }
    }
}

impl PianoRollView {
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The grid area in logical pixels; 0 × 0 until the widget has been laid out.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Length of the scrollable timeline in ticks.
    pub fn content_ticks(&self) -> f64 {
        self.content_ticks
    }

    /// Whether the other tracks' notes are drawn faintly.
    pub fn ghost_notes(&self) -> bool {
        self.ghost_notes
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn update(&mut self, next: Viewport) {
        if next != self.viewport {
            self.viewport = next;
            self.revision += 1;
        }
    }

    /// The first non-empty size places the default view; later sizes keep the view, clamped.
    pub fn set_size(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.revision += 1;
        if !self.placed && size.width > 0.0 && size.height > 0.0 {
            self.placed = true;
            self.viewport = default_viewport(size, self.content_ticks);
        } else {
            self.viewport = clamp_viewport(self.viewport, size, self.content_ticks);
        }
    }

    pub fn set_content_ticks(&mut self, ticks: f64) {
        if ticks == self.content_ticks {
            return;
        }
        self.content_ticks = ticks;
        self.revision += 1;
        self.viewport = clamp_viewport(self.viewport, self.size, ticks);
    }

    pub fn set_ghost_notes(&mut self, on: bool) {
        if on != self.ghost_notes {
            self.ghost_notes = on;
            self.revision += 1;
        }
    }

    pub fn scroll_by(&mut self, dx: f64, dy: f64) {
        self.update(scroll_by(self.viewport, dx, dy, self.size, self.content_ticks));
    }

    /// Scale one axis; `anchor` is in grid-area pixels (default: the centre).
    pub fn zoom(&mut self, axis: Axis, factor: f64, anchor: Option<(f64, f64)>) {
        self.update(zoom_axis(self.viewport, axis, factor, self.size, self.content_ticks, anchor));
    }

    pub fn fit(&mut self, notes: &[Note]) {
        self.update(fit_to_notes(notes, self.size, self.content_ticks));
    }

    /// Scroll the least amount that shows this cell (the keyboard cursor).
    pub fn reveal(&mut self, tick: f64, pitch: f64) {
        self.update(reveal_cell(self.viewport, tick, pitch, self.size, self.content_ticks, REVEAL_MARGIN_PX));
    }

    /// Apply a decoded wheel or key action.
    pub fn apply(&mut self, action: ViewAction, notes: &[Note], anchor: Option<(f64, f64)>) {
        match action {
            ViewAction::Scroll { dx, dy } => self.scroll_by(dx, dy),
            ViewAction::Zoom { axis, factor } => self.zoom(axis, factor, anchor),
            ViewAction::Fit => self.fit(notes),
        }
    }

    pub fn reset(&mut self) {
        self.update(default_viewport(self.size, self.content_ticks));
    }
}

// ---- editing -------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Draw,
    Select,
}

/// Where the pointer is, in music (converted from pixels by the widget).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    pub tick: f64,
    pub pitch: u8,
    /// Fractional pitch row (pitch p covers [p, p+1)); used by the selection box.
    pub row: f64,
    pub alt: bool,
    pub shift: bool,
}

impl Pointer {
    /// A pointer in the middle of `pitch`'s row with no modifiers.
    pub fn at(tick: f64, pitch: u8) -> Self {
        Pointer { tick, pitch, row: f64::from(pitch) + 0.5, alt: false, shift: false }
    }
}

/// The keyboard-entry cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub tick: u64,
    pub pitch: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Move,
    Resize,
    Draw,
    Box,
}

/// What to draw instead of the stored notes while a drag is in progress.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub kind: PreviewKind,
    pub track_id: String,
    /// The selected track's notes as they would be if the drag ended now (`None` for a box).
    pub notes: Option<Vec<Note>>,
    pub sel_box: Option<SelBox>,
}

/// A request to play `pitch` briefly; a new `seq` means a new request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audition {
    pub pitch: u8,
    pub seq: u64,
}

#[derive(Debug, Clone)]
enum Gesture {
    Move {
        origin: Vec<Note>,
        start: MoveStart,
        id: String,
        collapse: bool,
        toggle_off: bool,
        moved: bool,
        last_pitch: i32,
        key: Option<(i64, i32)>,
    },
    Resize {
        origin: Vec<Note>,
        start: ResizeStart,
        moved: bool,
        key: Option<i64>,
    },
    Draw {
        origin: Vec<Note>,
        id: String,
        tick: Ticks,
        pitch: u8,
        moved: bool,
        key: Option<u64>,
    },
    Box {
        origin: Vec<Note>,
        tick: f64,
        row: f64,
        before: Vec<String>,
        base: Vec<String>,
        shift: bool,
        moved: bool,
    },
}

impl Gesture {
    fn origin(&self) -> &[Note] {
        match self {
            Gesture::Move { origin, .. }
            | Gesture::Resize { origin, .. }
            | Gesture::Draw { origin, .. }
            | Gesture::Box { origin, .. } => origin,
        }
    }

    fn moved(&self) -> bool {
        match self {
            Gesture::Move { moved, .. }
            | Gesture::Resize { moved, .. }
            | Gesture::Draw { moved, .. }
            | Gesture::Box { moved, .. } => *moved,
        }
    }

    fn moved_mut(&mut self) -> &mut bool {
        match self {
            Gesture::Move { moved, .. }
            | Gesture::Resize { moved, .. }
            | Gesture::Draw { moved, .. }
            | Gesture::Box { moved, .. } => moved,
        }
    }
}

/// The piano roll's editing state. Fields the UI only reads are public; change them through methods.
#[derive(Debug, Clone)]
pub struct PianoRollEdit {
    pub tool: Tool,
    pub snap: SnapSetting,
    pub length: LengthSetting,
    /// Ids of the selected notes (all on the selected track).
    pub selection: Vec<String>,
    pub clipboard: Option<Clip>,
    /// Keyboard-entry cursor; `None` while keyboard entry is off.
    pub cursor: Option<Cursor>,
    pub preview: Option<Preview>,
    /// Text for the polite live status line; `status_seq` moves with every message.
    pub status: String,
    pub status_seq: u64,
    pub audition: Option<Audition>,
    gesture: Option<Gesture>,
    seen: Option<(u64, String)>,
}

impl Default for PianoRollEdit {
    fn default() -> Self {
        PianoRollEdit {
            tool: Tool::Draw,
            snap: DEFAULT_SNAP,
            length: DEFAULT_LENGTH,
            selection: Vec::new(),
            clipboard: None,
            cursor: None,
            preview: None,
            status: String::new(),
            status_seq: 0,
            audition: None,
            gesture: None,
            seen: None,
        }
    }
}

fn ids_of<'a>(notes: impl IntoIterator<Item = &'a Note>) -> Vec<String> {
    notes.into_iter().map(|n| n.id.clone()).collect()
}

fn song_ticks(p: &Project) -> Ticks {
    song_end_tick(p.length_bars, p.time_signature)
}

fn apply_to_track(p: &mut Project, track_id: &str, d: &NoteDiff) {
    if let Some(t) = p.tracks.iter_mut().find(|t| t.id == track_id) {
        t.notes = apply_diff(&t.notes, d);
    }
}

fn note_id() -> String {
    new_id("note")
}

impl PianoRollEdit {
    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
    }

    pub fn set_snap(&mut self, snap: SnapSetting) {
        self.snap = snap;
    }

    pub fn set_length(&mut self, change: LengthChange) {
        self.length = with_length(self.length, change);
    }

    pub fn set_selection<S: AsRef<str>>(&mut self, ids: &[S]) {
        let mut seen = HashSet::new();
        self.selection =
            ids.iter().map(|s| s.as_ref().to_owned()).filter(|id| seen.insert(id.clone())).collect();
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    pub fn announce(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.status_seq += 1;
    }

    fn audition_pitch(&mut self, pitch: u8) {
        let seq = self.audition.map_or(0, |a| a.seq) + 1;
        self.audition = Some(Audition { pitch, seq });
    }

    pub fn is_dragging(&self) -> bool {
        self.gesture.as_ref().is_some_and(Gesture::moved)
    }

    /// Whether a press is in progress (moved or not).
    pub fn has_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    /// Keeps the selection to notes on the selected track and drops a drag the project moved out from
    /// under (the TS store's subscription). Cheap when nothing changed.
    pub fn sync(&mut self, project: &ProjectStore) {
        let rev = project.project_revision();
        let track = project.selected_track();
        if self.seen.as_ref().is_some_and(|(r, id)| *r == rev && *id == track.id) {
            return;
        }
        let switched = self.seen.as_ref().is_some_and(|(_, id)| *id != track.id);
        let generation_changed = self.seen.is_some();
        if let Some(g) = &self.gesture
            && generation_changed
            && (switched || g.origin() != track.notes.as_slice())
        {
            self.gesture = None;
            self.preview = None;
        }
        self.seen = Some((rev, track.id.clone()));
        if self.selection.is_empty() {
            return;
        }
        let have: HashSet<&str> = track.notes.iter().map(|n| n.id.as_str()).collect();
        self.selection.retain(|id| have.contains(id.as_str()));
    }

    /// The one way notes change: a diff run through the undo stack as one step. False when nothing changed.
    fn commit(
        &mut self,
        editor: &mut Editor,
        label: String,
        next: &[Note],
        coalesce: Option<String>,
        select: Option<Vec<String>>,
    ) -> bool {
        editor.sync();
        let track = editor.project.selected_track();
        let Some(diff) = diff_notes(&track.notes, next) else { return false };
        let track_id = track.id.clone();
        let inverse = diff.clone().inverted();
        let (undo_id, redo_id) = (track_id.clone(), track_id.clone());
        let mut cmd = Command::from_fns(
            label,
            move |p: &mut Project| apply_to_track(p, &undo_id, &inverse),
            move |p: &mut Project| apply_to_track(p, &redo_id, &diff),
        )
        .with_target(track_id);
        if let Some(key) = coalesce {
            cmd = cmd.coalesce(key);
        }
        let history = editor.history.history_mut();
        editor.project.edit(|p| history.execute(p, cmd));
        editor.sync();
        self.sync(&editor.project);
        if let Some(sel) = select {
            self.selection = sel;
        }
        true
    }

    fn selected_notes<'a>(&self, notes: &'a [Note]) -> Vec<&'a Note> {
        let ids: HashSet<&str> = self.selection.iter().map(String::as_str).collect();
        notes.iter().filter(|n| ids.contains(n.id.as_str())).collect()
    }

    /// A key naming this selection, so repeated key presses on the same notes merge into one step.
    fn selection_key(&self, kind: &str) -> String {
        let mut ids = self.selection.clone();
        ids.sort();
        format!("{kind}:{}", ids.join(","))
    }

    fn cursor_note_at(notes: &[Note], c: Cursor) -> Option<&Note> {
        notes.iter().find(|n| n.pitch == c.pitch && n.start.0 <= c.tick && c.tick < note_end(n).0)
    }

    fn describe_cursor(p: &Project, notes: &[Note], c: Cursor) -> String {
        let here = Self::cursor_note_at(notes, c).is_some();
        format!(
            "{}, {}{}",
            note_name(f64::from(c.pitch)),
            describe_position(Ticks(c.tick), p.time_signature),
            if here { ", note here" } else { "" }
        )
    }

    fn place_cursor(&mut self, editor: &Editor, view: &mut PianoRollView, c: Cursor) {
        self.cursor = Some(c);
        view.reveal(c.tick as f64, f64::from(c.pitch));
        let p = editor.project.project();
        let text = Self::describe_cursor(p, &editor.project.selected_track().notes, c);
        self.announce(text);
    }

    fn set_preview(
        &mut self,
        editor: &Editor,
        kind: PreviewKind,
        notes: Option<Vec<Note>>,
        b: Option<SelBox>,
    ) {
        let track_id = editor.project.selected_track_id().to_owned();
        self.preview = Some(Preview { kind, track_id, notes, sel_box: b });
    }

    pub fn select_all(&mut self, editor: &Editor) {
        self.selection = ids_of(&editor.project.selected_track().notes);
        let n = self.selection.len();
        self.announce(if n == 0 {
            "No notes to select".to_owned()
        } else {
            format!("Selected all {}", count_notes(n))
        });
    }

    // ---- pointer gestures --------------------------------------------------------------------

    /// Pointer down. `hit` is the note under the pointer and which part of it (`None`: empty grid).
    pub fn press(&mut self, editor: &mut Editor, hit: Option<(&str, HitZone)>, p: Pointer) {
        self.sync(&editor.project);
        self.gesture = None;
        let project = editor.project.project();
        let song = song_ticks(project);
        let origin = editor.project.selected_track().notes.clone();

        if let Some((hit_id, zone)) = hit {
            let Some(note) = origin.iter().find(|n| n.id == hit_id).cloned() else { return };
            let was_selected = self.selection.iter().any(|id| id == hit_id);
            if p.shift {
                if !was_selected {
                    self.selection.push(hit_id.to_owned());
                }
            } else if !was_selected {
                self.selection = vec![hit_id.to_owned()];
            }
            let ids: HashSet<&str> = self.selection.iter().map(String::as_str).collect();
            let originals: Vec<Note> =
                origin.iter().filter(|n| ids.contains(n.id.as_str())).cloned().collect();
            let limit = edit_limit(song, &originals);
            self.gesture = Some(match zone {
                HitZone::Resize => Gesture::Resize {
                    start: ResizeStart { originals, anchor: note, grab_tick: p.tick, limit },
                    origin,
                    moved: false,
                    key: None,
                },
                HitZone::Body => Gesture::Move {
                    last_pitch: i32::from(note.pitch),
                    start: MoveStart {
                        originals,
                        anchor: note,
                        grab_tick: p.tick,
                        grab_pitch: i32::from(p.pitch),
                        limit,
                    },
                    origin,
                    id: hit_id.to_owned(),
                    collapse: !p.shift && was_selected,
                    toggle_off: p.shift && was_selected,
                    moved: false,
                    key: None,
                },
            });
            return;
        }

        self.gesture = Some(if self.tool == Tool::Draw && !p.shift {
            Gesture::Draw {
                origin,
                id: note_id(),
                tick: draw_start(p.tick, step_for(self.snap, p.alt)),
                pitch: p.pitch,
                moved: false,
                key: None,
            }
        } else {
            Gesture::Box {
                origin,
                tick: p.tick,
                row: p.row,
                before: self.selection.clone(),
                base: if p.shift { self.selection.clone() } else { Vec::new() },
                shift: p.shift,
                moved: false,
            }
        });
    }

    /// Pointer moved while down. `moved`: the pointer has travelled far enough to count as a drag.
    pub fn drag(&mut self, editor: &mut Editor, p: Pointer, moved: bool) {
        self.sync(&editor.project);
        let Some(mut g) = self.gesture.take() else { return };
        *g.moved_mut() |= moved;
        if g.moved() {
            self.drag_gesture(editor, &mut g, p);
        }
        self.gesture = Some(g);
    }

    fn drag_gesture(&mut self, editor: &Editor, g: &mut Gesture, p: Pointer) {
        let step = step_for(self.snap, p.alt);
        let song = song_ticks(editor.project.project());
        match g {
            Gesture::Move { origin, start, key, last_pitch, .. } => {
                let d = move_deltas(start, p.tick, i32::from(p.pitch), step);
                if *key == Some((d.d_tick, d.d_pitch)) {
                    return;
                }
                *key = Some((d.d_tick, d.d_pitch));
                let notes = apply_edit(
                    origin,
                    &NoteEdit { remove: vec![], upsert: moved_notes(start, d), limit: start.limit },
                );
                self.set_preview(editor, PreviewKind::Move, Some(notes), None);
                let pitch = i32::from(start.anchor.pitch) + d.d_pitch;
                if pitch != *last_pitch {
                    *last_pitch = pitch;
                    self.audition_pitch(pitch.clamp(0, 127) as u8);
                }
            }
            Gesture::Resize { origin, start, key, .. } => {
                let d = resize_delta(start, p.tick, step);
                if *key == Some(d) {
                    return;
                }
                *key = Some(d);
                let notes = apply_edit(
                    origin,
                    &NoteEdit { remove: vec![], upsert: resized_notes(start, d), limit: start.limit },
                );
                self.set_preview(editor, PreviewKind::Resize, Some(notes), None);
            }
            Gesture::Draw { origin, id, tick, pitch, key, .. } => {
                let duration = drawn_duration(*tick, p.tick, step, song);
                if *key == Some(duration.0) {
                    return;
                }
                *key = Some(duration.0);
                if *tick >= song {
                    return;
                }
                let note = Note {
                    id: id.clone(),
                    pitch: *pitch,
                    start: *tick,
                    duration,
                    velocity: DEFAULT_VELOCITY,
                };
                let notes = apply_edit(origin, &NoteEdit { remove: vec![], upsert: vec![note], limit: song });
                self.set_preview(editor, PreviewKind::Draw, Some(notes), None);
            }
            Gesture::Box { origin, tick, row, base, shift, .. } => {
                let b = make_box(*tick, *row, p.tick, p.row);
                let hits = ids_of(notes_in_box(origin, &b));
                if *shift {
                    let mut all = base.clone();
                    all.extend(hits);
                    self.set_selection(&all);
                } else {
                    self.selection = hits;
                }
                self.set_preview(editor, PreviewKind::Box, None, Some(b));
            }
        }
    }

    /// Pointer up: commits a drag as one undo step, or treats a press without a drag as a click.
    pub fn release(&mut self, editor: &mut Editor) {
        self.sync(&editor.project);
        let Some(g) = self.gesture.take() else { return };
        let pv = self.preview.take();
        let project = editor.project.project();
        let sig = project.time_signature;
        let song = song_ticks(project);

        if !g.moved() {
            match g {
                Gesture::Move { id, collapse, toggle_off, .. } => {
                    if collapse {
                        self.selection = vec![id];
                    } else if toggle_off {
                        self.selection.retain(|s| *s != id);
                    }
                }
                Gesture::Draw { id, tick, pitch, .. } => {
                    let duration = click_duration(tick, Ticks(length_ticks(self.length)), song);
                    if tick >= song || duration.0 < 1 {
                        self.announce("That is past the end of the song");
                        return;
                    }
                    let note = Note { id, pitch, start: tick, duration, velocity: DEFAULT_VELOCITY };
                    let notes = &editor.project.selected_track().notes;
                    if let Some(out) = add_note(notes, note.clone(), song)
                        && self.commit(editor, "Add note".to_owned(), &out.notes, None, Some(out.created))
                    {
                        self.audition_pitch(note.pitch);
                        self.announce(format!("Added {}", describe_note(&note, sig)));
                    }
                }
                Gesture::Box { shift: false, .. } => self.selection.clear(),
                _ => {}
            }
            return;
        }

        if matches!(g, Gesture::Box { .. }) {
            let n = self.selection.len();
            self.announce(if n == 0 {
                "No notes in the box".to_owned()
            } else {
                format!("Selected {}", count_notes(n))
            });
            return;
        }
        let Some(next) = pv.and_then(|p| p.notes) else { return };
        match g {
            Gesture::Move { start, id, .. } => {
                let count = start.originals.len();
                if self.commit(editor, format!("Move {}", count_notes(count)), &next, None, None) {
                    let moved = editor.project.selected_track().notes.iter().find(|n| n.id == id);
                    let text = match moved {
                        Some(m) if count == 1 => format!("Moved to {}", describe_note(m, sig)),
                        _ => format!("Moved {}", count_notes(count)),
                    };
                    self.announce(text);
                }
            }
            Gesture::Resize { start, .. } => {
                let count = start.originals.len();
                if self.commit(editor, format!("Resize {}", count_notes(count)), &next, None, None) {
                    let a = editor.project.selected_track().notes.iter().find(|n| n.id == start.anchor.id);
                    let text = match a {
                        Some(a) => format!("Resized to {}", describe_length(a.duration.0)),
                        None => format!("Resized {}", count_notes(count)),
                    };
                    self.announce(text);
                }
            }
            Gesture::Draw { id, .. } => {
                let Some(drawn) = next.iter().find(|n| n.id == id).cloned() else { return };
                if self.commit(editor, "Draw note".to_owned(), &next, None, Some(vec![id])) {
                    self.audition_pitch(drawn.pitch);
                    self.announce(format!("Added {}", describe_note(&drawn, sig)));
                }
            }
            Gesture::Box { .. } => {}
        }
    }

    /// Escape during a press: drops the drag (and restores the selection a box changed). False when
    /// there was nothing to cancel.
    pub fn cancel_gesture(&mut self) -> bool {
        let Some(g) = self.gesture.take() else { return false };
        self.preview = None;
        if let Gesture::Box { before, .. } = g {
            self.selection = before;
        }
        true
    }

    // ---- keyboard actions --------------------------------------------------------------------

    /// Runs a decoded key (see `synth_core::piano_roll::edit_keys`). Every outcome is announced.
    /// `playhead` is the transport position in ticks (paste and the first cursor go there).
    #[allow(clippy::too_many_lines)]
    pub fn run_action(
        &mut self,
        action: EditAction,
        editor: &mut Editor,
        view: &mut PianoRollView,
        playhead: f64,
    ) {
        self.sync(&editor.project);
        let project = editor.project.project();
        let sig = project.time_signature;
        let song = song_ticks(project);
        let notes = editor.project.selected_track().notes.clone();
        let step = grid_step(self.snap);

        match action {
            EditAction::Transpose { semitones } => {
                let Some(res) = transpose_notes(&notes, &self.selection, semitones, song) else {
                    self.announce(if semitones > 0 {
                        "Already at the highest pitch"
                    } else {
                        "Already at the lowest pitch"
                    });
                    return;
                };
                let label = format!("Transpose {}", count_notes(self.selection.len()));
                let key = self.selection_key("transpose");
                if self.commit(editor, label, &res.notes, Some(key), None) {
                    let now = editor.project.selected_track().notes.clone();
                    let sel = self.selected_notes(&now);
                    if let Some(first) = sel.first() {
                        self.audition_pitch(first.pitch);
                    }
                    let text = match sel.as_slice() {
                        [one] => describe_note(one, sig),
                        _ => format!(
                            "Transposed {} {} {}",
                            count_notes(sel.len()),
                            if res.delta > 0 { "up" } else { "down" },
                            plural(res.delta.unsigned_abs() as usize, "semitone")
                        ),
                    };
                    self.announce(text);
                }
            }
            EditAction::Nudge { direction, big } => {
                let amount = i64::try_from(if big { beat_ticks(sig) } else { step }).unwrap_or(i64::MAX)
                    * i64::from(direction);
                let Some(res) = nudge_notes(&notes, &self.selection, amount, song) else {
                    self.announce(if direction > 0 {
                        "No room to move later"
                    } else {
                        "Already at the start"
                    });
                    return;
                };
                let label = format!("Nudge {}", count_notes(self.selection.len()));
                let key = self.selection_key("nudge");
                if self.commit(editor, label, &res.notes, Some(key), None) {
                    let now = editor.project.selected_track().notes.clone();
                    let sel = self.selected_notes(&now);
                    let text = match sel.as_slice() {
                        [one] => describe_note(one, sig),
                        _ => format!(
                            "Moved {} {}",
                            count_notes(sel.len()),
                            if res.delta > 0 { "later" } else { "earlier" }
                        ),
                    };
                    self.announce(text);
                }
            }
            EditAction::Cursor { d_pitch, d_steps, big } => {
                let Some(c) = self.cursor else { return };
                let last = song.0.saturating_sub(1) as f64;
                let tick = if d_steps == 0 {
                    c.tick as f64
                } else {
                    let mv = f64::from(d_steps) * (if big { beat_ticks(sig) } else { step }) as f64;
                    snap_round(c.tick as f64 + mv, snap_ticks(self.snap)) as f64
                };
                let tick = tick.clamp(0.0, last) as u64;
                let pitch = (i32::from(c.pitch) + d_pitch).clamp(0, 127) as u8;
                self.place_cursor(editor, view, Cursor { tick, pitch });
                if pitch != c.pitch {
                    self.audition_pitch(pitch);
                }
            }
            EditAction::Enter => self.enter(editor, view, playhead),
            EditAction::Delete => {
                let under = self.cursor.and_then(|c| Self::cursor_note_at(&notes, c));
                let ids: Vec<String> = if self.selection.is_empty() {
                    under.map_or_else(Vec::new, |n| vec![n.id.clone()])
                } else {
                    self.selection.clone()
                };
                let Some(next) = delete_notes(&notes, &ids) else {
                    self.announce("Nothing to delete");
                    return;
                };
                let n = notes.len() - next.len();
                if self.commit(editor, format!("Delete {}", count_notes(n)), &next, None, None) {
                    self.announce(format!("Deleted {}", count_notes(n)));
                }
            }
            EditAction::SelectAll => self.select_all(editor),
            EditAction::Deselect => {
                if !self.selection.is_empty() {
                    self.selection.clear();
                    self.announce("Selection cleared");
                } else if self.cursor.is_some() {
                    self.cursor = None;
                    self.announce("Keyboard entry off");
                }
            }
            EditAction::Duplicate => {
                let Some(out) = duplicate_notes(&notes, &self.selection, song, &mut note_id) else {
                    self.announce(if self.selection.is_empty() {
                        "Select notes to duplicate"
                    } else {
                        "No room to duplicate"
                    });
                    return;
                };
                let label = format!("Duplicate {}", count_notes(self.selection.len()));
                let n = out.created.len();
                if self.commit(editor, label, &out.notes, None, Some(out.created)) {
                    self.announce(format!("Duplicated {}", count_notes(n)));
                }
            }
            EditAction::Copy | EditAction::Cut => {
                let cut = action == EditAction::Cut;
                let Some(clip) =
                    make_clip(&self.selected_notes(&notes).into_iter().cloned().collect::<Vec<_>>())
                else {
                    self.announce(format!("Select notes to {}", if cut { "cut" } else { "copy" }));
                    return;
                };
                let n = clip.notes.len();
                self.clipboard = Some(clip);
                if !cut {
                    self.announce(format!("Copied {}", count_notes(n)));
                    return;
                }
                if let Some(next) = delete_notes(&notes, &self.selection)
                    && self.commit(editor, format!("Cut {}", count_notes(n)), &next, None, None)
                {
                    self.announce(format!("Cut {}", count_notes(n)));
                }
            }
            EditAction::Paste => {
                let Some(clip) = self.clipboard.clone() else {
                    self.announce("Nothing copied yet");
                    return;
                };
                let at = Ticks(playhead.max(0.0).round() as u64);
                let Some(out) = paste_clip(&notes, &clip, at, song, &mut note_id) else {
                    self.announce("No room to paste here");
                    return;
                };
                let n = out.created.len();
                if self.commit(
                    editor,
                    format!("Paste {}", count_notes(n)),
                    &out.notes,
                    None,
                    Some(out.created),
                ) {
                    self.announce(format!("Pasted {} at {}", count_notes(n), describe_position(at, sig)));
                }
            }
        }
    }

    fn enter(&mut self, editor: &mut Editor, view: &mut PianoRollView, playhead: f64) {
        let project = editor.project.project();
        let sig = project.time_signature;
        let song = song_ticks(project);
        let last = song.0.saturating_sub(1);
        let notes = editor.project.selected_track().notes.clone();
        let Some(c) = self.cursor else {
            let pitch = y_to_pitch(&view.viewport(), view.size().height / 2.0);
            let tick = last.min(snap_floor(playhead.max(0.0), snap_ticks(self.snap)));
            let c = Cursor { tick, pitch };
            self.cursor = Some(c);
            view.reveal(tick as f64, f64::from(pitch));
            let here = Self::describe_cursor(project, &notes, c);
            self.announce(format!(
                "Keyboard entry on. {here}. Arrow keys move the cursor, Enter adds a note, Escape finishes."
            ));
            return;
        };
        if let Some(here) = Self::cursor_note_at(&notes, c) {
            let on = self.selection.contains(&here.id);
            if on {
                self.selection.retain(|id| *id != here.id);
            } else {
                self.selection.push(here.id.clone());
            }
            self.announce(format!(
                "{} {}",
                if on { "Deselected" } else { "Selected" },
                describe_note(here, sig)
            ));
            return;
        }
        let duration = click_duration(Ticks(c.tick), Ticks(length_ticks(self.length)), song);
        let note = Note {
            id: note_id(),
            pitch: c.pitch,
            start: Ticks(c.tick),
            duration,
            velocity: DEFAULT_VELOCITY,
        };
        let out = if duration.0 >= 1 { add_note(&notes, note.clone(), song) } else { None };
        let added = out.is_some_and(|o| self.commit(editor, "Add note".to_owned(), &o.notes, None, None));
        if !added {
            self.announce("No room for a note here");
            return;
        }
        self.audition_pitch(note.pitch);
        self.announce(format!("Added {}", describe_note(&note, sig)));
        // Step entry: the cursor moves to the end of the note, ready for the next one.
        let next = Cursor { tick: last.min(c.tick + duration.0), pitch: c.pitch };
        self.cursor = Some(next);
        view.reveal(next.tick as f64, f64::from(next.pitch));
    }
}

#[cfg(test)]
mod tests;
