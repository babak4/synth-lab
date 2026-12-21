//! Ports `src/ui/composer/tracks/TrackList.test.tsx` and `src/core/arrangement.test.ts`: the list is
//! driven through the accessibility tree and its actions applied to a real `ProjectStore`.

use egui::{Key, Modifiers, Role, accesskit::Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::contracts::{MAX_TRACKS, Note, PPQ, Project, Ticks};
use synth_state::ProjectStore;

use super::*;

struct State {
    store: ProjectStore,
    actions: Vec<TrackAction>,
}

fn harness_with(project: Project) -> Harness<'static, State> {
    let state = State { store: ProjectStore::new(project), actions: Vec::new() };
    let mut h = Harness::builder().with_size(Vec2::new(1100.0, 700.0)).build_ui_state(
        |ui, s: &mut State| {
            let selected = s.store.selected_track_id().to_owned();
            let actions = track_list(ui, s.store.project(), &selected);
            for a in actions {
                s.actions.push(a.clone());
                a.apply(&mut s.store);
            }
        },
        state,
    );
    h.run();
    h
}

fn harness() -> Harness<'static, State> {
    harness_with(Project::default())
}

fn names(h: &Harness<'static, State>) -> Vec<String> {
    h.state().store.project().tracks.iter().map(|t| t.name.clone()).collect()
}

fn click(h: &mut Harness<'static, State>, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run();
}

fn disabled(h: &Harness<'static, State>, name: &str) -> bool {
    h.get_by_role_and_label(Role::Button, name).accesskit_node().is_disabled()
}

fn pressed(h: &Harness<'static, State>, name: &str) -> Option<Toggled> {
    h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled()
}

#[test]
fn adds_duplicates_and_deletes_tracks() {
    let mut h = harness();
    click(&mut h, "Add track");
    assert_eq!(names(&h), ["Track 1", "Track 2"]);
    click(&mut h, "Duplicate Track 1");
    assert_eq!(names(&h), ["Track 1", "Track 1 copy", "Track 2"]);
    click(&mut h, "Delete Track 1 copy");
    assert_eq!(names(&h), ["Track 1", "Track 2"]);
    assert_eq!(h.state().actions[0], TrackAction::AddTrack);
}

#[test]
fn cannot_delete_the_last_track() {
    let h = harness();
    assert!(disabled(&h, "Delete Track 1"));
}

#[test]
fn disables_add_at_the_limit_and_says_why() {
    let mut h = harness();
    for _ in 1..MAX_TRACKS {
        h.state_mut().store.add_track();
    }
    h.run();
    assert!(disabled(&h, "Add track"));
    let _ = h.get_by_label_contains("at most 8 tracks");
    assert!(disabled(&h, "Duplicate Track 1"));
    assert!(!can_add_track(MAX_TRACKS) && can_add_track(MAX_TRACKS - 1));
}

#[test]
fn reorders_with_the_move_buttons_and_disables_them_at_the_ends() {
    let mut h = harness();
    h.state_mut().store.add_track();
    h.run();
    assert!(disabled(&h, "Move Track 1 up"));
    assert!(disabled(&h, "Move Track 2 down"));
    click(&mut h, "Move Track 2 up");
    assert_eq!(names(&h), ["Track 2", "Track 1"]);
    let id = h.state().store.project().tracks[0].id.clone();
    assert_eq!(h.state().actions.last(), Some(&TrackAction::MoveTrack { id, to_index: 0 }));
}

#[test]
fn selects_from_the_swatch_and_the_overview_and_marks_the_selected_row() {
    let mut h = harness();
    h.state_mut().store.add_track(); // adding selects the new track
    h.run();
    let (a, b) = {
        let t = &h.state().store.project().tracks;
        (t[0].id.clone(), t[1].id.clone())
    };
    assert_eq!(h.state().store.selected_track_id(), b);
    assert_eq!(pressed(&h, "Select Track 2"), Some(Toggled::True));
    assert_eq!(pressed(&h, "Select Track 1"), Some(Toggled::False));
    click(&mut h, "Select Track 1");
    assert_eq!(h.state().store.selected_track_id(), a);
    click(&mut h, "Select Track 2: 0 notes over 8 bars");
    assert_eq!(h.state().store.selected_track_id(), b);
}

#[test]
fn mute_and_solo_toggle_and_expose_pressed_state() {
    let mut h = harness();
    assert_eq!(pressed(&h, "Mute Track 1"), Some(Toggled::False));
    click(&mut h, "Mute Track 1");
    assert!(h.state().store.project().tracks[0].mute);
    h.run();
    assert_eq!(pressed(&h, "Mute Track 1"), Some(Toggled::True));
    click(&mut h, "Solo Track 1");
    assert!(h.state().store.project().tracks[0].solo);
}

