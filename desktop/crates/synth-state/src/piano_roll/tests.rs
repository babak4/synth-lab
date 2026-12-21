//! Ports `piano-roll-edit.test.ts`, `piano-roll-view.test.ts` and the piano-roll half of
//! `unified-history.test.ts`.
#![allow(clippy::assert_is_empty)]

use synth_core::contracts::{Note, Project, Ticks};
use synth_core::params::{ParamId, ParamValue};
use synth_core::piano_roll::edit_keys::{EditAction, EditKeyContext, interpret_edit_key};
use synth_core::piano_roll::hit_test::HitZone;
use synth_core::piano_roll::input::{KeyPress, Modifiers, ViewAction};
use synth_core::piano_roll::snap::{Division, LengthChange, SnapSetting};
use synth_core::piano_roll::viewport::{Axis, Size};

use super::*;

const SONG: u64 = 8 * 3840;

fn n(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
    Note { id: id.to_owned(), pitch, start: Ticks(start), duration: Ticks(duration), velocity: 100 }
}

fn at(tick: f64, pitch: u8) -> Pointer {
    Pointer::at(tick, pitch)
}

fn alt(tick: f64, pitch: u8) -> Pointer {
    Pointer { alt: true, ..Pointer::at(tick, pitch) }
}

struct T {
    editor: Editor,
    edit: PianoRollEdit,
    view: PianoRollView,
}

fn setup(notes: Vec<Note>) -> T {
    let mut p = Project::default();
    p.tracks[0].notes = notes;
    let mut view = PianoRollView::default();
    view.set_size(Size::new(800.0, 400.0));
    let mut t = T { editor: Editor::new(p), edit: PianoRollEdit::default(), view };
    t.edit.sync(&t.editor.project);
    t
}

impl T {
    fn notes(&self) -> &[Note] {
        &self.editor.project.selected_track().notes
    }
    fn by_id(&self, id: &str) -> &Note {
        self.notes().iter().find(|q| q.id == id).expect("note")
    }
    fn depth(&self) -> usize {
        self.editor.history.snapshot().undo_depth
    }
    fn undo(&mut self) {
        self.editor.undo();
        self.edit.sync(&self.editor.project);
    }
    fn redo(&mut self) {
        self.editor.redo();
        self.edit.sync(&self.editor.project);
    }
    fn click(&mut self, p: Pointer, hit: Option<(&str, HitZone)>) {
        self.edit.press(&mut self.editor, hit, p);
        self.edit.release(&mut self.editor);
    }
    fn drag_to(&mut self, from: Pointer, to: Pointer, hit: Option<(&str, HitZone)>) {
        self.edit.press(&mut self.editor, hit, from);
        self.edit.drag(&mut self.editor, to, true);
        self.edit.release(&mut self.editor);
    }
    fn run(&mut self, a: EditAction) {
        self.edit.run_action(a, &mut self.editor, &mut self.view, 0.0);
    }
    fn run_at(&mut self, a: EditAction, playhead: f64) {
        self.edit.run_action(a, &mut self.editor, &mut self.view, playhead);
    }
    fn sel(&self) -> Vec<String> {
        let mut s = self.edit.selection.clone();
        s.sort();
        s
    }
}

const BODY: HitZone = HitZone::Body;
const RESIZE: HitZone = HitZone::Resize;

// ---- add by click ----

#[test]
fn click_places_a_note_of_the_current_length_selects_and_auditions_it_in_one_step() {
    let mut t = setup(vec![]);
    t.click(at(1000.0, 62), None);
    assert_eq!(t.notes().len(), 1);
    let q = t.notes()[0].clone();
    assert_eq!((q.pitch, q.start.0, q.duration.0, q.velocity), (62, 960, 960, 100));
    assert_eq!(t.edit.selection, vec![q.id.clone()]);
    assert_eq!(t.edit.audition.map(|a| a.pitch), Some(62));
    assert_eq!(t.edit.status, "Added D4 quarter note at bar 1, beat 2");
    assert_eq!(t.depth(), 1);
    t.undo();
    assert!(t.notes().is_empty());
    assert!(t.edit.selection.is_empty());
    t.redo();
    assert_eq!(t.notes().len(), 1);
}

