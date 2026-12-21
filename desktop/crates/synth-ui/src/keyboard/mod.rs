//! The keyboard (phase R5): the laptop keyboard player (R5.5, `src/ui/keyboard/keyboard-player.ts`)
//! and the keyboard zone with the on-screen keyboard (R5.6, `KeyboardZone.tsx`,
//! `ScreenKeyboard.tsx`). The pure maths (key mapping, octave and velocity steps, key geometry) is
//! in [`synth_core::keyboard`].

mod player;
mod screen;

#[cfg(test)]
mod tests;

pub use player::{KeyboardPlayer, code_of};
pub use screen::{
    KeyboardZoneAction, KeyboardZoneModel, NOTE_READOUT_LABEL, SCREEN_KEYBOARD_LABEL, keyboard_zone,
    screen_keyboard,
};
