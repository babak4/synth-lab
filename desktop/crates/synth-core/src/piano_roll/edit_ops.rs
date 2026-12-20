//! The piano roll's edits as pure functions from a track's notes to the notes after (ports
//! `src/core/piano-roll/edit-ops.ts`, plan T5.3b). Every one goes through [`apply_edit`], so every one
//! obeys the same rules: notes stay valid, stay inside the song, and same-pitch overlaps are trimmed.
//! An edit that cannot do anything returns `None` and the caller reports why; nothing here panics.

use std::collections::HashSet;

use super::overlap::{NO_LIMIT, NoteEdit, PITCH_HIGH, PITCH_LOW, apply_edit, edit_limit, note_end};
use crate::contracts::project::Note;
use crate::contracts::time::Ticks;

/// The result of an edit that creates notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditOutcome {
    pub notes: Vec<Note>,
    /// Ids of notes the edit created (they become the selection).
    pub created: Vec<String>,
}

/// The result of a group move: the notes after, and the shift actually applied after clamping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shifted<D> {
    pub notes: Vec<Note>,
    pub delta: D,
}

fn by_ids<S: AsRef<str>>(all: &[Note], ids: &[S]) -> Vec<Note> {
    let set: HashSet<&str> = ids.iter().map(AsRef::as_ref).collect();
    all.iter().filter(|n| set.contains(n.id.as_str())).cloned().collect()
}

/// Largest shift in pitch that keeps every note in 0 to 127, nearest to `semitones`.
pub fn clamp_pitch_delta(notes: &[Note], semitones: i32) -> i32 {
    let (Some(lo), Some(hi)) = (notes.iter().map(|n| n.pitch).min(), notes.iter().map(|n| n.pitch).max())
    else {
        return 0;
    };
    semitones.clamp(i32::from(PITCH_LOW) - i32::from(lo), i32::from(PITCH_HIGH) - i32::from(hi))
}

/// Largest shift in time that keeps every note between tick 0 and `limit`, nearest to `ticks`. Notes
/// that already run past `limit` may only move earlier.
pub fn clamp_time_delta(notes: &[Note], ticks: i64, limit: Ticks) -> i64 {
    let Some(first) = notes.iter().map(|n| n.start.0).min() else {
        return 0;
    };
    let last = notes.iter().map(|n| note_end(n).0).max().unwrap_or(0);
    let lo = -i64::try_from(first).unwrap_or(i64::MAX);
    let hi = i64::try_from(limit.0.saturating_sub(last)).unwrap_or(i64::MAX);
    ticks.clamp(lo, hi)
}

/// The notes, shifted. Clamp the deltas first; anything past the edges saturates.
pub fn shifted(notes: &[Note], d_tick: i64, d_pitch: i32) -> Vec<Note> {
    notes
        .iter()
        .map(|n| Note {
            start: Ticks(n.start.0.saturating_add_signed(d_tick)),
            pitch: (i32::from(n.pitch) + d_pitch).clamp(0, i32::from(u8::MAX)) as u8,
            ..n.clone()
        })
        .collect()
}

/// Adds a note, trimming what it lands on. `None` when it does not fit before the end of the song.
pub fn add_note(all: &[Note], note: Note, song_ticks: Ticks) -> Option<EditOutcome> {
    let id = note.id.clone();
    let notes = apply_edit(all, &NoteEdit { remove: vec![], upsert: vec![note], limit: song_ticks });
    notes.iter().any(|n| n.id == id).then(|| EditOutcome { notes, created: vec![id] })
}

/// Deletes the named notes. `None` when none of them exist.
pub fn delete_notes<S: AsRef<str>>(all: &[Note], ids: &[S]) -> Option<Vec<Note>> {
    let gone: HashSet<&str> = ids.iter().map(AsRef::as_ref).collect();
    if !all.iter().any(|n| gone.contains(n.id.as_str())) {
        return None;
    }
    let remove = gone.into_iter().map(str::to_owned).collect();
    Some(apply_edit(all, &NoteEdit { remove, upsert: vec![], limit: NO_LIMIT }))
}

/// Moves the selected notes by semitones as a group: when one hits the top or bottom of the keyboard
/// they all stop.
pub fn transpose_notes<S: AsRef<str>>(
    all: &[Note],
    ids: &[S],
    semitones: i32,
    song_ticks: Ticks,
) -> Option<Shifted<i32>> {
    let sel = by_ids(all, ids);
    let delta = clamp_pitch_delta(&sel, semitones);
    if sel.is_empty() || delta == 0 {
        return None;
    }
    let edit =
        NoteEdit { remove: vec![], upsert: shifted(&sel, 0, delta), limit: edit_limit(song_ticks, &sel) };
    Some(Shifted { notes: apply_edit(all, &edit), delta })
}

