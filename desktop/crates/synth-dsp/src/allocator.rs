//! Voice allocator (ports `src/audio/voice/allocator.ts`, plan T1.4): poly, mono and legato note
//! handling, voice stealing, sustain pedal and glide.
//!
//! Pure policy: it talks to voices through [`AllocVoice`], so it is testable without audio.
//!
//! Semantics
//! - poly: one voice per note. At the voice limit the oldest voice is stolen with a short fade
//!   (voices already in their release tail go first, then the oldest held note).
//! - mono: one voice, last-note priority. Envelopes retrigger on every new note and when
//!   returning to a still-held earlier note; pitch glides if glide > 0.
//! - legato: as mono, but while a note is held the next note only changes pitch (glide) and the
//!   envelopes keep running.
//! - sustain pedal: key-ups are deferred until the pedal lifts. In mono and legato only the final
//!   release is deferred (the held-note stack still tracks the keys).
//! - [`VoiceAllocator::all_notes_off`]: panic. Every voice fades out in [`PANIC_FADE`] and nothing
//!   is left sounding.
//!
//! Real-time safety
//!
//! The allocator will run on the audio thread (port plan 3.3 and 6.3), so steady-state operation
//! never allocates. [`VoiceAllocator::new`] builds a fixed pool of [`POOL_SIZE`] voices and
//! reserves every list it needs at full capacity: at most [`MAX_VOICES`] poly entries (a voice is
//! stolen before a new one is pushed) and at most 128 held keys (one per MIDI pitch, duplicates
//! are removed first). Removal uses `retain` and `remove`, which never reallocate. Where the JS
//! version created a fresh voice per note, this one reuses an idle pool voice through
//! [`AllocVoice::start`].

use synth_core::contracts::Seconds;
use synth_core::contracts::engine::smoothing::STEAL_FADE_MS;
use synth_core::params::VoiceMode;

/// The most voices a track can play at once (the `voice-count` parameter's maximum).
pub const MAX_VOICES: usize = 8;

/// Voices in the pool. Tracked voices never exceed [`MAX_VOICES`]; the rest is headroom for
/// voices that are still fading out after a steal or a panic.
pub const POOL_SIZE: usize = 2 * MAX_VOICES + 1;

/// Fade applied to every voice by [`VoiceAllocator::all_notes_off`].
pub const PANIC_FADE: Seconds = Seconds(0.03);

/// Fade applied to a stolen voice.
pub const STEAL_FADE: Seconds = Seconds(STEAL_FADE_MS / 1000.0);

/// Held keys in mono and legato: one slot per MIDI pitch.
const STACK_CAPACITY: usize = 128;

/// Options for [`AllocVoice::trigger`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TriggerOpts {
    /// Glide time in seconds; 0 jumps straight to the new pitch.
    pub glide: f64,
    /// Change pitch only and keep the envelopes running.
    pub legato: bool,
}

/// What the allocator needs from a voice. The real voice implements this.
///
/// A voice built by the pool factory must be idle, that is report [`AllocVoice::is_ended`].
pub trait AllocVoice {
    /// The voice is silent and free for reuse.
    fn is_ended(&self) -> bool;
    /// When the release tail becomes inaudible, once released.
    fn silent_at(&self) -> Option<Seconds>;
    /// Begin a new life at `time` (the JS `createVoice`). Normally called on an ended voice; if
    /// the pool is exhausted it is called on a voice that is still fading, which must cut it.
    fn start(&mut self, time: Seconds);
    /// Start or move to a note.
    fn trigger(&mut self, pitch: u8, velocity: u8, time: Seconds, opts: TriggerOpts);
    /// Release; returns the time the voice is inaudible.
    fn release(&mut self, time: Seconds) -> Seconds;
    /// Stop for good at `time` (after the release tail).
    fn retire(&mut self, time: Seconds);
    /// Fade out over `fade` and end.
    fn steal(&mut self, time: Seconds, fade: Seconds);
}

/// A pool voice and when it stopped being tracked, so the oldest fading voice is cut first.
#[derive(Debug)]
struct Slot<V> {
    voice: V,
    untracked_at: u64,
}

