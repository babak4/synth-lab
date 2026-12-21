//! App-wide (non-patch) settings (ports `src/state/app-store.ts`): master volume, the keyboard
//! player's octave and velocity, whether audio is on, and whether key presses play notes. Tempo
//! lives in the project ([`ProjectStore::set_tempo`](crate::ProjectStore::set_tempo)), as in the JS app.

use synth_core::params::{ParamId, scale};

/// The top bar's audio switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioState {
    #[default]
    Off,
    Starting,
    On,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppStore {
    master_volume_db: f64,
    kbd_octave: f64,
    kbd_velocity: f64,
    audio: AudioState,
    keyboard_live: bool,
    revision: u64,
}

impl Default for AppStore {
    fn default() -> Self {
        let default = |id: ParamId| id.def().continuous().expect("global params are continuous").default;
        AppStore {
            master_volume_db: default(ParamId::MasterVolume),
            kbd_octave: default(ParamId::KbdOctave),
            kbd_velocity: default(ParamId::KbdVelocity),
            audio: AudioState::Off,
            keyboard_live: false,
            revision: 0,
        }
    }
}

impl AppStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn master_volume_db(&self) -> f64 {
        self.master_volume_db
    }

    /// Octave offset of the keyboard player (-3 to 2).
    pub fn kbd_octave(&self) -> i32 {
        self.kbd_octave as i32
    }

    /// Velocity the keyboard player plays at (1 to 127).
    pub fn kbd_velocity(&self) -> u8 {
        self.kbd_velocity as u8
    }

    pub fn audio(&self) -> AudioState {
        self.audio
    }

    /// True when key presses will play notes (window focused, not typing in a text field).
    pub fn keyboard_live(&self) -> bool {
        self.keyboard_live
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Sets a global parameter, clamped and quantised to its registry range. Patch parameters are
    /// ignored (they belong to the patch store).
    pub fn set_global(&mut self, id: ParamId, value: f64) {
        let Some(def) = id.def().continuous() else { return };
        let v = scale::quantise(def, value);
        let slot = match id {
            ParamId::MasterVolume => &mut self.master_volume_db,
            ParamId::KbdOctave => &mut self.kbd_octave,
            ParamId::KbdVelocity => &mut self.kbd_velocity,
            _ => return,
        };
        if *slot != v {
            *slot = v;
            self.bump();
        }
    }

    pub fn set_audio(&mut self, audio: AudioState) {
        if self.audio != audio {
            self.audio = audio;
            self.bump();
        }
    }

    pub fn set_keyboard_live(&mut self, live: bool) {
        if self.keyboard_live != live {
            self.keyboard_live = live;
            self.bump();
        }
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_at_the_registry_defaults_with_master_volume_at_minus_12_db() {
        let s = AppStore::new();
        assert_eq!(s.master_volume_db(), -12.0);
        assert_eq!(s.kbd_octave(), 0);
        assert_eq!(s.kbd_velocity(), 96);
        assert_eq!(s.audio(), AudioState::Off);
        assert!(!s.keyboard_live());
    }

    #[test]
    fn clamps_and_quantises_global_params_to_their_registry_ranges() {
        let mut s = AppStore::new();
        s.set_global(ParamId::KbdOctave, 9.0);
        assert_eq!(s.kbd_octave(), 2);
        s.set_global(ParamId::KbdOctave, -9.0);
        assert_eq!(s.kbd_octave(), -3);
        s.set_global(ParamId::KbdVelocity, 200.4);
        assert_eq!(s.kbd_velocity(), 127);
        s.set_global(ParamId::MasterVolume, 5.0);
        assert_eq!(s.master_volume_db(), 0.0);
    }

    #[test]
    fn revision_moves_only_on_change() {
        let mut s = AppStore::new();
        s.set_global(ParamId::FilterCutoff, 100.0);
        s.set_global(ParamId::KbdOctave, 0.0);
        s.set_audio(AudioState::Off);
        assert_eq!(s.revision(), 0);
        s.set_audio(AudioState::Starting);
        s.set_keyboard_live(true);
        assert_eq!(s.revision(), 2);
    }
}