/// Moves the selected notes in time as a group, never before tick 0 or past the end.
pub fn nudge_notes<S: AsRef<str>>(
    all: &[Note],
    ids: &[S],
    ticks: i64,
    song_ticks: Ticks,
) -> Option<Shifted<i64>> {
    let sel = by_ids(all, ids);
    let limit = edit_limit(song_ticks, &sel);
    let delta = clamp_time_delta(&sel, ticks, limit);
    if sel.is_empty() || delta == 0 {
        return None;
    }
    let edit = NoteEdit { remove: vec![], upsert: shifted(&sel, delta, 0), limit };
    Some(Shifted { notes: apply_edit(all, &edit), delta })
}

/// One copied note, relative to the clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipNote {
    pub pitch: u8,
    /// Ticks after the earliest copied note's start.
    pub offset: Ticks,
    pub duration: Ticks,
    pub velocity: u8,
}

/// Copied notes, independent of where they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub notes: Vec<ClipNote>,
    /// From the earliest start to the latest end.
    pub span: Ticks,
}

/// Copies notes into a position-independent clip. `None` when there is nothing to copy.
pub fn make_clip(notes: &[Note]) -> Option<Clip> {
    let first = notes.iter().map(|n| n.start).min()?;
    let last = notes.iter().map(note_end).max().unwrap_or(first);
    let mut sorted: Vec<&Note> = notes.iter().collect();
    sorted.sort_by_key(|n| (n.start, n.pitch));
    Some(Clip {
        notes: sorted
            .into_iter()
            .map(|n| ClipNote {
                pitch: n.pitch,
                offset: n.start - first,
                duration: n.duration,
                velocity: n.velocity,
            })
            .collect(),
        span: last - first,
    })
}

/// Puts a clip's notes in at `at_tick` as new notes. Whatever sticks out past the end of the song is
/// clipped or left out. `None` when none of it fits.
pub fn paste_clip(
    all: &[Note],
    clip: &Clip,
    at_tick: Ticks,
    song_ticks: Ticks,
    make_id: &mut impl FnMut() -> String,
) -> Option<EditOutcome> {
    let fresh: Vec<Note> = clip
        .notes
        .iter()
        .map(|c| Note {
            id: make_id(),
            pitch: c.pitch,
            start: at_tick + c.offset,
            duration: c.duration,
            velocity: c.velocity,
        })
        .collect();
    let notes = apply_edit(all, &NoteEdit { remove: vec![], upsert: fresh.clone(), limit: song_ticks });
    let kept: HashSet<&str> = notes.iter().map(|n| n.id.as_str()).collect();
    let created: Vec<String> =
        fresh.into_iter().map(|n| n.id).filter(|id| kept.contains(id.as_str())).collect();
    (!created.is_empty()).then_some(EditOutcome { notes, created })
}

/// Copies the selection to just after itself (one selection length later); the copies become the
/// selection.
pub fn duplicate_notes<S: AsRef<str>>(
    all: &[Note],
    ids: &[S],
    song_ticks: Ticks,
    make_id: &mut impl FnMut() -> String,
) -> Option<EditOutcome> {
    let sel = by_ids(all, ids);
    let clip = make_clip(&sel)?;
    let first = sel.iter().map(|n| n.start).min()?;
    paste_clip(all, &clip, first + clip.span, song_ticks, make_id)
}

#[cfg(test)]
mod tests {
    use super::super::overlap::test_util::{get, ids, nv};
    use super::*;

    const SONG: Ticks = Ticks(3840 * 2);
    const NONE: [&str; 0] = [];

    fn n(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
        nv(id, pitch, start, duration, 90)
    }

    fn id_maker() -> impl FnMut() -> String {
        let mut i = 0;
        move || {
            i += 1;
            format!("new{i}")
        }
    }

    fn spans(notes: &[Note]) -> Vec<(u8, u64, u64)> {
        notes.iter().map(|q| (q.pitch, q.start.0, q.duration.0)).collect()
    }

