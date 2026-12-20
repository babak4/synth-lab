//! Sequencer plan (ports `src/core/sequencer-plan.ts`, plan T5.2): the pure half of the scheduler.
//!
//! `SequencerPlan::advance(horizon, now, ...)` is called repeatedly with a horizon ahead of the audio
//! clock. It reads the project as it is *now* and returns the note-on, note-off and metronome events
//! whose audio time falls before the horizon, each exactly once. The audio layer only has to hand them to
//! the engines. Everything is computed from integer ticks, so it is unit-tested without audio, including
//! 30 simulated minutes of looping.
//!
//! Model
//! - `u` is the *unwrapped* tick: it counts up forever from the start of the count-in (u = -count-in),
//!   through u = 0 (the start position), across every loop wrap. The song tick is `u + offset`, where the
//!   offset changes at each wrap. Audio time is `anchor.time + (u - anchor.u) * seconds_per_tick`, where
//!   the anchor changes only when the tempo does. Both mappings are a single multiplication from an exact
//!   anchor, so no error accumulates however long the loop runs.
//! - Notes trigger only at their start tick ("no chasing"): starting in the middle of a note, or wrapping
//!   to a loop start that lies inside a note, does not play that note. A note that runs past the loop end
//!   is cut at the loop end and plays again from its start on the next pass.
//! - Note-offs are decided when they fall inside the window, from the note's *current* duration, so
//!   shortening, moving or deleting a sounding note releases it. A note added at or ahead of the playhead
//!   (even inside the already scheduled window) is picked up by the next call; a note that has
//!   disappeared is released immediately. Nothing can be left sounding.
//! - A loop edited so its end lies behind the playhead wraps to its start at once. Starting playback past
//!   the loop end plays on to the song end instead (the start position is respected).
//! - A tempo change takes effect from the first event not yet scheduled, so the timeline stays continuous.

use std::collections::{HashMap, VecDeque};

use crate::contracts::{LoopRegion, Note, Project, Seconds, Ticks, TimeSignature};
use crate::transport::{click_ticks, loop_ticks, seconds_per_tick, song_end_tick};

/// One scheduled event, on the audio clock.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanEvent {
    NoteOn { time: Seconds, track_id: String, note_id: String, pitch: u8, velocity: u8 },
    NoteOff { time: Seconds, track_id: String, note_id: String, pitch: u8 },
    Click { time: Seconds, accent: bool },
}

impl PlanEvent {
    pub fn time(&self) -> Seconds {
        match self {
            PlanEvent::NoteOn { time, .. }
            | PlanEvent::NoteOff { time, .. }
            | PlanEvent::Click { time, .. } => *time,
        }
    }
}

/// Where and when playback starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanStart {
    /// Song tick to start from.
    pub from_tick: Ticks,
    /// Audio-clock time of the start (of the count-in, if any).
    pub start_time: Seconds,
    /// Ticks of count-in before `from_tick` (0 for none).
    pub count_in_ticks: Ticks,
    pub tempo: f64,
}

/// The playhead at some audio time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanPosition {
    /// Song tick (fractional). During the count-in this is the start position.
    pub tick: f64,
    pub count_in: bool,
    pub ended: bool,
}

/// How far behind the audio clock `position_at` may be asked (covers any plausible output latency).
pub const PRUNE_GRACE_S: f64 = 0.5;

#[derive(Debug, Clone, Copy)]
struct TempoAnchor {
    u: i64,
    time: f64,
    bpm: f64,
}

#[derive(Debug, Clone, Copy)]
struct WrapAnchor {
    u: i64,
    /// Song tick = u + offset, from `u` on.
    offset: i64,
}

#[derive(Debug, Clone)]
struct Active {
    track_id: String,
    note_id: String,
    pitch: u8,
    on_u: i64,
    on_time: f64,
}

/// Notes by track id, then note id, as the project is at this call.
type NoteIndex<'a> = HashMap<&'a str, HashMap<&'a str, &'a Note>>;

/// A note that starts inside a slice, at unwrapped tick `u`.
struct Start<'a> {
    u: i64,
    track_id: &'a str,
    note: &'a Note,
}

/// The pure lookahead scheduler for one playback run. See the module docs for the model.
#[derive(Debug, Clone)]
pub struct SequencerPlan {
    /// Never empty; ordered by `u` and by `time`.
    tempos: VecDeque<TempoAnchor>,
    /// Never empty; ordered by `u`.
    wraps: VecDeque<WrapAnchor>,
    cursor_u: i64,
    /// Sounding notes in the order they started, at most one per (track, pitch).
    active: Vec<Active>,
    /// Notes triggered recently, keyed by (track id, note id), so a late-added note is caught up once.
    fired: HashMap<(String, String), i64>,
    ended: bool,
    /// The last slice was heading for a loop end (so a loop edited behind the playhead wraps at once).
    in_loop: bool,
    end_at: f64,
    end_song: i64,
    from_tick: i64,
}

