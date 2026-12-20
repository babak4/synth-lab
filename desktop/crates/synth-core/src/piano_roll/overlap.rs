//! Note validity and the same-pitch overlap policy (ports `src/core/piano-roll/overlap.ts`, plan T5.3b).
//!
//! Overlap: TRIM, last edit wins. Two notes of the same pitch never overlap. When an edit (add, move,
//! resize, paste, duplicate, nudge, transpose) leaves an edited note on top of another note of the same
//! pitch, the OTHER note gives way:
//! - it starts before the edited note: it is cut short at the edited note's start (a tail that would
//!   stick out beyond the edited note is dropped);
//! - it starts inside the edited note and ends inside it: it is removed;
//! - it starts inside the edited note and ends after it: its start moves to the edited note's end.
//!
//! Edited notes that overlap each other resolve the same way, later start winning. A gesture is never
//! refused halfway, the result is always valid, the preview is what is committed, and one undo step
//! restores every trimmed note.
//!
//! Validity: every edited note is normalised (pitch 0 to 127, velocity 1 to 127, duration at least one
//! tick, ending no later than the edit's `limit`). A note that would start at or after `limit` is
//! dropped. Only notes the user touches are ever normalised.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::contracts::project::Note;
use crate::contracts::time::Ticks;

pub const PITCH_LOW: u8 = 0;
pub const PITCH_HIGH: u8 = 127;
pub const VELOCITY_LOW: u8 = 1;
pub const VELOCITY_HIGH: u8 = 127;
pub const DEFAULT_VELOCITY: u8 = 100;

/// No limit: for edits that only remove notes.
pub const NO_LIMIT: Ticks = Ticks(u64::MAX);

/// The tick just after the note ends.
pub fn note_end(n: &Note) -> Ticks {
    Ticks(n.start.0.saturating_add(n.duration.0))
}

/// A valid copy of `n` that ends by `limit`, or `None` when it would start at or after `limit`.
pub fn normalize_note(n: &Note, limit: Ticks) -> Option<Note> {
    if n.start >= limit {
        return None;
    }
    let duration = n.duration.0.max(1).min(limit.0 - n.start.0);
    Some(Note {
        duration: Ticks(duration),
        pitch: n.pitch.clamp(PITCH_LOW, PITCH_HIGH),
        velocity: n.velocity.clamp(VELOCITY_LOW, VELOCITY_HIGH),
        ..n.clone()
    })
}

/// Canonical order: by start, then pitch, then id. Edits keep notes in this order so undo restores it.
pub fn sort_notes(notes: &mut [Note]) {
    notes.sort_by(|a, b| (a.start, a.pitch, &a.id).cmp(&(b.start, b.pitch, &b.id)));
}

fn overlaps(a: &Note, b: &Note) -> bool {
    a.start < note_end(b) && b.start < note_end(a)
}

/// Notes grouped by pitch, each group in its original order.
fn by_pitch(notes: Vec<Note>) -> BTreeMap<u8, Vec<Note>> {
    let mut map: BTreeMap<u8, Vec<Note>> = BTreeMap::new();
    for n in notes {
        map.entry(n.pitch).or_default().push(n);
    }
    map
}

/// Makes the edited notes disjoint per pitch: later start wins, equal starts: later in the list wins.
fn settle_edited(edited: Vec<Note>) -> Vec<Note> {
    let mut out = Vec::with_capacity(edited.len());
    for (_, mut list) in by_pitch(edited) {
        // Stable sort keeps list order between equal starts.
        list.sort_by_key(|n| n.start);
        let mut kept: Vec<Note> = Vec::with_capacity(list.len());
        for n in list {
            if let Some(prev) = kept.last_mut()
                && note_end(prev) > n.start
            {
                if prev.start == n.start {
                    kept.pop();
                } else {
                    prev.duration = n.start - prev.start;
                }
            }
            kept.push(n);
        }
        out.extend(kept);
    }
    out
}

/// `others` are the notes the edit did not touch, `edited` its normalised result. Returns the others,
/// trimmed or removed where an edited note lies on them, followed by the edited notes.
pub fn resolve_overlaps(others: Vec<Note>, edited: Vec<Note>) -> Vec<Note> {
    let settled = settle_edited(edited);
    let mut groups: HashMap<u8, Vec<&Note>> = HashMap::new();
    for n in &settled {
        groups.entry(n.pitch).or_default().push(n);
    }
    for list in groups.values_mut() {
        list.sort_by_key(|n| n.start);
    }

    let mut result = Vec::with_capacity(others.len() + settled.len());
    for o in others {
        let pitch = o.pitch;
        let mut cur = Some(o);
        if let Some(list) = groups.get(&pitch) {
            for e in list {
                let Some(c) = cur.as_mut() else { break };
                if !overlaps(c, e) {
                    continue;
                }
                if c.start < e.start {
                    c.duration = e.start - c.start;
                } else if note_end(c) <= note_end(e) {
                    cur = None;
                } else {
                    c.duration = note_end(c) - note_end(e);
                    c.start = note_end(e);
                }
            }
        }
        result.extend(cur);
    }
    result.extend(settled);
    result
}