    #[test]
    fn pitch_clamp_stops_the_group_at_the_edge() {
        let group = [n("a", 10, 100, 200), n("b", 120, 400, 500)];
        assert_eq!(clamp_pitch_delta(&group, 5), 5);
        assert_eq!(clamp_pitch_delta(&group, 12), 7);
        assert_eq!(clamp_pitch_delta(&group, -12), -10);
        assert_eq!(clamp_pitch_delta(&[], 3), 0);
    }

    #[test]
    fn time_clamp_never_before_zero_never_past_the_limit() {
        let group = [n("a", 10, 100, 200), n("b", 120, 400, 500)];
        assert_eq!(clamp_time_delta(&group, -1000, Ticks(2000)), -100);
        assert_eq!(clamp_time_delta(&group, 5000, Ticks(2000)), 1100);
        assert_eq!(clamp_time_delta(&group, 50, Ticks(2000)), 50);
        // Already past this limit: only moves earlier.
        assert_eq!(clamp_time_delta(&group, 50, Ticks(300)), 0);
    }

    #[test]
    fn add_trims_what_it_lands_on() {
        let out = add_note(&[n("x", 60, 0, 960)], n("new", 60, 480, 480), SONG).unwrap();
        assert_eq!(out.created, ["new"]);
        assert_eq!(get(&out.notes, "x").unwrap().duration, Ticks(480));
    }

    #[test]
    fn add_is_refused_past_the_end_and_cut_at_the_end() {
        assert_eq!(add_note(&[], n("new", 60, SONG.0, 480), SONG), None);
        assert_eq!(
            add_note(&[], n("new", 60, SONG.0 - 100, 480), SONG).unwrap().notes[0].duration,
            Ticks(100)
        );
    }

    #[test]
    fn delete_removes_named_notes_and_reports_nothing_to_do() {
        let all = [n("a", 60, 0, 100), n("b", 62, 0, 100)];
        assert_eq!(ids(&delete_notes(&all, &["a"]).unwrap()), ["b"]);
        assert_eq!(delete_notes(&all, &["zzz"]), None);
        assert_eq!(delete_notes(&all, &NONE), None);
    }

    fn transpose_all() -> Vec<Note> {
        vec![n("a", 60, 0, 480), n("b", 64, 480, 480), n("c", 70, 0, 480)]
    }

    #[test]
    fn transpose_moves_the_selection_and_leaves_the_rest() {
        let out = transpose_notes(&transpose_all(), &["a", "b"], 1, SONG).unwrap();
        assert_eq!(out.delta, 1);
        let got: Vec<(&str, u8)> = out.notes.iter().map(|q| (q.id.as_str(), q.pitch)).collect();
        assert_eq!(got, [("a", 61), ("c", 70), ("b", 65)]);
    }

    #[test]
    fn transpose_by_an_octave() {
        let out = transpose_notes(&transpose_all(), &["a"], -12, SONG).unwrap();
        assert_eq!(get(&out.notes, "a").unwrap().pitch, 48);
    }

    #[test]
    fn transpose_stops_at_the_top_together() {
        let top = [n("a", 127, 0, 100), n("b", 120, 0, 100)];
        assert_eq!(transpose_notes(&top, &["a", "b"], 1, SONG), None);
        let near = [n("a", 125, 0, 100), n("b", 120, 0, 100)];
        assert_eq!(transpose_notes(&near, &["a", "b"], 12, SONG).unwrap().delta, 2);
    }

    #[test]
    fn transpose_trims_a_same_pitch_note_it_lands_on() {
        let out = transpose_notes(&[n("a", 60, 0, 480), n("x", 61, 240, 480)], &["a"], 1, SONG).unwrap();
        // x started inside a's new span and ended after it: its start moves to where a ends.
        assert_eq!(get(&out.notes, "x"), Some(&n("x", 61, 480, 240)));
        assert_eq!(get(&out.notes, "a"), Some(&n("a", 61, 0, 480)));
    }

    #[test]
    fn transpose_does_nothing_without_a_selection() {
        assert_eq!(transpose_notes(&transpose_all(), &NONE, 1, SONG), None);
    }

    fn starts(notes: &[Note]) -> Vec<u64> {
        notes.iter().map(|q| q.start.0).collect()
    }

    #[test]
    fn nudge_shifts_the_selection_in_time() {
        let all = [n("a", 60, 240, 480), n("b", 64, 960, 480)];
        let out = nudge_notes(&all, &["a", "b"], 240, SONG).unwrap();
        assert_eq!(starts(&out.notes), [480, 1200]);
    }