impl SequencerPlan {
    pub fn new(start: PlanStart) -> Self {
        let from_tick = to_i64(start.from_tick);
        let u0 = -to_i64(start.count_in_ticks);
        SequencerPlan {
            tempos: VecDeque::from([TempoAnchor { u: u0, time: start.start_time.0, bpm: start.tempo }]),
            wraps: VecDeque::from([WrapAnchor { u: u0, offset: from_tick }]),
            cursor_u: u0,
            active: Vec::new(),
            fired: HashMap::new(),
            ended: false,
            in_loop: false,
            end_at: 0.0,
            end_song: 0,
            from_tick,
        }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Audio time at which the song end was reached (valid once `ended`).
    pub fn end_time(&self) -> Seconds {
        Seconds(self.end_at)
    }

    /// Notes the plan has started and not yet released, for tests and diagnostics.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    // Time mapping.

    /// Audio time of unwrapped tick `u` under the tempo in force there.
    pub fn time_of(&self, u: i64) -> Seconds {
        Seconds(self.time_at(u))
    }

    /// Unwrapped tick (fractional) playing at audio time `t`.
    pub fn u_at(&self, t: Seconds) -> f64 {
        self.u_at_f(t.0)
    }

    /// The playhead at audio time `t`.
    pub fn position_at(&self, t: Seconds) -> PlanPosition {
        let u = self.u_at_f(t.0);
        if u < 0.0 {
            return PlanPosition { tick: self.from_tick as f64, count_in: true, ended: false };
        }
        if self.ended && t.0 >= self.end_at {
            return PlanPosition { tick: self.end_song as f64, count_in: false, ended: true };
        }
        let offset = self.wraps.iter().rev().find(|w| w.u as f64 <= u).unwrap_or(&self.wraps[0]).offset;
        PlanPosition { tick: (u + offset as f64).max(0.0), count_in: false, ended: false }
    }

    fn time_at(&self, u: i64) -> f64 {
        let a = self.tempo_for(u);
        a.time + (u - a.u) as f64 * seconds_per_tick(a.bpm)
    }

    fn u_at_f(&self, t: f64) -> f64 {
        let a = self.tempos.iter().rev().find(|a| a.time <= t).unwrap_or(&self.tempos[0]);
        a.u as f64 + (t - a.time) / seconds_per_tick(a.bpm)
    }

    fn tempo_for(&self, u: i64) -> TempoAnchor {
        *self.tempos.iter().rev().find(|a| a.u <= u).unwrap_or(&self.tempos[0])
    }

    fn offset_for(&self, u: i64) -> i64 {
        self.wraps.iter().rev().find(|w| w.u <= u).unwrap_or(&self.wraps[0]).offset
    }

    // Advancing.

    /// Events with audio time before `horizon`, in time order (a release comes before the attack that
    /// replaces it). `now` is the audio clock, used to place late releases and catch-up notes no earlier
    /// than now.
    pub fn advance(
        &mut self,
        horizon: Seconds,
        now: Seconds,
        project: &Project,
        metronome: bool,
    ) -> Vec<PlanEvent> {
        if self.ended {
            return Vec::new();
        }
        let (horizon, now) = (horizon.0, now.0);
        let mut out = Vec::new();
        self.apply_tempo(project.tempo);
        self.prune(now);

        let sig = project.time_signature;
        let pulse = to_i64(click_ticks(sig));
        let bar_ticks = to_i64(sig.ticks_per_bar());
        let song_end = to_i64(song_end_tick(project.length_bars, sig));
        let index = index_notes(project);

        // Notes deleted or shortened since the last call are released now, even if no new slice follows.
        self.release_due(self.cursor_u, false, now, &index, &mut out);
        self.catch_up(now, project, &index, &mut out);

        while !self.ended {
            let anchor = self.tempo_for(self.cursor_u);
            let slope = seconds_per_tick(anchor.bpm);
            let end_u = ((horizon - anchor.time) / slope).ceil() as i64 + anchor.u;
            let cu = self.cursor_u;
            if end_u <= cu {
                break;
            }

            if cu < 0 {
                // Count-in: clicks only, spaced from the first one. A count-in is a request for clicks,
                // so they play whether or not the metronome is switched on for the song.
                let ce = end_u.min(0);
                let u0 = self.wraps[0].u;
                let mut u = u0 + ceil_to_multiple(cu - u0, pulse);
                while u < ce {
                    out.push(PlanEvent::Click { time: self.time_of(u), accent: (u - u0) % bar_ticks == 0 });
                    u += pulse;
                }
                self.cursor_u = ce;
                continue;
            }

            let offset = self.offset_for(cu);
            let song0 = cu + offset;
            let loop_range = valid_loop(project.loop_region, sig);
            if let Some((loop_start, loop_end)) = loop_range
                && song0 >= loop_end
                && self.in_loop
            {
                // The loop was edited so that its end is now behind the playhead: wrap straight to its start.
                self.release_all(self.time_of(cu), Seconds(now), &mut out);
                self.wraps.push_back(WrapAnchor { u: cu, offset: loop_start - cu });
                continue;
            }
            let wrap_to = loop_range.filter(|&(_, end)| song0 < end);
            self.in_loop = wrap_to.is_some();
            let boundary = wrap_to.map_or(song_end, |(_, end)| end);
            if song0 >= boundary {
                // Already at or after the end (start position past the song, or the song was shortened).
                self.finish(cu, now, &mut out);
                break;
            }
            let ce = end_u.min(cu + (boundary - song0));
            let song1 = song0 + (ce - cu);

            if metronome {
                let mut s = ceil_to_multiple(song0, pulse);
                while s < song1 {
                    out.push(PlanEvent::Click { time: self.time_of(s - offset), accent: s % bar_ticks == 0 });
                    s += pulse;
                }
            }

            // Notes that start in this slice, in time order, with releases interleaved before each attack.
            let mut starts: Vec<Start> = project
                .tracks
                .iter()
                .flat_map(|t| t.notes.iter().map(move |n| (t, n)))
                .filter(|(_, n)| (song0..song1).contains(&to_i64(n.start)))
                .map(|(t, n)| Start { u: to_i64(n.start) - offset, track_id: &t.id, note: n })
                .collect();
            starts.sort_by_key(|s| s.u);
            for s in &starts {
                self.start_note(s, now, &index, &mut out);
            }
            self.release_due(ce, false, now, &index, &mut out);
            self.cursor_u = ce;

            if ce - cu == boundary - song0 {
                if let Some((loop_start, _)) = wrap_to {
                    self.release_all(self.time_of(ce), Seconds(now), &mut out);
                    self.wraps.push_back(WrapAnchor { u: ce, offset: loop_start - ce });
                } else {
                    self.finish(ce, now, &mut out);
                }
            }
        }

        // Stable sort by time: events were generated releases first, so a retrigger of the same pitch at
        // one instant stays off then on, and a note's release never overtakes its own attack.
        out.sort_by(|a, b| a.time().0.total_cmp(&b.time().0));
        out
    }

    /// Release every sounding note at `time` (used on stop-with-tail and by tests).
    pub fn release_all(&mut self, time: Seconds, now: Seconds, out: &mut Vec<PlanEvent>) {
        for a in self.active.drain(..) {
            out.push(PlanEvent::NoteOff {
                time: Seconds(time.0.max(now.0).max(a.on_time)),
                track_id: a.track_id,
                note_id: a.note_id,
                pitch: a.pitch,
            });
        }
    }

    // Internals.

    fn finish(&mut self, u: i64, now: f64, out: &mut Vec<PlanEvent>) {
        self.cursor_u = u;
        let end = self.time_of(u);
        self.release_all(end, Seconds(now), out);
        self.ended = true;
        self.end_at = end.0;
        self.end_song = u + self.offset_for(u);
    }

    /// A tempo change applies from the first event not yet scheduled.
    fn apply_tempo(&mut self, bpm: f64) {
        let time = self.time_at(self.cursor_u);
        let cursor = self.cursor_u;
        let last = self.tempos.back_mut().expect("tempo anchors are never empty");
        if bpm == last.bpm {
            return;
        }
        if last.u == cursor {
            // Nothing has been scheduled under the old tempo from this point.
            last.bpm = bpm;
            last.time = time;
        } else {
            self.tempos.push_back(TempoAnchor { u: cursor, time, bpm });
        }
    }

    /// Forget anchors and fired notes that lie entirely in the past, so long runs stay O(1).
    fn prune(&mut self, now: f64) {
        // Keep anchors a little longer than "now": the playhead is read at the heard time, which trails
        // the audio clock by the output latency (and `position_at` must still know the pre-wrap offset).
        let keep_from = now - PRUNE_GRACE_S;
        while self.tempos.len() > 1 && self.tempos[1].time <= keep_from {
            self.tempos.pop_front();
        }
        let u_keep = self.u_at_f(keep_from);
        while self.wraps.len() > 1 && self.wraps[1].u as f64 <= u_keep {
            self.wraps.pop_front();
        }
        let u_now = self.u_at_f(now);
        self.fired.retain(|_, u| *u as f64 >= u_now - 1.0);
    }

    /// Notes added (or moved) at or ahead of the playhead but *behind* the scheduling cursor, that is
    /// inside the window already handed to the engines, are started now at their proper time, once.
    fn catch_up(&mut self, now: f64, project: &Project, index: &NoteIndex, out: &mut Vec<PlanEvent>) {
        let cursor = self.cursor_u;
        if cursor <= 0 {
            return;
        }
        let last_wrap = self.wraps.back().expect("wrap anchors are never empty").u;
        let lo = (self.u_at_f(now).ceil() as i64).max(last_wrap).max(0);
        if lo >= cursor {
            return;
        }
        let offset = self.offset_for(lo);
        let mut found: Vec<Start> = project
            .tracks
            .iter()
            .flat_map(|t| t.notes.iter().map(move |n| (t, n)))
            .map(|(t, n)| Start { u: to_i64(n.start) - offset, track_id: &t.id, note: n })
            .filter(|s| {
                (lo..cursor).contains(&s.u)
                    && !self.fired.contains_key(&(s.track_id.to_owned(), s.note.id.clone()))
            })
            .collect();
        found.sort_by_key(|s| s.u);
        for f in &found {
            let held_by_later = self
                .active
                .iter()
                .any(|a| a.track_id == f.track_id && a.pitch == f.note.pitch && a.on_u > f.u);
            if !held_by_later {
                self.start_note(f, now, index, out);
            }
        }
    }

    fn start_note(&mut self, s: &Start, now: f64, index: &NoteIndex, out: &mut Vec<PlanEvent>) {
        self.release_due(s.u, true, now, index, out);
        let time = self.time_at(s.u).max(now);
        let note = s.note;
        if let Some(i) = self.active.iter().position(|a| a.track_id == s.track_id && a.pitch == note.pitch) {
            // Same pitch still sounding on this track: retrigger. (The engine would do the same.)
            let prev = self.active.remove(i);
            out.push(PlanEvent::NoteOff {
                time: Seconds(time),
                track_id: prev.track_id,
                note_id: prev.note_id,
                pitch: prev.pitch,
            });
        }
        out.push(PlanEvent::NoteOn {
            time: Seconds(time),
            track_id: s.track_id.to_owned(),
            note_id: note.id.clone(),
            pitch: note.pitch,
            velocity: note.velocity,
        });
        self.active.push(Active {
            track_id: s.track_id.to_owned(),
            note_id: note.id.clone(),
            pitch: note.pitch,
            on_u: s.u,
            on_time: time,
        });
        self.fired.insert((s.track_id.to_owned(), note.id.clone()), s.u);
    }

    /// Release active notes whose end (from the note's current duration) is before `limit_u`, or at it
    /// when `inclusive`.
    fn release_due(
        &mut self,
        limit_u: i64,
        inclusive: bool,
        now: f64,
        index: &NoteIndex,
        out: &mut Vec<PlanEvent>,
    ) {
        let active = std::mem::take(&mut self.active);
        for a in active {
            // A deleted note, or a deleted track, is released at once.
            let off_u = index
                .get(a.track_id.as_str())
                .and_then(|notes| notes.get(a.note_id.as_str()))
                .map(|n| a.on_u + to_i64(n.duration));
            let due = off_u.is_none_or(|off| if inclusive { off <= limit_u } else { off < limit_u });
            if due {
                let off_time = off_u.map_or(f64::NEG_INFINITY, |off| self.time_at(off));
                out.push(PlanEvent::NoteOff {
                    time: Seconds(off_time.max(now).max(a.on_time)),
                    track_id: a.track_id,
                    note_id: a.note_id,
                    pitch: a.pitch,
                });
            } else {
                self.active.push(a);
            }
        }
    }
}

fn index_notes(p: &Project) -> NoteIndex<'_> {
    p.tracks.iter().map(|t| (t.id.as_str(), t.notes.iter().map(|n| (n.id.as_str(), n)).collect())).collect()
}

/// Ticks as a signed count; song positions never come near `i64::MAX`.
fn to_i64(t: Ticks) -> i64 {
    i64::try_from(t.0).unwrap_or(i64::MAX)
}

/// The smallest multiple of `m` (positive) at or above `x`.
fn ceil_to_multiple(x: i64, m: i64) -> i64 {
    x + (m - x.rem_euclid(m)) % m
}

/// The loop as `(start, end)` song ticks, when it is on and not empty.
fn valid_loop(region: LoopRegion, sig: TimeSignature) -> Option<(i64, i64)> {
    loop_ticks(region, sig).map(|r| (to_i64(r.start), to_i64(r.end))).filter(|(start, end)| start < end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceil_to_multiple_rounds_up() {
        assert_eq!(ceil_to_multiple(0, 960), 0);
        assert_eq!(ceil_to_multiple(1, 960), 960);
        assert_eq!(ceil_to_multiple(960, 960), 960);
        assert_eq!(ceil_to_multiple(-1, 960), 0);
        assert_eq!(ceil_to_multiple(-961, 960), -960);
    }
}