/// One edit to a track's notes.
#[derive(Debug, Clone)]
pub struct NoteEdit {
    /// Ids of notes to take out.
    pub remove: Vec<String>,
    /// Notes to put in: new ones, or replacements for existing ones with the same id.
    pub upsert: Vec<Note>,
    /// Notes may not end after this tick.
    pub limit: Ticks,
}

/// Applies an edit to a track's notes: normalise, resolve overlaps, keep the canonical order.
pub fn apply_edit(all: &[Note], edit: &NoteEdit) -> Vec<Note> {
    let gone: HashSet<&str> =
        edit.remove.iter().map(String::as_str).chain(edit.upsert.iter().map(|n| n.id.as_str())).collect();
    let others = all.iter().filter(|n| !gone.contains(n.id.as_str())).cloned().collect();
    let edited = edit.upsert.iter().filter_map(|n| normalize_note(n, edit.limit)).collect();
    let mut out = resolve_overlaps(others, edited);
    sort_notes(&mut out);
    out
}

/// The end of the timeline an edit may use: the song, or farther if touched notes already ran past it.
pub fn edit_limit(song_ticks: Ticks, touched: &[Note]) -> Ticks {
    touched.iter().map(note_end).fold(song_ticks, Ticks::max)
}

/// What one edit did to a track: old versions of notes it removed or changed, new versions of those
/// it added or changed. This is what an undo step stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteDiff {
    pub removed: Vec<Note>,
    pub added: Vec<Note>,
}

impl NoteDiff {
    /// The diff that undoes this one.
    #[must_use]
    pub fn inverted(self) -> NoteDiff {
        NoteDiff { removed: self.added, added: self.removed }
    }
}

fn same_note(a: &Note, b: &Note) -> bool {
    a.pitch == b.pitch && a.start == b.start && a.duration == b.duration && a.velocity == b.velocity
}

/// The difference between two note lists, or `None` when they hold the same notes.
pub fn diff_notes(before: &[Note], after: &[Note]) -> Option<NoteDiff> {
    let old: HashMap<&str, &Note> = before.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut seen = HashSet::new();
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for n in after {
        match old.get(n.id.as_str()) {
            None => added.push(n.clone()),
            Some(o) => {
                seen.insert(n.id.as_str());
                if !same_note(o, n) {
                    removed.push((*o).clone());
                    added.push(n.clone());
                }
            }
        }
    }
    removed.extend(before.iter().filter(|o| !seen.contains(o.id.as_str())).cloned());
    (!removed.is_empty() || !added.is_empty()).then_some(NoteDiff { removed, added })
}