#[test]
fn uses_the_length_presets_including_dotted_and_triplet() {
    let mut t = setup(vec![]);
    t.edit.set_length(LengthChange { division: Some(Division::Eighth), ..Default::default() });
    t.click(at(0.0, 60), None);
    t.edit.set_length(LengthChange { dotted: Some(true), ..Default::default() });
    t.click(at(1920.0, 60), None);
    t.edit.set_length(LengthChange {
        triplet: Some(true),
        division: Some(Division::Sixteenth),
        ..Default::default()
    });
    t.click(at(3840.0, 60), None);
    assert_eq!(t.notes().iter().map(|q| q.duration.0).collect::<Vec<_>>(), [480, 720, 160]);
}

#[test]
fn snap_off_uses_the_exact_tick_and_alt_bypasses_snap() {
    let mut t = setup(vec![]);
    t.edit.set_snap(SnapSetting::OFF);
    t.click(at(1003.4, 60), None);
    t.click(at(2000.6, 62), None);
    assert_eq!(t.notes().iter().map(|q| q.start.0).collect::<Vec<_>>(), [1003, 2001]);
    t.edit.set_snap(SnapSetting::plain(Division::Quarter));
    t.click(alt(5000.0, 64), None);
    t.click(at(5000.0, 66), None);
    let mut starts: Vec<u64> = t.notes().iter().filter(|q| q.pitch >= 64).map(|q| q.start.0).collect();
    starts.sort_unstable();
    assert_eq!(starts, [4800, 5000]);
}

#[test]
fn every_snap_value_puts_the_start_on_its_own_grid() {
    for (snap, step) in [
        (SnapSetting::plain(Division::Whole), 3840.0),
        (SnapSetting::plain(Division::Eighth), 480.0),
        (SnapSetting::plain(Division::ThirtySecond), 120.0),
        (SnapSetting::triplet(Division::Quarter), 640.0),
        (SnapSetting::triplet(Division::Sixteenth), 160.0),
    ] {
        let mut t = setup(vec![]);
        t.edit.set_snap(snap);
        t.click(at(step * 2.0 + step * 0.9, 60), None);
        assert_eq!(t.notes()[0].start.0 as f64, step * 2.0);
    }
}

#[test]
fn is_cut_at_the_end_of_the_song_and_refused_past_it() {
    let mut t = setup(vec![]);
    t.click(at((SONG - 240) as f64, 60), None);
    assert_eq!(t.notes()[0].duration.0, 240);
    t.click(at((SONG + 100) as f64, 61), None);
    assert_eq!(t.notes().len(), 1);
    assert_eq!(t.edit.status, "That is past the end of the song");
    assert_eq!(t.depth(), 1);
}

#[test]
fn a_click_on_a_same_pitch_note_trims_it_and_one_undo_restores_it() {
    let mut t = setup(vec![n("a", 60, 0, 1920)]);
    t.click(at(480.0, 60), None);
    assert_eq!((t.by_id("a").start.0, t.by_id("a").duration.0), (0, 480));
    assert_eq!(t.notes().len(), 2);
    t.undo();
    assert_eq!(t.by_id("a").duration.0, 1920);
}

// ---- draw a length ----

#[test]
fn press_drag_release_draws_a_length_on_the_grid_as_one_step() {
    let mut t = setup(vec![]);
    t.edit.press(&mut t.editor, None, at(500.0, 60));
    t.edit.drag(&mut t.editor, at(1900.0, 60), true);
    assert!(t.notes().is_empty());
    let pv = t.edit.preview.clone().expect("preview").notes.expect("notes");
    assert_eq!((pv[0].start.0, pv[0].duration.0), (480, 1440));
    t.edit.drag(&mut t.editor, at(1500.0, 60), true);
    t.edit.release(&mut t.editor);
    assert!(t.edit.preview.is_none());
    assert_eq!((t.notes()[0].start.0, t.notes()[0].duration.0), (480, 960));
    assert_eq!(t.edit.selection, vec![t.notes()[0].id.clone()]);
    assert_eq!(t.depth(), 1);
}

#[test]
fn cancel_leaves_the_project_untouched() {
    let mut t = setup(vec![]);
    t.edit.press(&mut t.editor, None, at(500.0, 60));
    t.edit.drag(&mut t.editor, at(1900.0, 60), true);
    assert!(t.edit.cancel_gesture());
    t.edit.release(&mut t.editor);
    assert!(t.notes().is_empty());
    assert!(t.edit.preview.is_none());
    assert_eq!(t.depth(), 0);
}