/// A tracked note.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Index into the pool.
    slot: usize,
    pitch: u8,
    /// Envelope gate is on (not yet released).
    gated: bool,
    /// Physical key is down.
    key_down: bool,
    order: u64,
}

#[derive(Debug, Clone, Copy)]
struct HeldKey {
    pitch: u8,
    velocity: u8,
}

/// Note policy for one track. See the module docs.
#[derive(Debug)]
pub struct VoiceAllocator<V> {
    mode: VoiceMode,
    max_voices: usize,
    glide: f64,
    sustain: bool,
    order: u64,

    pool: Vec<Slot<V>>,
    /// Poly entries, oldest first.
    poly: Vec<Entry>,
    mono: Option<Entry>,
    /// Mono/legato held-key stack, most recent last.
    stack: Vec<HeldKey>,
}

impl<V: AllocVoice> VoiceAllocator<V> {
    /// Builds the pool with `make_voice` and reserves every list. This is the only allocation.
    pub fn new(mut make_voice: impl FnMut() -> V) -> Self {
        let pool = (0..POOL_SIZE).map(|_| Slot { voice: make_voice(), untracked_at: 0 }).collect();
        Self {
            mode: VoiceMode::Poly,
            max_voices: MAX_VOICES,
            glide: 0.0,
            sustain: false,
            order: 0,
            pool,
            poly: Vec::with_capacity(MAX_VOICES),
            mono: None,
            stack: Vec::with_capacity(STACK_CAPACITY),
        }
    }

    // Configuration.

    pub fn mode(&self) -> VoiceMode {
        self.mode
    }

    pub fn max_voices(&self) -> usize {
        self.max_voices
    }

    /// Switches mode; held notes are never carried across a change.
    pub fn set_mode(&mut self, mode: VoiceMode, time: Seconds) {
        if mode == self.mode {
            return;
        }
        self.all_notes_off(time);
        self.mode = mode;
    }

    /// Glide time in seconds (registry units); negative values become 0.
    pub fn set_glide(&mut self, seconds: f64) {
        self.glide = seconds.max(0.0);
    }

    /// Poly voice limit, rounded and clamped to 1..=8. Lowering it steals the oldest voices.
    pub fn set_max_voices(&mut self, n: f64, time: Seconds) {
        self.max_voices = js_round(n).clamp(1.0, MAX_VOICES as f64) as usize;
        self.prune();
        while self.mode == VoiceMode::Poly && self.poly.len() > self.max_voices {
            self.steal_one(time);
        }
    }

    // Notes.

    pub fn note_on(&mut self, pitch: u8, velocity: u8, time: Seconds) {
        self.prune();
        if self.mode == VoiceMode::Poly {
            self.poly_on(pitch, velocity, time);
        } else {
            self.mono_on(pitch, velocity, time);
        }
    }

    pub fn note_off(&mut self, pitch: u8, time: Seconds) {
        self.prune();
        if self.mode == VoiceMode::Poly {
            self.poly_off(pitch, time);
        } else {
            self.mono_off(pitch, time);
        }
    }

    pub fn set_sustain(&mut self, down: bool, time: Seconds) {
        if down == self.sustain {
            return;
        }
        self.sustain = down;
        if down {
            return;
        }
        let mode = self.mode;
        if mode == VoiceMode::Poly {
            for e in &mut self.poly {
                if e.gated && !e.key_down {
                    release_entry(&mut self.pool, e, mode, time);
                }
            }
        } else if let Some(m) = &mut self.mono
            && m.gated
            && self.stack.is_empty()
        {
            release_entry(&mut self.pool, m, mode, time);
        }
    }

    /// Panic: fade everything out quickly, forget every held key.
    pub fn all_notes_off(&mut self, time: Seconds) {
        for i in 0..self.poly.len() {
            let slot = self.poly[i].slot;
            self.untrack(slot);
            self.pool[slot].voice.steal(time, PANIC_FADE);
        }
        if let Some(m) = self.mono.take() {
            self.untrack(m.slot);
            self.pool[m.slot].voice.steal(time, PANIC_FADE);
        }
        self.poly.clear();
        self.stack.clear();
    }