/// Does the diff: takes out every note it mentions and puts the added ones in.
pub fn apply_diff(notes: &[Note], d: &NoteDiff) -> Vec<Note> {
    let ids: HashSet<&str> = d.removed.iter().chain(&d.added).map(|n| n.id.as_str()).collect();
    let mut out: Vec<Note> =
        notes.iter().filter(|n| !ids.contains(n.id.as_str())).chain(&d.added).cloned().collect();
    sort_notes(&mut out);
    out
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::*;

    pub fn n(id: &str, pitch: u8, start: u64, duration: u64) -> Note {
        nv(id, pitch, start, duration, 100)
    }

    pub fn nv(id: &str, pitch: u8, start: u64, duration: u64, velocity: u8) -> Note {
        Note { id: id.to_owned(), pitch, start: Ticks(start), duration: Ticks(duration), velocity }
    }

    pub fn get<'a>(notes: &'a [Note], id: &str) -> Option<&'a Note> {
        notes.iter().find(|x| x.id == id)
    }

    pub fn ids(notes: &[Note]) -> Vec<&str> {
        notes.iter().map(|x| x.id.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{get, ids, n, nv};
    use super::*;

    const LIMIT: Ticks = Ticks(3840 * 4);

    /// No two notes of one pitch overlap, and every note is valid.
    fn assert_valid(notes: &[Note], limit: Ticks) {
        for a in notes {
            assert!(a.duration.0 >= 1);
            assert!(note_end(a) <= limit);
            assert!(a.pitch <= 127);
            assert!((1..=127).contains(&a.velocity));
        }
        for (i, a) in notes.iter().enumerate() {
            for b in &notes[i + 1..] {
                assert!(a.pitch != b.pitch || !overlaps(a, b), "{} overlaps {}", a.id, b.id);
            }
        }
    }

    fn edit(others: Vec<Note>, edited: Vec<Note>) -> Vec<Note> {
        let mut out = resolve_overlaps(others, edited);
        sort_notes(&mut out);
        out
    }

    #[test]
    fn normalize_leaves_a_valid_note_untouched() {
        let a = n("a", 60, 0, 480);
        assert_eq!(normalize_note(&a, LIMIT), Some(a));
    }

    #[test]
    fn normalize_clamps_pitch_and_velocity() {
        let out = normalize_note(&nv("a", 200, 0, 100, 255), LIMIT).unwrap();
        assert_eq!((out.pitch, out.start, out.duration, out.velocity), (127, Ticks(0), Ticks(100), 127));
        assert_eq!(normalize_note(&nv("a", 0, 11, 100, 0), LIMIT).unwrap().velocity, 1);
    }

    #[test]
    fn normalize_never_leaves_a_zero_length() {
        assert_eq!(normalize_note(&n("a", 60, 0, 0), LIMIT).unwrap().duration, Ticks(1));
    }

    #[test]
    fn normalize_cuts_at_the_limit_and_refuses_notes_starting_there() {
        assert_eq!(normalize_note(&n("a", 60, LIMIT.0 - 100, 960), LIMIT).unwrap().duration, Ticks(100));
        assert_eq!(normalize_note(&n("a", 60, LIMIT.0, 960), LIMIT), None);
        assert_eq!(normalize_note(&n("a", 60, LIMIT.0 + 5, 960), LIMIT), None);
    }

    #[test]
    fn a_note_on_another_pitch_is_never_touched() {
        let out = edit(vec![n("o", 61, 0, 960)], vec![n("e", 60, 0, 960)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 61, 0, 960)));
    }

    #[test]
    fn touching_end_to_start_is_not_an_overlap() {
        let out = edit(vec![n("o", 60, 0, 480)], vec![n("e", 60, 480, 480)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 0, 480)));
    }

    #[test]
    fn the_earlier_note_is_cut_where_the_edited_note_begins() {
        let out = edit(vec![n("o", 60, 0, 960)], vec![n("e", 60, 480, 960)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 0, 480)));
        assert_eq!(get(&out, "e"), Some(&n("e", 60, 480, 960)));
    }

    #[test]
    fn a_swallowed_note_is_removed() {
        let out = edit(vec![n("o", 60, 480, 240)], vec![n("e", 60, 0, 960)]);
        assert_eq!(get(&out, "o"), None);
    }

    #[test]
    fn a_note_starting_inside_and_ending_after_moves_its_start_to_the_edited_end() {
        let out = edit(vec![n("o", 60, 480, 960)], vec![n("e", 60, 0, 720)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 720, 720)));
    }

    #[test]
    fn a_note_dropped_inside_a_longer_one_cuts_it_and_drops_the_tail() {
        let out = edit(vec![n("o", 60, 0, 1920)], vec![n("e", 60, 480, 240)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 0, 480)));
    }

    #[test]
    fn an_identical_note_on_the_same_spot_replaces_the_old_one() {
        let out = edit(vec![n("o", 60, 480, 480)], vec![n("e", 60, 480, 480)]);
        assert_eq!(ids(&out), ["e"]);
    }

    #[test]
    fn overlapping_edited_notes_later_start_wins_then_later_in_list() {
        let out = edit(vec![], vec![n("e1", 60, 0, 960), n("e2", 60, 480, 960)]);
        assert_eq!(get(&out, "e1").unwrap().duration, Ticks(480));
        let same = edit(vec![], vec![n("e1", 60, 0, 960), n("e2", 60, 0, 240)]);
        assert_eq!(ids(&same), ["e2"]);
    }

    #[test]
    fn many_edited_notes_over_one_long_note_cut_it_once() {
        let out = edit(
            vec![n("o", 60, 0, 4000)],
            vec![n("e1", 60, 480, 240), n("e2", 60, 960, 240), n("e3", 60, 1440, 240)],
        );
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 0, 480)));
        assert_valid(&out, NO_LIMIT);
    }

    #[test]
    fn a_note_trimmed_at_its_head_can_be_hit_by_the_next_edited_note() {
        let out = edit(vec![n("o", 60, 100, 2000)], vec![n("e1", 60, 0, 500), n("e2", 60, 800, 500)]);
        assert_eq!(get(&out, "o"), Some(&n("o", 60, 500, 300)));
        assert_valid(&out, NO_LIMIT);
    }

    #[test]
    fn randomised_edits_always_leave_a_valid_overlap_free_track() {
        let mut seed: i64 = 12345;
        let mut rnd = |k: i64| {
            seed = (seed.wrapping_mul(1_103_515_245) + 12345) & 0x7fff_ffff;
            seed % k
        };
        let mut notes: Vec<Note> = Vec::new();
        for _ in 0..400 {
            let count = 1 + rnd(3);
            // Duplicate ids inside one edit are a caller bug; keep the last.
            let mut upsert: Vec<Note> = Vec::new();
            for _ in 0..count {
                let id = format!("n{}", rnd(60));
                let pitch = 60 + rnd(3) as u8;
                let start = (rnd(i64::try_from(LIMIT.0).unwrap() + 500) - 200).max(0) as u64;
                let duration = (rnd(2000) - 100).max(0) as u64;
                let velocity = (rnd(200) - 20).clamp(0, 255) as u8;
                upsert.retain(|u| u.id != id);
                upsert.push(nv(&id, pitch, start, duration, velocity));
            }
            let remove = if rnd(4) == 0 { vec![format!("n{}", rnd(60))] } else { vec![] };
            notes = apply_edit(&notes, &NoteEdit { remove, upsert, limit: LIMIT });
            assert_valid(&notes, LIMIT);
        }
    }

    #[test]
    fn apply_edit_removes_replaces_by_id_and_sorts() {
        let all = [n("a", 60, 960, 480), n("b", 62, 0, 480), n("c", 64, 480, 480)];
        let out = apply_edit(
            &all,
            &NoteEdit { remove: vec!["b".into()], upsert: vec![n("a", 60, 0, 240)], limit: LIMIT },
        );
        assert_eq!(ids(&out), ["a", "c"]);
        assert_eq!(out[0], n("a", 60, 0, 240));
    }

    #[test]
    fn apply_edit_leaves_untouched_notes_as_they_were_even_past_the_limit() {
        let far = n("far", 60, LIMIT.0 + 960, 480);
        let out = apply_edit(
            std::slice::from_ref(&far),
            &NoteEdit { remove: vec![], upsert: vec![n("x", 61, 0, 100)], limit: LIMIT },
        );
        assert_eq!(get(&out, "far"), Some(&far));
    }

    #[test]
    fn apply_edit_drops_an_upserted_note_that_cannot_fit() {
        let out = apply_edit(
            &[],
            &NoteEdit { remove: vec![], upsert: vec![n("x", 60, LIMIT.0, 100)], limit: LIMIT },
        );
        assert_eq!(out, Vec::<Note>::new());
    }

    #[test]
    fn edit_limit_grows_to_touched_notes_past_the_song() {
        assert_eq!(edit_limit(Ticks(1000), &[n("a", 60, 900, 300)]), Ticks(1200));
        assert_eq!(edit_limit(Ticks(1000), &[n("a", 60, 0, 300)]), Ticks(1000));
    }

    fn before() -> Vec<Note> {
        vec![n("a", 60, 0, 480), n("b", 62, 480, 480), n("c", 64, 960, 480)]
    }

    #[test]
    fn no_change_is_no_diff() {
        let b = before();
        assert_eq!(diff_notes(&b, &b.clone()), None);
    }

    #[test]
    fn diff_records_removed_changed_and_added_notes() {
        let after = [n("a", 60, 0, 240), n("c", 64, 960, 480), n("d", 65, 0, 480)];
        let d = diff_notes(&before(), &after).unwrap();
        let mut removed = ids(&d.removed);
        removed.sort_unstable();
        let mut added = ids(&d.added);
        added.sort_unstable();
        assert_eq!(removed, ["a", "b"]);
        assert_eq!(added, ["a", "d"]);
    }

    #[test]
    fn apply_then_invert_restores_the_original_notes_in_order() {
        let b = before();
        let after = apply_edit(
            &b,
            &NoteEdit { remove: vec!["c".into()], upsert: vec![n("a", 62, 400, 600)], limit: LIMIT },
        );
        let d = diff_notes(&b, &after).unwrap();
        assert_eq!(apply_diff(&b, &d), after);
        assert_eq!(apply_diff(&after, &d.inverted()), b);
    }
}
