//! Piano roll widget tests: drawing, mouse edits through history, keyboard-only editing with the
//! status line, key-column audition, and a 5,000-note culling check. The JS piano roll was tested
//! through e2e specs; these drive the same behaviour headless with `egui_kittest`.

use egui::{Key, Pos2, Role, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::contracts::{Note, Project, Ticks};
use synth_core::piano_roll::viewport::{pitch_to_y, tick_to_x};

use super::*;

struct Rig {
    editor: Editor,
    pr: PianoRollState,
    actions: Vec<PianoRollAction>,
    playhead: Option<f64>,
}

fn n(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
    Note { id: id.to_owned(), pitch, start: Ticks(start), duration: Ticks(duration), velocity: 100 }
}

fn harness(project: Project) -> Harness<'static, Rig> {
    let rig = Rig {
        editor: Editor::new(project),
        pr: PianoRollState::default(),
        actions: Vec::new(),
        playhead: Some(0.0),
    };
    let mut h = Harness::builder().with_size(egui::vec2(1000.0, 640.0)).build_ui_state(
        |ui, r: &mut Rig| {
            let model = PianoRollModel { playhead_tick: r.playhead };
            let out = piano_roll(ui, &mut r.editor, &mut r.pr, &model);
            r.actions.extend(out);
        },
        rig,
    );
    h.run_steps(2);
    h
}

fn with_notes(notes: Vec<Note>) -> Project {
    let mut p = Project::default();
    p.tracks[0].notes = notes;
    p
}

/// Screen position of (tick, pitch row centre) in the grid.
fn point(h: &Harness<'_, Rig>, tick: f64, pitch: u8) -> Pos2 {
    let grid = grid_rect(h);
    let vp = h.state().pr.view.viewport();
    let x = tick_to_x(&vp, tick) as f32;
    let y = (pitch_to_y(&vp, f64::from(pitch)) + vp.row_height / 2.0) as f32;
    grid.min + egui::vec2(KEY_WIDTH + x, RULER_HEIGHT + y)
}

fn grid_rect(h: &Harness<'_, Rig>) -> egui::Rect {
    h.get_by(|node| {
        node.role() == Role::Group && node.label().is_some_and(|l| l.starts_with("Piano roll grid"))
    })
    .rect()
}

fn status(h: &Harness<'_, Rig>) -> String {
    h.get_by_role_and_label(Role::Status, STATUS_LABEL)
        .accesskit_node()
        .value()
        .unwrap_or_default()
        .replace('\u{200b}', "")
}

fn drag(h: &mut Harness<'_, Rig>, from: Pos2, to: Pos2) {
    h.drag_at(from);
    h.run_steps(1);
    h.hover_at(to);
    h.run_steps(1);
    h.drop_at(to);
    h.run_steps(2);
}

#[test]
fn draws_the_tracks_notes_ghost_notes_loop_and_playhead() {
    let mut p = with_notes(vec![n("a", 60, 0, 480), n("b", 62, 960, 480), n("c", 64, 1920, 960)]);
    p.tracks.push(synth_core::contracts::Track::new(1, synth_core::contracts::Patch::default()));
    p.tracks[1].notes = vec![n("g", 61, 0, 480)];
    let mut h = harness(p);
    h.state_mut().playhead = Some(960.0);
    h.run_steps(2);
    let f = h.state().pr.last_frame();
    assert_eq!(f.notes, 3);
    assert_eq!(f.ghost_notes, 1);
    assert!(f.grid_lines > 0);
    assert!(f.loop_enabled);
    assert_eq!(f.loop_x.0, 0.0);
    assert_eq!(f.playhead_x, Some(96.0));
    h.get_by_role_and_label(Role::Button, "Ghost notes").click();
    h.run_steps(2);
    assert_eq!(h.state().pr.last_frame().ghost_notes, 0);
    assert!(h.query_by_label("Piano roll grid for Track 1, 3 notes").is_some());
}

#[test]
fn a_click_on_the_grid_adds_a_note_in_one_undoable_step_and_auditions_it() {
    let mut h = harness(Project::default());
    let at = point(&h, 1000.0, 62);
    drag(&mut h, at, at);
    let notes = h.state().editor.project.selected_track().notes.clone();
    assert_eq!(notes.len(), 1);
    assert_eq!((notes[0].pitch, notes[0].start.0, notes[0].duration.0), (62, 960, 960));
    assert_eq!(status(&h), "Added D4 quarter note at bar 1, beat 2");
    assert!(h.state().actions.contains(&PianoRollAction::Audition { pitch: 62, on: true }));
    assert_eq!(h.state().editor.history.snapshot().undo_depth, 1);
    assert!(h.state_mut().editor.undo());
    h.run_steps(1);
    assert_eq!(h.state().editor.project.selected_track().notes, []);
}

#[test]
fn dragging_a_note_moves_it_as_one_step_and_undo_restores_it() {
    let mut h = harness(with_notes(vec![n("a", 60, 0, 960)]));
    let from = point(&h, 300.0, 60);
    let to = point(&h, 1260.0, 62);
    drag(&mut h, from, to);
    let a = h.state().editor.project.selected_track().notes[0].clone();
    assert_eq!((a.start.0, a.pitch), (960, 62));
    assert!(status(&h).starts_with("Moved to "), "{}", status(&h));
    assert_eq!(h.state().editor.history.snapshot().undo_depth, 1);
    h.state_mut().editor.undo();
    let a = h.state().editor.project.selected_track().notes[0].clone();
    assert_eq!((a.start.0, a.pitch), (0, 60));
}