    #[test]
    fn nudge_stops_at_zero_as_a_group() {
        let all = [n("a", 60, 240, 480), n("b", 64, 960, 480)];
        let out = nudge_notes(&all, &["a", "b"], -1000, SONG).unwrap();
        assert_eq!(out.delta, -240);
        assert_eq!(starts(&out.notes), [0, 720]);
        assert_eq!(nudge_notes(&[n("a", 60, 0, 10)], &["a"], -240, SONG), None);
    }

    #[test]
    fn nudge_stops_at_the_end_of_the_song() {
        let out = nudge_notes(&[n("a", 60, SONG.0 - 300, 200)], &["a"], 960, SONG).unwrap();
        assert_eq!(out.notes[0], n("a", 60, SONG.0 - 200, 200));
        assert_eq!(nudge_notes(&[n("a", 60, SONG.0 - 200, 200)], &["a"], 960, SONG), None);
    }

    #[test]
    fn nudge_a_note_past_the_song_can_move_earlier_but_not_later() {
        let long = [n("a", 60, SONG.0 - 100, 400)];
        assert_eq!(nudge_notes(&long, &["a"], 240, SONG), None);
        assert_eq!(nudge_notes(&long, &["a"], -240, SONG).unwrap().notes[0].start, Ticks(SONG.0 - 340));
    }

    fn clip_all() -> Vec<Note> {
        vec![n("a", 60, 960, 480), n("b", 64, 1200, 960), n("z", 70, 5000, 100)]
    }

    #[test]
    fn a_clip_is_position_independent() {
        let clip = make_clip(&clip_all()[..2]).unwrap();
        assert_eq!(
            clip.notes,
            [
                ClipNote { pitch: 60, offset: Ticks(0), duration: Ticks(480), velocity: 90 },
                ClipNote { pitch: 64, offset: Ticks(240), duration: Ticks(960), velocity: 90 },
            ]
        );
        assert_eq!(clip.span, Ticks(1200));
        assert_eq!(make_clip(&[]), None);
    }

    #[test]
    fn paste_puts_fresh_notes_at_the_playhead() {
        let clip = make_clip(&clip_all()[..2]).unwrap();
        let out = paste_clip(&[], &clip, Ticks(3840), SONG, &mut id_maker()).unwrap();
        assert_eq!(out.created, ["new1", "new2"]);
        assert_eq!(spans(&out.notes), [(60, 3840, 480), (64, 4080, 960)]);
    }

    #[test]
    fn paste_clips_to_the_end_and_drops_what_starts_after_it() {
        let clip = make_clip(&clip_all()[..2]).unwrap();
        let out = paste_clip(&[], &clip, Ticks(SONG.0 - 300), SONG, &mut id_maker()).unwrap();
        assert_eq!(out.notes.len(), 2);
        assert!(out.notes.iter().all(|q| note_end(q) <= SONG));
        let late = paste_clip(&[], &clip, Ticks(SONG.0 - 100), SONG, &mut id_maker()).unwrap();
        // The second note would start after the end.
        assert_eq!(late.created, ["new1"]);
        assert_eq!(paste_clip(&[], &clip, SONG, SONG, &mut id_maker()), None);
    }

    #[test]
    fn paste_onto_existing_notes_trims_them() {
        let clip = make_clip(&[n("a", 60, 0, 480)]).unwrap();
        let out = paste_clip(&[n("x", 60, 0, 960)], &clip, Ticks(480), SONG, &mut id_maker()).unwrap();
        assert_eq!(get(&out.notes, "x").unwrap().duration, Ticks(480));
    }

    #[test]
    fn duplicate_places_copies_right_after_the_selection() {
        let out = duplicate_notes(&clip_all(), &["a", "b"], SONG, &mut id_maker()).unwrap();
        assert_eq!(out.created.len(), 2);
        let copies: Vec<Note> = out.notes.iter().filter(|q| out.created.contains(&q.id)).cloned().collect();
        assert_eq!(spans(&copies), [(60, 2160, 480), (64, 2400, 960)]);
        assert_eq!(out.notes.len(), 5);
    }

    #[test]
    fn duplicate_with_no_room_or_no_selection_does_nothing() {
        assert_eq!(duplicate_notes(&[n("a", 60, SONG.0 - 100, 100)], &["a"], SONG, &mut id_maker()), None);
        assert_eq!(duplicate_notes(&clip_all(), &NONE, SONG, &mut id_maker()), None);
    }
}