// ---- move ----

#[test]
fn drags_a_note_in_time_and_pitch_snapped_as_one_step() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.drag_to(at(100.0, 60), at(1100.0, 63), Some(("a", BODY)));
    assert_eq!((t.by_id("a").start.0, t.by_id("a").pitch), (960, 63));
    assert!(t.edit.status.starts_with("Moved to "));
    assert_eq!(t.depth(), 1);
    t.undo();
    assert_eq!((t.by_id("a").start.0, t.by_id("a").pitch), (0, 60));
}

#[test]
fn alt_bypasses_snap_for_the_drag() {
    let mut t = setup(vec![n("a", 60, 960, 480)]);
    t.drag_to(at(1000.0, 60), alt(1337.0, 60), Some(("a", BODY)));
    assert_eq!(t.by_id("a").start.0, 1297);
}

#[test]
fn a_drag_of_one_selected_note_moves_them_all() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 64, 960, 480)]);
    t.edit.set_selection(&["a", "b"]);
    t.drag_to(at(10.0, 60), at(490.0, 62), Some(("a", BODY)));
    assert_eq!((t.by_id("a").start.0, t.by_id("a").pitch), (480, 62));
    assert_eq!((t.by_id("b").start.0, t.by_id("b").pitch), (1440, 66));
    assert_eq!(t.edit.status, "Moved 2 notes");
}

#[test]
fn auditions_each_new_pitch_while_dragging() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.edit.press(&mut t.editor, Some(("a", BODY)), at(10.0, 60));
    t.edit.drag(&mut t.editor, at(10.0, 62), true);
    let first = t.edit.audition.expect("audition");
    assert_eq!(first.pitch, 62);
    t.edit.drag(&mut t.editor, at(500.0, 62), true);
    assert_eq!(t.edit.audition.expect("audition").seq, first.seq);
    t.edit.drag(&mut t.editor, at(500.0, 63), true);
    assert_eq!(t.edit.audition.expect("audition").pitch, 63);
    t.edit.release(&mut t.editor);
}

#[test]
fn a_click_without_moving_selects_and_does_not_edit() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.click(at(10.0, 60), Some(("a", BODY)));
    assert_eq!(t.edit.selection, ["a"]);
    assert_eq!(t.depth(), 0);
    t.drag_to(at(10.0, 60), at(12.0, 60), Some(("a", BODY)));
    assert_eq!(t.depth(), 0);
}

// ---- resize ----

#[test]
fn resize_drags_the_end_to_the_grid_never_to_zero() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.drag_to(at(478.0, 60), at(1000.0, 60), Some(("a", RESIZE)));
    assert_eq!(t.by_id("a").duration.0, 960);
    assert_eq!(t.depth(), 1);
    t.drag_to(at(958.0, 60), at(-500.0, 60), Some(("a", RESIZE)));
    assert!(t.by_id("a").duration.0 >= 1);
    assert!(t.edit.status.starts_with("Resized to "));
}

// ---- selection ----

#[test]
fn click_shift_click_and_collapse() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 0, 480)]);
    let shift = |tick, pitch| Pointer { shift: true, ..at(tick, pitch) };
    t.click(at(10.0, 60), Some(("a", BODY)));
    assert_eq!(t.edit.selection, ["a"]);
    t.click(shift(10.0, 62), Some(("b", BODY)));
    assert_eq!(t.edit.selection, ["a", "b"]);
    t.click(shift(10.0, 60), Some(("a", BODY)));
    assert_eq!(t.edit.selection, ["b"]);
    t.edit.set_selection(&["a", "b"]);
    t.click(at(10.0, 60), Some(("a", BODY)));
    assert_eq!(t.edit.selection, ["a"]);
}