    /// Housekeeping, called periodically with the audio clock.
    pub fn tick(&mut self, now: Seconds) {
        self.prune();
        if let Some(m) = self.mono
            && !m.gated
            && self.pool[m.slot].voice.silent_at().is_some_and(|s| now >= s)
        {
            self.pool[m.slot].voice.retire(now);
            self.untrack(m.slot);
            self.mono = None;
        }
    }

    // Inspection (for the engine and tests).

    /// Voices that hold a note or are in their release tail; stolen voices still fading are not
    /// included. Matches the JS `voices` getter.
    pub fn voices(&self) -> impl Iterator<Item = &V> {
        self.poly.iter().chain(&self.mono).map(|e| &self.pool[e.slot].voice).filter(|v| !v.is_ended())
    }

    /// Every pool voice, including idle and fading ones, for the render loop.
    pub fn pool_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.pool.iter_mut().map(|s| &mut s.voice)
    }

    /// Notes whose envelope gate is still on.
    pub fn held_count(&self) -> usize {
        if self.mode == VoiceMode::Poly {
            self.poly.iter().filter(|e| e.gated).count()
        } else {
            usize::from(self.mono.is_some_and(|m| m.gated))
        }
    }

    // Poly.

    fn poly_on(&mut self, pitch: u8, velocity: u8, time: Seconds) {
        // Re-striking a pitch that is still gated (held or sustained) releases the old voice first.
        let mode = self.mode;
        for e in &mut self.poly {
            if e.pitch == pitch && e.gated {
                release_entry(&mut self.pool, e, mode, time);
            }
        }
        while self.poly.len() >= self.max_voices {
            self.steal_one(time);
        }
        let slot = self.claim(time);
        self.pool[slot].voice.trigger(pitch, velocity, time, TriggerOpts::default());
        let order = self.next_order();
        self.poly.push(Entry { slot, pitch, gated: true, key_down: true, order });
    }

    fn poly_off(&mut self, pitch: u8, time: Seconds) {
        // The most recent key-down entry for this pitch.
        let mode = self.mode;
        let sustain = self.sustain;
        if let Some(e) = self.poly.iter_mut().rev().find(|e| e.pitch == pitch && e.key_down) {
            e.key_down = false;
            if !sustain {
                release_entry(&mut self.pool, e, mode, time);
            }
        }
    }

    /// Prefer voices that are already releasing, then the oldest held note.
    fn steal_one(&mut self, time: Seconds) {
        let oldest = |gated: Option<bool>| {
            self.poly
                .iter()
                .enumerate()
                .filter(|(_, e)| gated.is_none_or(|g| e.gated == g))
                .min_by_key(|(_, e)| e.order)
                .map(|(i, _)| i)
        };
        let Some(i) = oldest(Some(false)).or_else(|| oldest(None)) else {
            return;
        };
        let victim = self.poly.remove(i);
        self.untrack(victim.slot);
        self.pool[victim.slot].voice.steal(time, STEAL_FADE);
    }

    // Mono and legato.

    fn mono_on(&mut self, pitch: u8, velocity: u8, time: Seconds) {
        self.stack.retain(|k| k.pitch != pitch);
        self.stack.push(HeldKey { pitch, velocity });

        let glide = self.glide;
        let legato_mode = self.mode == VoiceMode::Legato;
        match &mut self.mono {
            Some(m) if !self.pool[m.slot].voice.is_ended() => {
                let opts = TriggerOpts { glide, legato: legato_mode && m.gated };
                self.pool[m.slot].voice.trigger(pitch, velocity, time, opts);
                m.pitch = pitch;
                m.gated = true;
                m.key_down = true;
            }
            _ => {
                let slot = self.claim(time);
                self.pool[slot].voice.trigger(pitch, velocity, time, TriggerOpts::default());
                let order = self.next_order();
                self.mono = Some(Entry { slot, pitch, gated: true, key_down: true, order });
            }
        }
    }

    fn mono_off(&mut self, pitch: u8, time: Seconds) {
        let Some(i) = self.stack.iter().position(|k| k.pitch == pitch) else {
            return;
        };
        let was_top = i == self.stack.len() - 1;
        self.stack.remove(i);
        let mode = self.mode;
        let Some(m) = &mut self.mono else {
            return;
        };

        if let Some(prev) = self.stack.last() {
            if was_top {
                // Fall back to the previous still-held key.
                let opts = TriggerOpts { glide: self.glide, legato: mode == VoiceMode::Legato };
                self.pool[m.slot].voice.trigger(prev.pitch, prev.velocity, time, opts);
                m.pitch = prev.pitch;
            }
        } else {
            m.key_down = false;
            if !self.sustain {
                release_entry(&mut self.pool, m, mode, time);
            }
        }
    }

    // Bookkeeping.

    fn next_order(&mut self) -> u64 {
        self.order += 1;
        self.order
    }

    /// Forgets tracked voices that have ended.
    fn prune(&mut self) {
        let pool = &self.pool;
        self.poly.retain(|e| !pool[e.slot].voice.is_ended());
        if self.mono.is_some_and(|m| pool[m.slot].voice.is_ended()) {
            self.mono = None;
        }
    }

    fn untrack(&mut self, slot: usize) {
        self.pool[slot].untracked_at = self.next_order();
    }

    fn is_tracked(&self, slot: usize) -> bool {
        self.poly.iter().chain(&self.mono).any(|e| e.slot == slot)
    }

    /// Picks a pool voice for a new note and starts it: an ended voice if there is one, otherwise
    /// the untracked voice that has been fading longest (it is cut). Tracked voices never exceed
    /// [`MAX_VOICES`] < [`POOL_SIZE`], so an untracked voice always exists.
    fn claim(&mut self, time: Seconds) -> usize {
        let free = (0..self.pool.len()).find(|&i| self.pool[i].voice.is_ended() && !self.is_tracked(i));
        let slot = free.unwrap_or_else(|| {
            (0..self.pool.len())
                .filter(|&i| !self.is_tracked(i))
                .min_by_key(|&i| self.pool[i].untracked_at)
                .expect("pool larger than the tracked voices")
        });
        self.pool[slot].voice.start(time);
        slot
    }
}

