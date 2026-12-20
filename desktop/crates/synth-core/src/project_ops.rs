//! Edits to a [`Project`] (ports `src/core/project-ops.ts`, plan T5.1). Each function edits in place
//! and returns `true` when it changed something; a refused request returns `false` and leaves the
//! project untouched (the TS version returned the same object, which the store read as "nothing
//! happened").

use crate::contracts::{MAX_TRACKS, Patch, Project, TRACK_COLOURS, Track, new_id};

/// Longest track name, in UTF-16 code units as the schema counts them.
const MAX_NAME_UNITS: usize = 40;

/// Appends a track, copying the sound of `patch_from` when given. Refused at [`MAX_TRACKS`].
pub fn add_track(p: &mut Project, patch_from: Option<&Track>) -> bool {
    if p.tracks.len() >= MAX_TRACKS {
        return false;
    }
    let patch = patch_from.map_or_else(Patch::default, |t| t.patch.clone());
    let colour = next_colour(p);
    p.tracks.push(Track { colour, ..Track::new(p.tracks.len(), patch) });
    true
}

/// First palette colour no track uses, so colours stay distinct as tracks come and go.
fn next_colour(p: &Project) -> String {
    TRACK_COLOURS
        .iter()
        .find(|c| !p.tracks.iter().any(|t| t.colour == **c))
        .unwrap_or(&TRACK_COLOURS[p.tracks.len() % TRACK_COLOURS.len()])
        .to_string()
}

/// Copy of a track (sound, notes, fader) inserted right after it, with fresh ids and solo off.
pub fn duplicate_track(p: &mut Project, id: &str) -> bool {
    let Some(i) = index_of(p, id) else { return false };
    if p.tracks.len() >= MAX_TRACKS {
        return false;
    }
    let colour = next_colour(p);
    let src = &p.tracks[i];
    let mut copy = Track {
        id: new_id("trk"),
        name: truncate_utf16(&format!("{} copy", src.name), MAX_NAME_UNITS),
        colour,
        solo: false,
        ..src.clone()
    };
    for n in &mut copy.notes {
        n.id = new_id("note");
    }
    p.tracks.insert(i + 1, copy);
    true
}

/// Removes a track. A project always keeps at least one, so there is always something to play and edit.
pub fn remove_track(p: &mut Project, id: &str) -> bool {
    if p.tracks.len() <= 1 {
        return false;
    }
    let Some(i) = index_of(p, id) else { return false };
    p.tracks.remove(i);
    true
}

/// Moves a track to `to_index`, clamped to the track list.
pub fn move_track(p: &mut Project, id: &str, to_index: isize) -> bool {
    let Some(from) = index_of(p, id) else { return false };
    let last = p.tracks.len() - 1;
    let to = usize::try_from(to_index).map_or(0, |t| t.min(last));
    if from == to {
        return false;
    }
    let t = p.tracks.remove(from);
    p.tracks.insert(to, t);
    true
}

/// Applies `change` to a track. The track keeps its id whatever `change` does.
pub fn update_track(p: &mut Project, id: &str, change: impl FnOnce(&mut Track)) -> bool {
    let Some(i) = index_of(p, id) else { return false };
    let track = &mut p.tracks[i];
    change(track);
    id.clone_into(&mut track.id);
    true
}

fn index_of(p: &Project, id: &str) -> Option<usize> {
    p.tracks.iter().position(|t| t.id == id)
}

