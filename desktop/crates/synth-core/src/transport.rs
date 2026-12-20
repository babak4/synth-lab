//! Transport maths (ports `src/core/transport.ts`, plan T5.2): ticks to seconds, bars and beats, loop
//! ranges, and the driver interface the transport store talks to. Pure: no I/O and no audio.
//!
//! Time is stored in ticks (PPQ 960). Seconds only exist when scheduling, and always come from one
//! multiplication off an anchor, never from adding up many small steps, so nothing drifts.

use std::fmt;

use crate::contracts::{ListenerId, LoopRegion, PPQ, Seconds, Ticks, TimeSignature};

pub const SECONDS_PER_MINUTE: f64 = 60.0;

/// Seconds in one tick at `bpm` (a beat is a quarter note).
pub fn seconds_per_tick(bpm: f64) -> f64 {
    SECONDS_PER_MINUTE / (bpm * f64::from(PPQ))
}

/// Duration of `ticks` (fractional allowed) at `bpm`.
pub fn ticks_to_seconds(ticks: f64, bpm: f64) -> Seconds {
    Seconds(ticks * seconds_per_tick(bpm))
}

/// Exact inverse of `ticks_to_seconds`. The result may be fractional; round at the call site if needed.
pub fn seconds_to_ticks(seconds: Seconds, bpm: f64) -> f64 {
    seconds.0 / seconds_per_tick(bpm)
}

/// Length of the whole song in ticks.
pub fn song_end_tick(length_bars: u32, sig: TimeSignature) -> Ticks {
    Ticks(u64::from(length_bars) * sig.ticks_per_bar().0)
}

/// Ticks between metronome clicks. Simple time clicks every beat (a 3/4 or 4/4 beat is a quarter note);
/// 6/8 is compound time and clicks on the two dotted-quarter pulses.
pub fn click_ticks(sig: TimeSignature) -> Ticks {
    let ppq = u64::from(PPQ);
    if sig == TimeSignature::SIX_EIGHT {
        Ticks(ppq * 3 / 2)
    } else {
        Ticks(ppq * 4 / u64::from(sig.denominator))
    }
}

/// A half-open range of song ticks, `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickRange {
    pub start: Ticks,
    pub end: Ticks,
}

/// Loop region in ticks, or `None` when looping is off.
pub fn loop_ticks(region: LoopRegion, sig: TimeSignature) -> Option<TickRange> {
    if !region.enabled {
        return None;
    }
    let bar = sig.ticks_per_bar().0;
    Some(TickRange {
        start: Ticks(u64::from(region.start_bar) * bar),
        end: Ticks(u64::from(region.end_bar) * bar),
    })
}

/// A playhead position as musicians count it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarBeat {
    /// 1-based.
    pub bar: u64,
    /// 1-based.
    pub beat: u64,
    /// Ticks past the beat.
    pub tick: u64,
}

impl fmt::Display for BarBeat {
    /// `bar.beat`, the readout format.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.bar, self.beat)
    }
}

/// Playhead position as bar.beat.tick for a readout. Negative ticks clamp to the start.
pub fn bar_beat_at(tick: f64, sig: TimeSignature) -> BarBeat {
    let t = tick.floor().max(0.0) as u64;
    let bar = sig.ticks_per_bar().0;
    let pulse = click_ticks(sig).0;
    let in_bar = t % bar;
    BarBeat { bar: t / bar + 1, beat: in_bar / pulse + 1, tick: in_bar % pulse }
}

/// `bar.beat` for the transport readout.
pub fn format_bar_beat(tick: f64, sig: TimeSignature) -> String {
    bar_beat_at(tick, sig).to_string()
}

/// What a driver reports back to the transport store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverEvent {
    /// The count-in finished and the song is playing.
    Playing,
    /// The song end was reached.
    Ended,
}

pub type DriverListener = Box<dyn FnMut(DriverEvent) + Send>;

/// What a transport driver (the audio-side scheduler) must offer the transport store.
pub trait TransportDriver {
    /// Begin playing from a song tick. With `count_in`, a one-bar count-in (clicks only) comes first.
    fn start(&mut self, from_tick: Ticks, count_in: bool);
    /// Jump to a tick without a count-in while playing. Held notes are released.
    fn seek(&mut self, tick: Ticks);
    /// Stop at once and silence everything the driver started.
    fn stop(&mut self);
    /// Where the playhead is, in song ticks (fractional). Meaningful while started.
    fn position_ticks(&self) -> f64;
    /// Subscribe to `Playing` (count-in finished) and `Ended` (song end) events.
    fn on_event(&mut self, listener: DriverListener) -> ListenerId;
    fn remove_listener(&mut self, id: ListenerId);
}

#[cfg(test)]
mod tests {
    use super::*;

    const S44: TimeSignature = TimeSignature::FOUR_FOUR;
    const S34: TimeSignature = TimeSignature::THREE_FOUR;
    const S68: TimeSignature = TimeSignature::SIX_EIGHT;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn a_quarter_note_at_120_bpm_is_half_a_second() {
        assert!(close(ticks_to_seconds(f64::from(PPQ), 120.0).0, 0.5, 1e-12));
        assert!(close(ticks_to_seconds(f64::from(PPQ * 4), 60.0).0, 4.0, 1e-12));
    }

    #[test]
    fn tick_seconds_round_trips() {
        for bpm in [40.0, 73.5, 120.0, 133.33, 240.0] {
            for t in [0.0, 1.0, 240.0, 3840.0, 123_457.0] {
                assert!(close(seconds_to_ticks(ticks_to_seconds(t, bpm), bpm), t, 1e-6));
            }
        }
    }

    #[test]
    fn song_end_follows_the_signature() {
        assert_eq!(song_end_tick(8, S44), Ticks(8 * 3840));
        assert_eq!(song_end_tick(2, S34), Ticks(2 * 2880));
        assert_eq!(song_end_tick(2, S68), Ticks(2 * 2880));
    }

    #[test]
    fn loop_region_is_none_when_off_and_bar_aligned_when_on() {
        assert_eq!(loop_ticks(LoopRegion { enabled: false, start_bar: 0, end_bar: 4 }, S44), None);
        assert_eq!(
            loop_ticks(LoopRegion { enabled: true, start_bar: 1, end_bar: 3 }, S44),
            Some(TickRange { start: Ticks(3840), end: Ticks(11520) })
        );
    }

    #[test]
    fn clicks_per_beat_or_per_dotted_quarter_in_six_eight() {
        assert_eq!(click_ticks(S44), Ticks(960));
        assert_eq!(click_ticks(S34), Ticks(960));
        assert_eq!(click_ticks(S68), Ticks(1440));
    }

    #[test]
    fn formats_bar_beat_one_based() {
        assert_eq!(bar_beat_at(0.0, S44), BarBeat { bar: 1, beat: 1, tick: 0 });
        assert_eq!(format_bar_beat(3840.0 + 960.0 * 2.0 + 5.0, S44), "2.3");
        assert_eq!(format_bar_beat(2880.0 + 1440.0, S68), "2.2");
        assert_eq!(format_bar_beat(-50.0, S44), "1.1");
    }
}