#[test]
fn box_select_takes_the_notes_it_touches_live_and_cancel_restores() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 64, 960, 480), n("c", 67, 1920, 480)]);
    t.edit.set_tool(Tool::Select);
    t.edit.set_selection(&["c"]);
    t.edit.press(&mut t.editor, None, Pointer { row: 58.2, ..at(-50.0, 58) });
    t.edit.drag(&mut t.editor, Pointer { row: 65.4, ..at(1200.0, 65) }, true);
    assert_eq!(t.sel(), ["a", "b"]);
    assert!(t.edit.preview.as_ref().is_some_and(|p| p.sel_box.is_some()));
    t.edit.cancel_gesture();
    assert_eq!(t.edit.selection, ["c"]);
    t.edit.press(&mut t.editor, None, Pointer { row: 58.2, ..at(-50.0, 58) });
    t.edit.drag(&mut t.editor, Pointer { row: 65.4, ..at(1200.0, 65) }, true);
    t.edit.release(&mut t.editor);
    assert_eq!(t.sel(), ["a", "b"]);
    assert_eq!(t.edit.status, "Selected 2 notes");
    // A click on empty space with the select tool clears.
    t.click(at(3000.0, 70), None);
    assert!(t.edit.selection.is_empty());
}

#[test]
fn select_all_then_deselect() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 0, 480), n("c", 64, 0, 480)]);
    t.run(EditAction::SelectAll);
    assert_eq!(t.edit.selection.len(), 3);
    assert_eq!(t.edit.status, "Selected all 3 notes");
    t.run(EditAction::Deselect);
    assert!(t.edit.selection.is_empty());
}

#[test]
fn the_selection_never_holds_notes_that_are_gone_or_on_another_track() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 0, 480)]);
    t.edit.set_selection(&["a", "b"]);
    t.run(EditAction::Delete);
    assert!(t.edit.selection.is_empty());
    t.undo();
    assert!(t.edit.selection.is_empty());
    t.edit.set_selection(&["a"]);
    t.editor.project.add_track();
    t.editor.sync();
    t.edit.sync(&t.editor.project);
    assert!(t.edit.selection.is_empty());
}

// ---- delete, duplicate, copy, cut, paste ----

#[test]
fn delete_removes_the_selection_as_one_step_and_says_so() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 0, 480), n("c", 64, 0, 480)]);
    t.run(EditAction::Delete);
    assert_eq!(t.edit.status, "Nothing to delete");
    t.edit.set_selection(&["a", "b"]);
    t.run(EditAction::Delete);
    assert_eq!(t.edit.status, "Deleted 2 notes");
    assert_eq!(t.notes().len(), 1);
    t.undo();
    assert_eq!(t.notes().len(), 3);
}

#[test]
fn duplicate_puts_copies_after_the_selection_and_selects_them() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 480, 480)]);
    t.edit.set_selection(&["a", "b"]);
    t.run(EditAction::Duplicate);
    assert_eq!(t.notes().len(), 4);
    let copies: Vec<String> = t.notes().iter().filter(|q| q.start.0 >= 960).map(|q| q.id.clone()).collect();
    let mut copies = copies;
    copies.sort();
    assert_eq!(t.sel(), copies);
    assert_eq!(t.edit.status, "Duplicated 2 notes");
}

#[test]
fn copy_then_paste_at_the_playhead_and_cut() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 62, 480, 480)]);
    t.run(EditAction::Paste);
    assert_eq!(t.edit.status, "Nothing copied yet");
    t.edit.set_selection(&["a", "b"]);
    t.run(EditAction::Copy);
    assert_eq!(t.edit.clipboard.as_ref().map(|c| c.notes.len()), Some(2));
    t.run_at(EditAction::Paste, 3840.0);
    assert_eq!(t.notes().len(), 4);
    assert_eq!(t.edit.status, "Pasted 2 notes at bar 2, beat 1");
    t.run_at(EditAction::Paste, SONG as f64 + 10.0);
    assert_eq!(t.edit.status, "No room to paste here");
    t.edit.set_selection(&["a"]);
    t.run(EditAction::Cut);
    assert_eq!(t.edit.status, "Cut 1 note");
    assert_eq!(t.notes().len(), 3);
}

// ---- transpose and nudge ----

#[test]
fn transposes_merge_repeated_presses_into_one_step() {
    let mut t = setup(vec![n("a", 60, 0, 480), n("b", 64, 0, 480)]);
    t.edit.set_selection(&["a", "b"]);
    t.run(EditAction::Transpose { semitones: 1 });
    t.run(EditAction::Transpose { semitones: 1 });
    t.run(EditAction::Transpose { semitones: 12 });
    assert_eq!((t.by_id("a").pitch, t.by_id("b").pitch), (74, 78));
    assert_eq!(t.edit.audition.map(|a| a.pitch), Some(74));
    assert_eq!(t.depth(), 1);
    t.editor.end_gesture();
    t.run(EditAction::Transpose { semitones: 1 });
    assert_eq!(t.depth(), 2);
}

