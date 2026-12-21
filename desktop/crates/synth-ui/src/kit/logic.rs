//! Pure interaction maths shared by the knob, slider and segmented controls (ports
//! `src/ui/components/control-logic.ts`, plan T0.3). Drag, wheel and keys all work in normalised
//! 0 to 1 position, so log and exp scales feel even across their range. Value mapping, formatting
//! and typed parsing come from `synth_core::params::{scale, parse}`.

use egui::Key;
use synth_core::params::Continuous;
use synth_core::params::parse::{ParseError, Parsed, parse_value};
use synth_core::params::scale::{norm_to_value, quantise, step_count, value_to_norm};

/// Points of vertical drag for a full 0 to 1 sweep.
pub const DRAG_RANGE_PX: f64 = 180.0;
/// How much finer a drag, arrow or wheel step is with Shift held.
pub const FINE_FACTOR: f64 = 0.1;
const KEY_NORM_STEP: f64 = 0.02;
const KEY_NORM_FINE: f64 = 0.005;
const KEY_NORM_PAGE: f64 = 0.1;
const WHEEL_NORM_STEP: f64 = 0.02;

/// Knob arc sweep: 270 degrees from -135 to +135 (0 = straight up).
pub const KNOB_START_DEG: f64 = -135.0;
pub const KNOB_SWEEP_DEG: f64 = 270.0;

/// Change of normalised position for a vertical drag of `dy` points (down is positive).
pub fn drag_norm_delta(dy: f64, fine: bool) -> f64 {
    (-dy / DRAG_RANGE_PX) * if fine { FINE_FACTOR } else { 1.0 }
}

/// Dragging up (negative `dy` in screen space) increases the value.
pub fn drag_value(def: &Continuous, start_value: f64, dy: f64, fine: bool) -> f64 {
    norm_to_value(def, value_to_norm(def, start_value) + drag_norm_delta(dy, fine))
}

/// Steps the value by `direction` (+1 or -1) of `norm` normalised units, or by whole steps on
/// stepped controls.
fn nudge(def: &Continuous, value: f64, direction: f64, norm: f64) -> f64 {
    if let Some(steps) = step_count(def) {
        let steps_to_move = (norm * f64::from(steps - 1)).round().max(1.0);
        return quantise(def, value + direction * steps_to_move * def.step);
    }
    norm_to_value(def, value_to_norm(def, value) + direction * norm)
}

/// The new value for a key press, or `None` if the key is not one a value control handles.
pub fn key_value(def: &Continuous, value: f64, key: Key, shift: bool) -> Option<f64> {
    let arrow = if shift { KEY_NORM_FINE } else { KEY_NORM_STEP };
    Some(match key {
        Key::ArrowUp | Key::ArrowRight => nudge(def, value, 1.0, arrow),
        Key::ArrowDown | Key::ArrowLeft => nudge(def, value, -1.0, arrow),
        Key::PageUp => nudge(def, value, 1.0, KEY_NORM_PAGE),
        Key::PageDown => nudge(def, value, -1.0, KEY_NORM_PAGE),
        Key::Home => def.min,
        Key::End => def.max,
        _ => return None,
    })
}

/// One accessibility increment or decrement: the same as an arrow key.
pub fn increment_value(def: &Continuous, value: f64, up: bool) -> f64 {
    nudge(def, value, if up { 1.0 } else { -1.0 }, KEY_NORM_STEP)
}

/// Wheel up (negative `delta_y`, browser convention) increases the value.
pub fn wheel_value(def: &Continuous, value: f64, delta_y: f64, shift: bool) -> f64 {
    let direction = if delta_y < 0.0 { 1.0 } else { -1.0 };
    nudge(def, value, direction, if shift { KEY_NORM_FINE } else { WHEEL_NORM_STEP })
}

/// Angle of the knob pointer in degrees, 0 = up, clockwise.
pub fn knob_angle(norm: f64) -> f64 {
    KNOB_START_DEG + norm * KNOB_SWEEP_DEG
}

/// Slider position: 0 to 1, or a whole step index on stepped controls.
pub fn slider_position(def: &Continuous, value: f64) -> f64 {
    let norm = value_to_norm(def, value);
    match step_count(def) {
        Some(steps) => (norm * f64::from(steps - 1)).round(),
        None => norm,
    }
}

/// Inverse of [`slider_position`].
pub fn slider_value(def: &Continuous, position: f64) -> f64 {
    match step_count(def) {
        Some(steps) => norm_to_value(def, position / f64::from(steps - 1)),
        None => norm_to_value(def, position),
    }
}

/// The largest slider position (1, or the last step index).
pub fn slider_max(def: &Continuous) -> f64 {
    step_count(def).map_or(1.0, |steps| f64::from(steps - 1))
}

/// Reads a typed value ("2.5k", "300 ms", "-12 dB"), clamped and snapped like a drag.
pub fn parse_typed(def: &Continuous, text: &str) -> Result<Parsed, ParseError> {
    parse_value(def, text)
}