#[test]
fn volume_fader_writes_db_reads_back_its_value_and_takes_typed_values() {
    let mut h = harness();
    let fader = h.get_by_role_and_label(Role::Slider, "Volume, Track 1");
    assert_eq!(fader.accesskit_node().value().as_deref(), Some("0.0 dB"));
    fader.focus();
    h.run();
    h.key_press(Key::ArrowLeft);
    h.run();
    let db = h.state().store.project().tracks[0].volume_db;
    assert!(db < 0.0, "arrow left lowers the fader: {db}");

    let field = "Volume, Track 1 value";
    h.get_by_role_and_label(Role::TextInput, field).focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_by_role_and_label(Role::TextInput, field).type_text("-27");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(h.state().store.project().tracks[0].volume_db, -27.0);
    h.run();
    let fader = h.get_by_role_and_label(Role::Slider, "Volume, Track 1");
    assert_eq!(fader.accesskit_node().value().as_deref(), Some("−27.0 dB"));
}

fn retype(h: &mut Harness<'static, State>, name: &str, text: &str) {
    h.get_by_role_and_label(Role::TextInput, name).focus();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    h.get_by_role_and_label(Role::TextInput, name).type_text(text);
    h.run();
}

#[test]
fn renames_on_enter_reverts_on_escape_ignores_empty_names() {
    let mut h = harness();
    retype(&mut h, "Name of Track 1", "Bass");
    h.key_press(Key::Enter);
    h.run();
    assert_eq!(names(&h), ["Bass"]);

    retype(&mut h, "Name of Bass", "Lead");
    h.key_press(Key::Escape);
    h.run();
    h.run();
    assert_eq!(names(&h), ["Bass"]);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Name of Bass").value().as_deref(), Some("Bass"));

    retype(&mut h, "Name of Bass", "   ");
    h.key_press(Key::Tab); // focus moves away: commit, which ignores the blank name
    h.run();
    h.run();
    assert_eq!(names(&h), ["Bass"]);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Name of Bass").value().as_deref(), Some("Bass"));
}

fn note(pitch: u8, start: u64, duration: u64) -> Note {
    Note {
        id: format!("{pitch}-{start}"),
        pitch,
        start: Ticks(start),
        duration: Ticks(duration),
        velocity: 100,
    }
}

#[test]
fn the_overview_describes_the_note_count() {
    let mut project = Project::default();
    project.tracks[0].notes = vec![note(60, 0, 960), note(64, 960, 960)];
    let h = harness_with(project);
    let _ = h.get_by_role_and_label(Role::Button, "Select Track 1: 2 notes over 8 bars");
}

// ─── arrangement maths (arrangement.test.ts) ─────────────────────────────────────────────────

const BEAT: u64 = PPQ as u64;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn mini_notes_are_empty_for_no_notes_or_no_length() {
    assert_eq!(layout_mini_notes(&[], 1000), []);
    assert_eq!(layout_mini_notes(&[note(60, 0, BEAT)], 0), []);
}

#[test]
fn mini_notes_map_ticks_to_lane_fractions_with_high_pitches_on_top() {
    let out = layout_mini_notes(&[note(48, 0, BEAT), note(72, BEAT * 2, BEAT * 2)], BEAT * 4);
    let (low, high) = (out[0], out[1]);
    assert!(close(low.x, 0.0) && close(low.w, 0.25));
    assert!(close(high.x, 0.5) && close(high.w, 0.5));
    assert!(high.y < low.y);
    assert!(close(low.y + low.h, 1.0));
    assert!(close(high.y, 0.0));
}

#[test]
fn mini_notes_stay_inside_the_lane_and_clip_at_the_end() {
    let total = BEAT * 4;
    let out = layout_mini_notes(
        &[note(60, BEAT * 3, BEAT * 4), note(61, total + 5, BEAT), note(62, 0, BEAT)],
        total,
    );
    assert_eq!(out.len(), 2);
    for m in out {
        assert!(m.x + m.w <= 1.0 + 1e-9 && m.y >= -1e-9 && m.y + m.h <= 1.0 + 1e-9);
    }
}

#[test]
fn a_single_note_is_not_stretched_and_short_notes_stay_visible() {
    assert!(close(layout_mini_notes(&[note(60, 0, BEAT)], BEAT * 4)[0].h, 1.0 / 12.0));
    assert!(layout_mini_notes(&[note(60, 0, 1)], BEAT * 64)[0].w > 0.0);
}

#[test]
fn nudges_within_bounds_and_bar_lines_divide_the_lane() {
    assert_eq!(nudge_index(1, -1, 3), Some(0));
    assert_eq!(nudge_index(1, 1, 3), Some(2));
    assert_eq!(nudge_index(0, -1, 3), None);
    assert_eq!(nudge_index(2, 1, 3), None);
    assert_eq!(nudge_index(5, 1, 3), None);
    assert_eq!(bar_lines(4), [0.25, 0.5, 0.75]);
    assert_eq!(bar_lines(1), [0.0; 0]);
    assert!(ADD_DISABLED_REASON.contains('8'));
}

#[test]
fn typed_fader_values_parse_and_clamp() {
    assert_eq!(parse_db("-6"), Some(-6.0));
    assert_eq!(parse_db(" +3 dB "), Some(3.0));
    assert_eq!(parse_db("−12.5 dB"), Some(-12.5));
    assert_eq!(parse_db("20"), Some(VOLUME_MAX_DB));
    assert_eq!(parse_db("-∞ dB"), Some(VOLUME_MIN_DB));
    assert_eq!(parse_db("loud"), None);
    assert_eq!(format_db(-6.0), "−6.0 dB");
    assert_eq!(format_db(-60.0), "−∞ dB");
}