#[test]
fn transpose_stops_at_the_top_and_says_so() {
    let mut t = setup(vec![n("a", 127, 0, 480)]);
    t.edit.set_selection(&["a"]);
    t.run(EditAction::Transpose { semitones: 1 });
    assert_eq!(t.edit.status, "Already at the highest pitch");
    assert_eq!(t.depth(), 0);
}

#[test]
fn nudges_by_the_grid_step_and_a_beat_never_before_zero() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.edit.set_selection(&["a"]);
    t.run(EditAction::Nudge { direction: 1, big: false });
    assert_eq!(t.by_id("a").start.0, 240);
    t.run(EditAction::Nudge { direction: 1, big: true });
    assert_eq!(t.by_id("a").start.0, 1200);
    t.run(EditAction::Nudge { direction: -1, big: true });
    t.run(EditAction::Nudge { direction: -1, big: true });
    assert_eq!(t.by_id("a").start.0, 0);
    t.run(EditAction::Nudge { direction: -1, big: false });
    assert_eq!(t.edit.status, "Already at the start");
}

// ---- keyboard entry ----

#[test]
fn enter_starts_keyboard_entry_arrows_move_enter_adds_and_steps_on() {
    let mut t = setup(vec![]);
    t.run(EditAction::Enter);
    let c0 = t.edit.cursor.expect("cursor");
    assert!(t.edit.status.starts_with("Keyboard entry on."));
    t.run(EditAction::Cursor { d_pitch: 2, d_steps: 0, big: false });
    assert_eq!(t.edit.cursor.expect("cursor").pitch, c0.pitch + 2);
    t.run(EditAction::Cursor { d_pitch: 0, d_steps: 1, big: false });
    assert_eq!(t.edit.cursor.expect("cursor").tick, c0.tick + 240);
    t.run(EditAction::Cursor { d_pitch: 0, d_steps: 1, big: true });
    assert_eq!(t.edit.cursor.expect("cursor").tick, c0.tick + 240 + 960);
    let here = t.edit.cursor.expect("cursor");
    t.run(EditAction::Enter);
    assert_eq!(t.notes().len(), 1);
    assert_eq!(
        (t.notes()[0].pitch, t.notes()[0].start.0, t.notes()[0].duration.0),
        (here.pitch, here.tick, 960)
    );
    assert_eq!(t.edit.cursor, Some(Cursor { tick: here.tick + 960, pitch: here.pitch }));
    assert!(t.edit.selection.is_empty());
    assert_eq!(t.edit.audition.map(|a| a.pitch), Some(here.pitch));
    t.run(EditAction::Deselect);
    assert!(t.edit.cursor.is_none());
    assert_eq!(t.edit.status, "Keyboard entry off");
}

#[test]
fn enter_on_a_note_toggles_it_and_delete_removes_the_note_under_the_cursor() {
    let mut t = setup(vec![n("a", 60, 0, 960)]);
    t.run(EditAction::Enter);
    let c = t.edit.cursor.expect("cursor");
    let d = 60 - i32::from(c.pitch);
    t.run(EditAction::Cursor { d_pitch: d, d_steps: 0, big: false });
    t.run(EditAction::Cursor { d_pitch: 0, d_steps: -1, big: false });
    assert!(t.edit.status.ends_with("note here"), "{}", t.edit.status);
    t.run(EditAction::Enter);
    assert_eq!(t.edit.selection, ["a"]);
    t.run(EditAction::Enter);
    assert!(t.edit.selection.is_empty());
    t.run(EditAction::Delete);
    assert!(t.notes().is_empty());
}

#[test]
fn the_cursor_stays_inside_the_song_and_the_keyboard() {
    let mut t = setup(vec![]);
    t.run(EditAction::Enter);
    for _ in 0..200 {
        t.run(EditAction::Cursor { d_pitch: 12, d_steps: 0, big: false });
    }
    assert_eq!(t.edit.cursor.expect("cursor").pitch, 127);
    for _ in 0..20 {
        t.run(EditAction::Cursor { d_pitch: 0, d_steps: -1, big: true });
    }
    assert_eq!(t.edit.cursor.expect("cursor").tick, 0);
}