/// The option index a key moves a segmented control to, wrapping at the ends, or `None` if the
/// key is not handled.
pub fn segment_index(current: usize, len: usize, key: Key) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        Key::ArrowRight | Key::ArrowDown => Some((current + 1) % len),
        Key::ArrowLeft | Key::ArrowUp => Some((current + len - 1) % len),
        Key::Home => Some(0),
        Key::End => Some(len - 1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! Ports `src/ui/components/control-logic.test.ts`.
    use super::*;
    use synth_core::params::ParamId;

    fn def(id: ParamId) -> &'static Continuous {
        id.def().continuous().expect("continuous parameter")
    }

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn log_scale_places_each_decade_at_equal_distance() {
        let cutoff = def(ParamId::FilterCutoff);
        let (n200, n2000, n20000) =
            (value_to_norm(cutoff, 200.0), value_to_norm(cutoff, 2000.0), value_to_norm(cutoff, 20000.0));
        assert!(close(n2000 - n200, n20000 - n2000, 1e-10));
        assert!(close(value_to_norm(cutoff, (20.0f64 * 20000.0).sqrt()), 0.5, 1e-10));
        assert!(close(norm_to_value(cutoff, 0.5), 632.455, 0.01));
    }

    #[test]
    fn drag_sweeps_clamps_and_goes_fine_with_shift() {
        let cutoff = def(ParamId::FilterCutoff);
        assert!(close(drag_value(cutoff, 20.0, -DRAG_RANGE_PX, false), 20000.0, 0.5));
        assert_eq!(drag_value(cutoff, 20.0, 500.0, false), 20.0);
        assert!(drag_value(cutoff, 1000.0, 20.0, false) < 1000.0);
        let mix = def(ParamId::MixOscA);
        let coarse = drag_value(mix, 0.5, -18.0, false) - 0.5;
        let fine = drag_value(mix, 0.5, -18.0, true) - 0.5;
        assert!(close(fine / coarse, 0.1, 1e-5));
        let octave = drag_value(def(ParamId::OscAOctave), 0.0, -37.0, false);
        assert_eq!(octave.fract(), 0.0);
    }

    #[test]
    fn arrows_move_two_percent_and_shift_is_finer() {
        let m = def(ParamId::MixOscA);
        assert!(close(key_value(m, 0.5, Key::ArrowUp, false).unwrap(), 0.52, 1e-6));
        assert!(close(key_value(m, 0.5, Key::ArrowDown, false).unwrap(), 0.48, 1e-6));
        assert!(close(key_value(m, 0.5, Key::ArrowRight, true).unwrap(), 0.505, 1e-6));
    }

    #[test]
    fn arrows_move_one_step_on_stepped_controls() {
        assert_eq!(key_value(def(ParamId::OscAOctave), 0.0, Key::ArrowUp, false), Some(1.0));
        assert_eq!(key_value(def(ParamId::OscAOctave), 2.0, Key::ArrowUp, false), Some(2.0));
        assert_eq!(key_value(def(ParamId::VoiceCount), 8.0, Key::ArrowDown, false), Some(7.0));
        assert_eq!(key_value(def(ParamId::FilterKeyTracking), 0.0, Key::ArrowUp, false), Some(0.5));
    }

    #[test]
    fn home_end_page_and_unknown_keys() {
        let cutoff = def(ParamId::FilterCutoff);
        assert_eq!(key_value(cutoff, 500.0, Key::Home, false), Some(20.0));
        assert_eq!(key_value(cutoff, 500.0, Key::End, false), Some(20000.0));
        assert_eq!(key_value(cutoff, 500.0, Key::A, false), None);
        let m = def(ParamId::MixOscA);
        let page = key_value(m, 0.5, Key::PageUp, false).unwrap() - 0.5;
        let arrow = key_value(m, 0.5, Key::ArrowUp, false).unwrap() - 0.5;
        assert!(page > arrow);
    }

    #[test]
    fn wheel_up_increases() {
        let m = def(ParamId::MixOscA);
        assert!(wheel_value(m, 0.5, -100.0, false) > 0.5);
        assert!(wheel_value(m, 0.5, 100.0, false) < 0.5);
    }

    #[test]
    fn slider_mapping_round_trips() {
        for id in
            [ParamId::AmpEnvAttack, ParamId::OscAOctave, ParamId::VoiceCount, ParamId::FilterKeyTracking]
        {
            let d = def(id);
            for v in [d.min, d.default, d.max] {
                assert!(close(slider_value(d, slider_position(d, v)), v, 1e-6), "{id} {v}");
            }
        }
        assert_eq!(slider_max(def(ParamId::OscAOctave)), 4.0);
        assert_eq!(slider_max(def(ParamId::FilterCutoff)), 1.0);
    }

    #[test]
    fn knob_sweeps_270_degrees() {
        assert_eq!(knob_angle(0.0), -135.0);
        assert_eq!(knob_angle(0.5), 0.0);
        assert_eq!(knob_angle(1.0), 135.0);
    }

    #[test]
    fn typed_values_reuse_the_core_parser() {
        let cutoff = def(ParamId::FilterCutoff);
        assert!(close(parse_typed(cutoff, "2.5k").unwrap().value, 2500.0, 1e-9));
        assert_eq!(parse_typed(cutoff, "90k").unwrap().value, 20000.0);
        assert!(parse_typed(cutoff, "loud").is_err());
    }

    #[test]
    fn segments_wrap_and_jump() {
        assert_eq!(segment_index(2, 5, Key::ArrowRight), Some(3));
        assert_eq!(segment_index(0, 5, Key::ArrowLeft), Some(4));
        assert_eq!(segment_index(4, 5, Key::ArrowDown), Some(0));
        assert_eq!(segment_index(2, 5, Key::End), Some(4));
        assert_eq!(segment_index(2, 5, Key::Home), Some(0));
        assert_eq!(segment_index(2, 5, Key::Z), None);
    }
}