/// Closes an entry's gate. Poly voices are single-use, so they also retire when the tail ends.
fn release_entry<V: AllocVoice>(pool: &mut [Slot<V>], e: &mut Entry, mode: VoiceMode, time: Seconds) {
    if !e.gated {
        return;
    }
    e.gated = false;
    let voice = &mut pool[e.slot].voice;
    let end = voice.release(time);
    if mode == VoiceMode::Poly {
        voice.retire(end);
    }
}

/// JavaScript's `Math.round`: halves round towards positive infinity.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

#[cfg(test)]
impl<V> VoiceAllocator<V> {
    /// Capacities of the internal lists, to check that nothing grew.
    fn capacities(&self) -> [usize; 3] {
        [self.pool.capacity(), self.poly.capacity(), self.stack.capacity()]
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use proptest::prelude::*;

    use super::*;

    /// One life of a pool voice: what the JS tests call a voice made by `createVoice`.
    #[allow(clippy::struct_excessive_bools)]
    #[derive(Debug, Clone, Default)]
    struct Life {
        pitch: Option<u8>,
        /// Envelope gate.
        gated: bool,
        stolen: bool,
        retired: bool,
        ended: bool,
        silent_at: Option<Seconds>,
        log: Vec<String>,
    }

    type Lives = Rc<RefCell<Vec<Life>>>;

    #[derive(Debug)]
    struct FakeVoice {
        lives: Lives,
        current: Option<usize>,
        /// Stolen voices keep sounding until `finish`, as a real fade does.
        slow_fade: bool,
    }

    impl FakeVoice {
        fn with<R>(&self, f: impl FnOnce(&mut Life) -> R) -> R {
            f(&mut self.lives.borrow_mut()[self.current.expect("voice was started")])
        }
    }

    impl AllocVoice for FakeVoice {
        fn is_ended(&self) -> bool {
            self.current.is_none_or(|i| self.lives.borrow()[i].ended)
        }
        fn silent_at(&self) -> Option<Seconds> {
            self.current.and_then(|i| self.lives.borrow()[i].silent_at)
        }
        fn start(&mut self, _time: Seconds) {
            if self.current.is_some() {
                self.with(|l| l.ended = true); // cut a voice that was still fading
            }
            let mut lives = self.lives.borrow_mut();
            lives.push(Life::default());
            self.current = Some(lives.len() - 1);
        }
        fn trigger(&mut self, pitch: u8, _velocity: u8, time: Seconds, opts: TriggerOpts) {
            self.with(|l| {
                l.pitch = Some(pitch);
                if !opts.legato {
                    l.gated = true;
                }
                let glide = if opts.glide > 0.0 { format!(" glide={}", opts.glide) } else { String::new() };
                let legato = if opts.legato { " legato" } else { "" };
                l.log.push(format!("trigger {pitch}@{}{glide}{legato}", time.0));
            });
        }
        fn release(&mut self, time: Seconds) -> Seconds {
            self.with(|l| {
                l.gated = false;
                l.silent_at = Some(Seconds(time.0 + 0.5));
                l.log.push(format!("release@{}", time.0));
                Seconds(time.0 + 0.5)
            })
        }
        fn retire(&mut self, time: Seconds) {
            self.with(|l| {
                l.retired = true;
                l.log.push(format!("retire@{}", time.0));
            });
        }
        fn steal(&mut self, time: Seconds, fade: Seconds) {
            let slow = self.slow_fade;
            self.with(|l| {
                l.gated = false;
                l.stolen = true;
                l.ended |= !slow;
                l.log.push(format!("steal@{} fade={}", time.0, fade.0));
            });
        }
    }

    fn s(t: f64) -> Seconds {
        Seconds(t)
    }

    fn setup_with(mode: VoiceMode, max_voices: f64, slow_fade: bool) -> (VoiceAllocator<FakeVoice>, Lives) {
        let lives: Lives = Rc::default();
        let mut a = VoiceAllocator::new(|| FakeVoice { lives: lives.clone(), current: None, slow_fade });
        a.set_mode(mode, s(0.0));
        a.set_max_voices(max_voices, s(0.0));
        (a, lives)
    }

    fn setup(mode: VoiceMode, max_voices: f64) -> (VoiceAllocator<FakeVoice>, Lives) {
        setup_with(mode, max_voices, false)
    }

    /// A snapshot of every voice made so far (the JS `made`).
    fn made(lives: &Lives) -> Vec<Life> {
        lives.borrow().clone()
    }

    fn sounding(lives: &Lives) -> usize {
        made(lives).iter().filter(|v| !v.ended && !v.stolen).count()
    }

    fn gated_pitches(lives: &Lives) -> Vec<u8> {
        let mut p: Vec<u8> =
            made(lives).iter().filter(|v| v.gated && !v.stolen).map(|v| v.pitch.unwrap()).collect();
        p.sort_unstable();
        p
    }

    fn triggers(life: &Life) -> Vec<&str> {
        life.log.iter().filter(|l| l.starts_with("trigger")).map(String::as_str).collect()
    }

    fn finish(lives: &Lives, i: usize) {
        lives.borrow_mut()[i].ended = true;
    }

    use VoiceMode::{Legato, Mono, Poly};

    // Poly.

    #[test]
    fn poly_gives_each_note_its_own_voice_and_releases_only_the_right_one() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(0.0));
        a.note_on(67, 100, s(0.0));
        assert_eq!(made(&lives).len(), 3);
        a.note_off(64, s(1.0));
        assert_eq!(gated_pitches(&lives), [60, 67]);
        assert!(made(&lives)[1].retired);
    }

    #[test]
    fn poly_steals_the_oldest_held_note_at_the_limit_with_a_5_ms_fade() {
        let (mut a, lives) = setup(Poly, 3.0);
        for (i, p) in [60, 62, 64].into_iter().enumerate() {
            a.note_on(p, 100, s(i as f64));
        }
        a.note_on(65, 100, s(3.0));
        assert!(made(&lives)[0].log.contains(&"steal@3 fade=0.005".to_string()));
        assert_eq!(gated_pitches(&lives), [62, 64, 65]);
        assert_eq!(a.voices().count(), 3);
    }

    #[test]
    fn poly_prefers_stealing_a_releasing_voice_over_a_held_one() {
        let (mut a, lives) = setup(Poly, 3.0);
        for (i, p) in [60, 62, 64].into_iter().enumerate() {
            a.note_on(p, 100, s(i as f64));
        }
        a.note_off(62, s(3.0)); // 62 is now releasing (and still counts as a voice)
        a.note_on(65, 100, s(4.0));
        assert!(made(&lives)[1].stolen);
        assert!(!made(&lives)[0].stolen);
    }

    #[test]
    fn poly_lowering_the_voice_count_steals_the_oldest_voices_immediately() {
        let (mut a, lives) = setup(Poly, 8.0);
        for p in [60, 62, 64, 65] {
            a.note_on(p, 100, s(0.0));
        }
        a.set_max_voices(2.0, s(1.0));
        assert_eq!(gated_pitches(&lives), [64, 65]);
    }

    #[test]
    fn poly_restriking_a_held_pitch_releases_the_old_voice_instead_of_stacking() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(60, 100, s(1.0));
        assert_eq!(made(&lives).len(), 2);
        assert!(!made(&lives)[0].gated);
        assert_eq!(gated_pitches(&lives), [60]);
    }

    #[test]
    fn poly_ignores_a_note_off_for_a_note_that_is_not_down() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_off(60, s(0.0));
        a.note_on(62, 100, s(0.0));
        a.note_off(60, s(1.0));
        assert_eq!(gated_pitches(&lives), [62]);
    }

    #[test]
    fn poly_forgets_ended_voices_so_they_stop_counting_against_the_limit() {
        let (mut a, lives) = setup(Poly, 2.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(62, 100, s(0.0));
        a.note_off(60, s(1.0));
        finish(&lives, 0);
        a.note_on(64, 100, s(2.0));
        assert!(made(&lives).iter().all(|v| !v.stolen));
    }

    #[test]
    fn set_max_voices_rounds_and_clamps() {
        let (mut a, _) = setup(Poly, 8.0);
        a.set_max_voices(0.0, s(0.0));
        assert_eq!(a.max_voices(), 1);
        a.set_max_voices(2.5, s(0.0));
        assert_eq!(a.max_voices(), 3);
        a.set_max_voices(20.0, s(0.0));
        assert_eq!(a.max_voices(), 8);
    }

    // Sustain pedal.

    #[test]
    fn sustain_holds_released_notes_until_the_pedal_lifts() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(0.0));
        a.set_sustain(true, s(1.0));
        a.note_off(60, s(2.0));
        a.note_off(64, s(2.0));
        assert_eq!(gated_pitches(&lives), [60, 64]);
        a.set_sustain(false, s(3.0));
        assert_eq!(gated_pitches(&lives), [0u8; 0]);
        assert!(made(&lives).iter().all(|v| v.retired));
    }

    #[test]
    fn sustain_a_note_still_physically_held_survives_the_pedal_lifting() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.set_sustain(true, s(0.0));
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(0.0));
        a.note_off(60, s(1.0));
        a.set_sustain(false, s(2.0));
        assert_eq!(gated_pitches(&lives), [64]);
    }

    #[test]
    fn sustain_applies_to_notes_struck_after_pedal_down_and_restriking_replaces() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.set_sustain(true, s(0.0));
        a.note_on(60, 100, s(0.0));
        a.note_off(60, s(1.0));
        a.note_on(60, 100, s(2.0));
        let m = made(&lives);
        assert_eq!(m.len(), 2);
        assert!(!m[0].gated);
        assert!(m[1].gated);
    }

    #[test]
    fn sustain_is_idempotent() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_on(60, 100, s(0.0));
        a.set_sustain(true, s(0.0));
        a.set_sustain(true, s(0.0));
        a.note_off(60, s(1.0));
        a.set_sustain(false, s(2.0));
        a.set_sustain(false, s(2.0));
        assert_eq!(gated_pitches(&lives), [0u8; 0]);
    }

    // Mono.

    #[test]
    fn mono_uses_a_single_voice_and_retriggers_on_each_note() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(1.0));
        let m = made(&lives);
        assert_eq!(m.len(), 1);
        assert_eq!(triggers(&m[0]), ["trigger 60@0", "trigger 64@1"]);
    }

    #[test]
    fn mono_returns_to_the_previous_held_note_last_note_priority() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(1.0));
        a.note_on(67, 100, s(2.0));
        a.note_off(67, s(3.0));
        assert_eq!(made(&lives)[0].pitch, Some(64));
        a.note_off(64, s(4.0));
        assert_eq!(made(&lives)[0].pitch, Some(60));
        assert!(made(&lives)[0].gated);
        a.note_off(60, s(5.0));
        assert!(!made(&lives)[0].gated);
    }

    #[test]
    fn mono_releasing_a_non_top_note_changes_nothing_audible() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(1.0));
        let before = made(&lives)[0].log.len();
        a.note_off(60, s(2.0));
        assert_eq!(made(&lives)[0].log.len(), before);
        a.note_off(64, s(3.0));
        assert!(!made(&lives)[0].gated);
    }

    #[test]
    fn mono_passes_the_glide_time_on_retriggers_but_not_on_the_first_note() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.set_glide(0.25);
        a.note_on(60, 100, s(0.0));
        a.note_on(72, 100, s(1.0));
        assert_eq!(triggers(&made(&lives)[0]), ["trigger 60@0", "trigger 72@1 glide=0.25"]);
    }

    #[test]
    fn mono_reuses_a_ringing_voice_and_retires_it_once_silent() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_off(60, s(1.0)); // silent at 1.5
        a.note_on(62, 100, s(1.2));
        assert_eq!(made(&lives).len(), 1);
        a.note_off(62, s(2.0));
        a.tick(s(2.2));
        assert!(!made(&lives)[0].retired);
        a.tick(s(2.6));
        assert!(made(&lives)[0].retired);
        a.note_on(64, 100, s(3.0));
        assert_eq!(made(&lives).len(), 2);
    }

    #[test]
    fn mono_sustain_defers_only_the_final_release() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.set_sustain(true, s(0.0));
        a.note_off(60, s(1.0));
        assert!(made(&lives)[0].gated);
        a.note_on(64, 100, s(2.0)); // retriggers the same, still-gated voice
        assert_eq!(made(&lives).len(), 1);
        a.note_off(64, s(3.0));
        a.set_sustain(false, s(4.0));
        assert!(!made(&lives)[0].gated);
    }

    // Legato.

    #[test]
    fn legato_first_note_triggers_and_overlapping_notes_only_glide() {
        let (mut a, lives) = setup(Legato, 8.0);
        a.set_glide(0.1);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(1.0));
        assert_eq!(made(&lives)[0].log, ["trigger 60@0", "trigger 64@1 glide=0.1 legato"]);
    }

    #[test]
    fn legato_returning_to_a_held_note_is_also_legato() {
        let (mut a, lives) = setup(Legato, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(1.0));
        a.note_off(64, s(2.0));
        let m = made(&lives);
        assert_eq!(m[0].log.last().unwrap(), "trigger 60@2 legato");
        assert!(m[0].gated);
    }

    #[test]
    fn legato_a_note_after_a_full_release_retriggers_normally() {
        let (mut a, lives) = setup(Legato, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_off(60, s(1.0));
        a.note_on(64, 100, s(1.2));
        assert_eq!(made(&lives)[0].log.last().unwrap(), "trigger 64@1.2");
    }

    // Mode changes and panic.

    #[test]
    fn changing_mode_silences_held_notes() {
        let (mut a, lives) = setup(Poly, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(0.0));
        a.set_mode(Mono, s(1.0));
        assert!(made(&lives).iter().all(|v| v.stolen));
        a.note_on(67, 100, s(2.0));
        assert_eq!(sounding(&lives), 1);
    }

    #[test]
    fn all_notes_off_fades_every_voice_and_clears_the_held_stack() {
        let (mut a, lives) = setup(Mono, 8.0);
        a.note_on(60, 100, s(0.0));
        a.note_on(64, 100, s(0.0));
        a.all_notes_off(s(1.0));
        assert_eq!(made(&lives)[0].log.last().unwrap(), &format!("steal@1 fade={}", PANIC_FADE.0));
        a.note_on(67, 100, s(2.0));
        a.note_off(67, s(3.0));
        assert!(!made(&lives).last().unwrap().gated); // nothing left over from the cleared stack
    }

    // Pool reuse (no JS equivalent: the JS allocator made a new voice per note).

    #[test]
    fn an_exhausted_pool_cuts_the_voice_that_has_been_fading_longest() {
        let (mut a, lives) = setup_with(Poly, 1.0, true);
        // Each note steals the previous one, which keeps fading because nothing finishes it.
        for p in 0..(POOL_SIZE as u8 + 3) {
            a.note_on(60 + p, 100, s(f64::from(p)));
        }
        let m = made(&lives);
        assert_eq!(m.len(), POOL_SIZE + 3);
        // The first three lives were cut to make room; the rest are still fading or playing.
        assert!(m[..3].iter().all(|v| v.ended));
        assert!(m[3..].iter().all(|v| !v.ended));
        assert_eq!(gated_pitches(&lives), [60 + POOL_SIZE as u8 + 2]);
    }

    #[test]
    fn steady_state_does_not_grow_any_list() {
        let (mut a, _) = setup(Mono, 8.0);
        let caps = a.capacities();
        for p in 0..=127 {
            a.note_on(p, 100, s(0.0));
        }
        a.set_mode(Poly, s(1.0));
        for p in 0..=127 {
            a.note_on(p, 100, s(2.0));
        }
        assert_eq!(a.capacities(), caps);
    }

    // Fuzz: the JS test ran 10,000 seeded events per mode; proptest generates and shrinks them.

    #[derive(Debug, Clone)]
    enum Op {
        On(u8, u8),
        Off(u8),
        Pedal,
        MaxVoices(u8),
        Panic,
        /// Time passes: retired (or, with slow fades, stolen) voices picked by the mask reach silence.
        Finish(u64),
        Advance(f64),
    }

    fn op() -> impl Strategy<Value = Op> {
        let pitch = 48u8..72;
        prop_oneof![
            40 => (pitch.clone(), 1u8..=127).prop_map(|(p, v)| Op::On(p, v)),
            44 => pitch.prop_map(Op::Off),
            8 => Just(Op::Pedal),
            2 => (1u8..=8).prop_map(Op::MaxVoices),
            3 => Just(Op::Panic),
            3 => any::<u64>().prop_map(Op::Finish),
            20 => (0.0..0.05f64).prop_map(Op::Advance),
        ]
    }

    fn mode() -> impl Strategy<Value = VoiceMode> {
        prop_oneof![Just(Poly), Just(Mono), Just(Legato)]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(192))]

        #[test]
        fn fuzz_never_leaves_a_stuck_note_or_exceeds_the_voice_limit(
            mode in mode(),
            slow_fade in any::<bool>(),
            ops in prop::collection::vec(op(), 1..3000),
        ) {
            let (mut a, lives) = setup_with(mode, 4.0, slow_fade);
            a.set_glide(0.05);
            let caps = a.capacities();
            let mut down = std::collections::BTreeSet::new();
            let mut pedal = false;
            let mut t = 0.0;

            for (i, op) in ops.iter().enumerate() {
                match *op {
                    Op::On(p, v) => {
                        a.note_on(p, v, s(t));
                        down.insert(p);
                    }
                    Op::Off(p) => {
                        a.note_off(p, s(t));
                        down.remove(&p);
                    }
                    Op::Pedal => {
                        pedal = !pedal;
                        a.set_sustain(pedal, s(t));
                    }
                    Op::MaxVoices(n) => a.set_max_voices(f64::from(n), s(t)),
                    Op::Panic => {
                        a.all_notes_off(s(t));
                        down.clear();
                    }
                    Op::Finish(mask) => {
                        for (j, v) in lives.borrow_mut().iter_mut().enumerate() {
                            if (v.retired || v.stolen) && mask & (1 << (j % 64)) != 0 {
                                v.ended = true;
                            }
                        }
                        a.tick(s(t));
                    }
                    Op::Advance(dt) => t += dt,
                }
                let n = a.voices().count();
                if mode == Poly {
                    prop_assert!(n <= a.max_voices(), "voice limit @{i}: {n} > {}", a.max_voices());
                } else {
                    prop_assert!(n <= 1, "mono voice count @{i}: {n}");
                }
                prop_assert_eq!(a.capacities(), caps, "a list grew @{}", i);
            }

            // Lift the pedal and every key: nothing may still be gated.
            for &p in &down {
                a.note_off(p, s(t + 1.0));
            }
            a.set_sustain(false, s(t + 1.0));
            prop_assert_eq!(gated_pitches(&lives), Vec::<u8>::new(), "stuck notes");
            prop_assert_eq!(a.held_count(), 0);
        }
    }
}