#[test]
fn works_end_to_end_through_the_key_decoder() {
    let mut t = setup(vec![]);
    let press = |t: &mut T, key: &str| {
        let ctx = EditKeyContext {
            has_selection: !t.edit.selection.is_empty(),
            cursor_active: t.edit.cursor.is_some(),
        };
        let a = interpret_edit_key(&KeyPress { key, mods: Modifiers::default() }, ctx);
        if let Some(a) = a {
            t.run(a);
        }
        a
    };
    assert!(press(&mut t, "ArrowUp").is_none());
    press(&mut t, "Enter");
    assert!(press(&mut t, "ArrowUp").is_some());
    press(&mut t, "Enter");
    assert_eq!(t.notes().len(), 1);
}

// ---- robustness ----

#[test]
fn a_drag_is_dropped_if_the_project_changes_under_it() {
    let mut t = setup(vec![n("a", 60, 0, 480)]);
    t.edit.press(&mut t.editor, Some(("a", BODY)), at(10.0, 60));
    t.edit.drag(&mut t.editor, at(500.0, 60), true);
    assert!(t.edit.preview.is_some());
    let mut p = t.editor.project.project().clone();
    p.tracks[0].notes[0].pitch = 70;
    t.editor.project.load_project(p);
    t.editor.sync();
    t.edit.sync(&t.editor.project);
    assert!(t.edit.preview.is_none());
    t.edit.release(&mut t.editor);
    assert_eq!(t.depth(), 0);
}

#[test]
fn whatever_the_user_does_notes_stay_valid_and_never_overlap() {
    let mut t = setup(vec![n("a", 60, 0, 960), n("b", 62, 480, 960), n("c", 60, 1920, 480)]);
    let mut seed: u64 = 99;
    let mut rnd = move |k: u64| {
        seed = (seed.wrapping_mul(1_103_515_245).wrapping_add(12345)) & 0x7fff_ffff;
        seed % k
    };
    for _ in 0..120 {
        let notes = t.notes().to_vec();
        let pick =
            if notes.is_empty() { None } else { Some(notes[rnd(notes.len() as u64) as usize].clone()) };
        let a = rnd(3) == 0;
        let ptr = |tick: f64, pitch: u8| Pointer { alt: a, ..Pointer::at(tick, pitch) };
        match rnd(7) {
            0 => t.click(ptr(rnd(SONG + 2000) as f64 - 500.0, 58 + rnd(8) as u8), None),
            1 => {
                if let Some(q) = pick {
                    let to = ptr(rnd(SONG) as f64 - 200.0, 55 + rnd(14) as u8);
                    t.drag_to(at(q.start.0 as f64 + 5.0, q.pitch), to, Some((&q.id, BODY)));
                }
            }
            2 => {
                if let Some(q) = pick {
                    let from = at((q.start.0 + q.duration.0) as f64 - 2.0, q.pitch);
                    let to = ptr(rnd(SONG) as f64 - 1000.0, q.pitch);
                    t.drag_to(from, to, Some((&q.id, RESIZE)));
                }
            }
            3..=5 => {
                let k = if rnd(2) == 0 { 2 } else { 3 };
                let ids: Vec<String> = notes.iter().filter(|_| rnd(k) == 0).map(|q| q.id.clone()).collect();
                t.edit.set_selection(&ids);
                let action = match rnd(4) {
                    0 => EditAction::Transpose { semitones: [1, -1, 12, -12][rnd(4) as usize] },
                    1 => EditAction::Nudge { direction: if rnd(2) == 0 { 1 } else { -1 }, big: rnd(2) == 0 },
                    2 => EditAction::Duplicate,
                    _ => EditAction::Delete,
                };
                t.run(action);
            }
            _ => {
                if rnd(2) == 0 {
                    t.undo();
                } else {
                    t.redo();
                }
            }
        }
        let now = t.notes();
        for x in now {
            assert!(x.duration.0 >= 1 && x.start.0 + x.duration.0 <= SONG && x.pitch <= 127);
            for y in now {
                if x.id != y.id && x.pitch == y.pitch {
                    assert!(!(x.start < y.start + y.duration && y.start < x.start + x.duration));
                }
            }
        }
        t.editor.end_gesture();
    }
    assert!(t.depth() < 200);
    while t.editor.undo() {}
    assert_eq!(t.notes().iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!((t.by_id("a").pitch, t.by_id("a").start.0, t.by_id("a").duration.0), (60, 0, 960));
}

// ---- unified history (piano-roll half) ----

#[test]
fn undoes_sound_edits_and_note_edits_in_the_order_they_happened() {
    let mut t = setup(vec![]);
    t.editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(1000.0)).unwrap();
    t.editor.sync();
    t.click(at(0.0, 60), None);
    t.editor.end_gesture();
    t.editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
    t.editor.sync();
    assert_eq!(t.depth(), 3);
    t.undo();
    assert_eq!(t.editor.patch.patch().params.filter_cutoff, 1000.0);
    assert_eq!(t.notes().len(), 1);
    t.undo();
    assert!(t.notes().is_empty());
    t.undo();
    assert_eq!(t.editor.patch.patch().params.filter_cutoff, 8000.0);
}