/// The longest prefix of `s` that fits in `max` UTF-16 code units, like JavaScript's `slice(0, max)`
/// but never splitting a character.
fn truncate_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    s.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::contracts::{Note, Ticks};

    fn with_tracks(n: usize) -> Project {
        let mut p = Project::default();
        while p.tracks.len() < n {
            assert!(add_track(&mut p, None));
        }
        p
    }

    fn ids(p: &Project) -> Vec<String> {
        p.tracks.iter().map(|t| t.id.clone()).collect()
    }

    #[test]
    fn adds_tracks_up_to_the_maximum_then_refuses() {
        let mut p = with_tracks(MAX_TRACKS);
        assert_eq!(p.tracks.len(), MAX_TRACKS);
        let before = p.clone();
        assert!(!add_track(&mut p, None));
        assert_eq!(p, before);
        assert_eq!(p.tracks.iter().map(|t| &t.id).collect::<HashSet<_>>().len(), MAX_TRACKS);
        assert_eq!(p.tracks.iter().map(|t| &t.colour).collect::<HashSet<_>>().len(), MAX_TRACKS);
        p.validate().unwrap();
    }

    #[test]
    fn adding_can_copy_a_sound_and_reuses_freed_colours() {
        let mut p = with_tracks(3);
        p.tracks[0].patch.name = "Bass".into();
        let second = p.tracks[1].id.clone();
        assert!(remove_track(&mut p, &second));
        let src = p.tracks[0].clone();
        assert!(add_track(&mut p, Some(&src)));
        let added = &p.tracks[2];
        assert_eq!(added.patch, src.patch);
        assert_eq!(added.colour, TRACK_COLOURS[1]);
        assert_eq!(added.notes.len(), 0);
    }

    #[test]
    fn duplicates_a_track_after_the_original_with_its_own_ids() {
        let mut p = with_tracks(2);
        let src_id = p.tracks[0].id.clone();
        assert!(update_track(&mut p, &src_id, |t| {
            t.notes = vec![Note {
                id: "n1".into(),
                pitch: 60,
                start: Ticks(0),
                duration: Ticks(480),
                velocity: 90,
            }];
            t.solo = true;
            t.volume_db = -4.0;
        }));
        let before = p.clone();
        assert!(duplicate_track(&mut p, &src_id));
        let copy = &p.tracks[1];
        assert_eq!(p.tracks.len(), 3);
        assert_ne!(copy.id, src_id);
        assert_eq!(copy.name, "Track 1 copy");
        assert_eq!(copy.volume_db, -4.0);
        assert!(!copy.solo);
        assert_eq!((copy.notes[0].pitch, copy.notes[0].start), (60, Ticks(0)));
        assert_ne!(copy.notes[0].id, "n1");
        assert_eq!(copy.patch, before.tracks[0].patch);
        assert_eq!(p.tracks[0], before.tracks[0]);
        p.validate().unwrap();
    }

    #[test]
    fn duplicate_names_stay_within_the_limit() {
        let mut p = Project::default();
        let id = p.tracks[0].id.clone();
        update_track(&mut p, &id, |t| t.name = "é".repeat(40));
        assert!(duplicate_track(&mut p, &id));
        assert_eq!(p.tracks[1].name, "é".repeat(40));
        assert_eq!(truncate_utf16("ab\u{1F3B9}", 3), "ab");
    }

    #[test]
    fn refuses_to_duplicate_past_the_maximum_or_an_unknown_track() {
        let mut p = with_tracks(MAX_TRACKS);
        let first = p.tracks[0].id.clone();
        assert!(!duplicate_track(&mut p, &first));
        let mut p = with_tracks(2);
        assert!(!duplicate_track(&mut p, "nope"));
        assert_eq!(p.tracks.len(), 2);
    }

    #[test]
    fn removes_tracks_but_always_keeps_one() {
        let mut p = with_tracks(2);
        let [a, b] = [p.tracks[0].id.clone(), p.tracks[1].id.clone()];
        assert!(!remove_track(&mut p, "nope"));
        assert!(remove_track(&mut p, &a));
        assert_eq!(ids(&p), std::slice::from_ref(&b));
        assert!(!remove_track(&mut p, &b));
        assert_eq!(p.tracks.len(), 1);
    }

    #[test]
    fn reorders_tracks_and_clamps_the_destination() {
        let start = with_tracks(3);
        let [a, b, c] = [0, 1, 2].map(|i| start.tracks[i].id.clone());
        let moved = |id: &str, to: isize| {
            let mut out = start.clone();
            move_track(&mut out, id, to).then(|| ids(&out))
        };
        assert_eq!(moved(&a, 2), Some(vec![b.clone(), c.clone(), a.clone()]));
        assert_eq!(moved(&c, -5), Some(vec![c.clone(), a.clone(), b.clone()]));
        assert_eq!(moved(&b, 99), Some(vec![a.clone(), c.clone(), b.clone()]));
        assert_eq!(moved(&a, 0), None);
        assert_eq!(moved("nope", 1), None);
    }

    #[test]
    fn update_keeps_the_id_and_refuses_unknown_tracks() {
        let mut p = Project::default();
        let id = p.tracks[0].id.clone();
        assert!(update_track(&mut p, &id, |t| {
            t.id = "other".into();
            t.mute = true;
        }));
        assert_eq!(p.tracks[0].id, id);
        assert!(p.tracks[0].mute);
        assert!(!update_track(&mut p, "nope", |t| t.mute = false));
    }
}
