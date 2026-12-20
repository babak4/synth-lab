//! Mixer gain resolution (ports `src/core/mixing.ts`, plan T5.1): fader, mute and solo reduced to one
//! linear gain per track. Pure, so the rules are tested here and the audio layer only applies the
//! numbers (ramped).

use crate::contracts::Track;
use crate::db::from_db;

/// Faders at or below this are silence.
pub const SILENCE_DB: f64 = -60.0;

/// The part of a track the mixer cares about.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChannelState {
    pub volume_db: f64,
    pub mute: bool,
    pub solo: bool,
}

impl From<&Track> for ChannelState {
    fn from(t: &Track) -> Self {
        ChannelState { volume_db: t.volume_db, mute: t.mute, solo: t.solo }
    }
}

/// Linear gain for a fader position; at or below [`SILENCE_DB`] it is exactly 0.
pub fn fader_gain(db: f64) -> f64 {
    if db <= SILENCE_DB { 0.0 } else { from_db(db) }
}

/// One gain per channel, in the same order. While any channel is soloed only soloed channels are
/// audible. Mute always wins, so a channel that is both muted and soloed stays silent (as on most DAWs).
pub fn resolve_gains(channels: &[ChannelState]) -> Vec<f64> {
    let any_solo = channels.iter().any(|c| c.solo);
    channels
        .iter()
        .map(|c| if c.mute || (any_solo && !c.solo) { 0.0 } else { fader_gain(c.volume_db) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(volume_db: f64, mute: bool, solo: bool) -> ChannelState {
        ChannelState { volume_db, mute, solo }
    }

    const PLAIN: ChannelState = ChannelState { volume_db: 0.0, mute: false, solo: false };
    const SOLO: ChannelState = ChannelState { volume_db: 0.0, mute: false, solo: true };

    #[test]
    fn turns_faders_into_linear_gain_with_minus_60_and_below_as_silence() {
        let g =
            resolve_gains(&[PLAIN, ch(-6.0, false, false), ch(-60.0, false, false), ch(6.0, false, false)]);
        assert_eq!(g[0], 1.0);
        assert!((g[1] - 0.501).abs() < 5e-4);
        assert_eq!(g[2], 0.0);
        assert!((g[3] - 1.995).abs() < 5e-4);
        assert_eq!(fader_gain(-80.0), 0.0);
    }

    #[test]
    fn mute_silences_a_track() {
        assert_eq!(resolve_gains(&[ch(0.0, true, false), PLAIN])[0], 0.0);
    }

    #[test]
    fn solo_silences_every_non_soloed_track_and_several_solos_coexist() {
        assert_eq!(resolve_gains(&[SOLO, PLAIN, SOLO]), [1.0, 0.0, 1.0]);
    }

    #[test]
    fn mute_beats_solo() {
        assert_eq!(resolve_gains(&[ch(0.0, true, true), PLAIN]), [0.0, 0.0]);
    }

    #[test]
    fn with_no_solos_everyone_is_audible_again() {
        assert_eq!(resolve_gains(&[PLAIN, PLAIN]), [1.0, 1.0]);
    }

    #[test]
    fn reads_a_track() {
        let mut t = Track::new(0, crate::contracts::Patch::default());
        t.volume_db = -3.0;
        t.solo = true;
        assert_eq!(ChannelState::from(&t), ch(-3.0, false, true));
    }
}