#[test]
fn removing_a_track_drops_only_its_note_steps() {
    let mut t = setup(vec![]);
    t.click(at(0.0, 60), None);
    t.editor.project.add_track();
    t.editor.sync();
    t.edit.sync(&t.editor.project);
    t.click(at(960.0, 62), None);
    assert_eq!(t.depth(), 2);
    let b = t.editor.project.selected_track_id().to_owned();
    t.editor.project.remove_track(&b);
    t.editor.sync();
    assert_eq!(t.depth(), 1);
    t.undo();
    assert!(t.editor.project.project().tracks[0].notes.is_empty());
    t.redo();
    assert_eq!(t.editor.project.project().tracks[0].notes.len(), 1);
}

#[test]
fn a_note_step_undone_on_another_track_selects_its_track() {
    let mut t = setup(vec![]);
    let first = t.editor.project.selected_track_id().to_owned();
    t.click(at(0.0, 60), None);
    t.editor.project.add_track();
    t.editor.sync();
    t.undo();
    assert_eq!(t.editor.project.selected_track_id(), first);
    assert!(t.notes().is_empty());
}

// ---- view ----

#[test]
fn the_first_real_size_places_the_default_view_around_middle_c() {
    let mut v = PianoRollView::default();
    v.set_size(Size::new(800.0, 400.0));
    let vp = v.viewport();
    assert_eq!(vp.scroll_tick, 0.0);
    let centre = synth_core::piano_roll::viewport::y_to_pitch(&vp, 200.0);
    assert!((59..=61).contains(&centre));
}

#[test]
fn zoom_scroll_fit_reveal_and_reset() {
    let mut v = PianoRollView::default();
    v.set_size(Size::new(800.0, 400.0));
    let base = v.viewport();
    v.zoom(Axis::X, 2.0, None);
    assert!((v.viewport().px_per_tick - base.px_per_tick * 2.0).abs() < 1e-9);
    v.scroll_by(100.0, 0.0);
    assert!(v.viewport().scroll_tick > 0.0);
    v.reset();
    assert_eq!(v.viewport(), base);
    v.apply(ViewAction::Fit, &[n("a", 90, 7680, 480)], None);
    let vp = v.viewport();
    assert!(vp.scroll_tick <= 7680.0 && vp.scroll_tick + 800.0 / vp.px_per_tick >= 8160.0);
    v.reset();
    v.reveal(20_000.0, 30.0);
    let vp = v.viewport();
    let x = synth_core::piano_roll::viewport::tick_to_x(&vp, 20_000.0);
    assert!((0.0..=800.0).contains(&x));
    let rev = v.revision();
    v.reveal(20_000.0, 30.0);
    assert_eq!(v.revision(), rev);
}

#[test]
fn content_length_clamps_the_view_and_ghost_notes_toggle() {
    let mut v = PianoRollView::default();
    v.set_size(Size::new(800.0, 400.0));
    v.scroll_by(1e9, 0.0);
    let far = v.viewport().scroll_tick;
    v.set_content_ticks(3840.0 * 4.0);
    assert!(v.viewport().scroll_tick < far);
    assert!(v.ghost_notes());
    v.set_ghost_notes(false);
    assert!(!v.ghost_notes());
}