#[test]
fn keyboard_only_editing_updates_the_status_line() {
    let mut h = harness(Project::default());
    h.get_by(|node| {
        node.role() == Role::Group && node.label().is_some_and(|l| l.starts_with("Piano roll grid"))
    })
    .focus();
    h.run_steps(1);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(status(&h).starts_with("Keyboard entry on."), "{}", status(&h));
    h.key_press(Key::ArrowUp);
    h.run_steps(2);
    let c = h.state().pr.edit.cursor.expect("cursor");
    h.key_press(Key::Enter);
    h.run_steps(2);
    let notes = h.state().editor.project.selected_track().notes.clone();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].pitch, c.pitch);
    assert!(status(&h).starts_with("Added "), "{}", status(&h));
    // Select it with the cursor, transpose it with the arrows, delete it.
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    assert_eq!(status(&h), "Selected all 1 note");
    h.key_press(Key::ArrowUp);
    h.run_steps(2);
    assert_eq!(h.state().editor.project.selected_track().notes[0].pitch, c.pitch + 1);
    h.key_press(Key::Delete);
    h.run_steps(2);
    assert_eq!(status(&h), "Deleted 1 note");
    assert_eq!(h.state().editor.project.selected_track().notes, []);
    h.state_mut().editor.undo();
    assert_eq!(h.state().editor.project.selected_track().notes.len(), 1);
}

/// On the desktop Cmd+C, X and V (and the Edit menu) arrive as clipboard events, not key presses.
#[test]
fn clipboard_events_copy_cut_and_paste_the_selected_notes() {
    let mut h = harness(with_notes(vec![n("a", 60, 0, 480)]));
    h.get_by(|node| {
        node.role() == Role::Group && node.label().is_some_and(|l| l.starts_with("Piano roll grid"))
    })
    .focus();
    h.run_steps(1);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    let count = |h: &Harness<'_, Rig>| h.state().editor.project.selected_track().notes.len();

    h.event(egui::Event::Copy);
    h.run_steps(2);
    assert_eq!(count(&h), 1);
    h.state_mut().playhead = Some(960.0);
    // The text is the system clipboard's and is not used: the roll pastes its own notes.
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(2);
    assert_eq!(count(&h), 2);
    h.event(egui::Event::Cut);
    h.run_steps(2);
    assert_eq!(count(&h), 1);
    h.event(egui::Event::Paste("text from elsewhere".to_owned()));
    h.run_steps(2);
    assert_eq!(count(&h), 2);
}

#[test]
fn clipboard_events_are_left_alone_while_the_grid_is_not_focused() {
    let mut h = harness(with_notes(vec![n("a", 60, 0, 480)]));
    for event in [egui::Event::Cut, egui::Event::Paste(String::new())] {
        h.event(event);
        h.run_steps(2);
    }
    assert_eq!(h.state().editor.project.selected_track().notes.len(), 1);
}

#[test]
fn arrows_are_left_alone_while_the_grid_is_not_focused() {
    let mut h = harness(Project::default());
    let before = h.state().pr.view.viewport();
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(h.state().pr.view.viewport(), before);
}

#[test]
fn the_key_column_auditions_the_pitch_under_the_pointer() {
    let mut h = harness(Project::default());
    let grid = grid_rect(&h);
    let y = point(&h, 0.0, 60).y;
    let at = pos2(grid.left() + 10.0, y);
    h.drag_at(at);
    h.run_steps(1);
    h.drop_at(at);
    h.run_steps(1);
    let a = &h.state().actions;
    assert_eq!(
        a[..2],
        [
            PianoRollAction::Audition { pitch: 60, on: true },
            PianoRollAction::Audition { pitch: 60, on: false }
        ]
    );
    assert_eq!(h.state().editor.project.selected_track().notes, []);
}

#[test]
fn five_thousand_notes_draw_only_what_is_visible() {
    let notes: Vec<Note> = (0..5000u64)
        .map(|i| n(&format!("n{i}"), 36 + (i % 48) as u8, (i / 48) * 2300 + (i % 4) * 60, 50))
        .collect();
    let mut p = with_notes(notes);
    p.length_bars = 64;
    let mut h = harness(p);
    let start = std::time::Instant::now();
    h.run_steps(10);
    let per_frame = start.elapsed() / 10;
    let f = h.state().pr.last_frame();
    assert!(f.notes > 0 && f.notes < 500, "drew {} notes", f.notes);
    // Generous: a debug build on a shared CI machine. The release app has far more headroom.
    assert!(per_frame.as_millis() < 250, "frame took {per_frame:?}");
}

#[test]
fn inside_a_scroll_area_it_takes_a_bounded_height() {
    let rig =
        Rig { editor: Editor::default(), pr: PianoRollState::default(), actions: Vec::new(), playhead: None };
    let mut h = Harness::builder().with_size(egui::vec2(900.0, 600.0)).build_ui_state(
        |ui, r: &mut Rig| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let out = piano_roll(ui, &mut r.editor, &mut r.pr, &PianoRollModel::default());
                r.actions.extend(out);
            });
        },
        rig,
    );
    h.run_steps(2);
    let size = h.state().pr.view.size();
    assert!(size.height > 0.0 && size.height < 600.0, "{size:?}");
    assert_eq!(h.state().pr.last_frame().playhead_x, None);
}
