//! Turns wheel and key events into viewport actions (ports `src/core/piano-roll/input.ts`,
//! plan T5.3a). Pure, so the mapping (which gesture scrolls, which zooms) is tested without a GUI.
//! The egui layer fills in `Wheel` and `KeyPress` from its own events.

use super::viewport::{Axis, Size, ZOOM_STEP};

/// What a wheel or key event asks the viewport to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewAction {
    /// Scroll by pixels (see `viewport::scroll_by`).
    Scroll { dx: f64, dy: f64 },
    /// Zoom one axis about the pointer or the centre (see `viewport::zoom_axis`).
    Zoom { axis: Axis, factor: f64 },
    /// Fit the view to the notes (see `viewport::fit_to_notes`).
    Fit,
}

/// The unit a wheel delta is reported in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeltaMode {
    #[default]
    Pixel,
    Line,
    Page,
}

/// Modifier keys held during an event. `meta` is Cmd on macOS.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub meta: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Modifiers {
    /// Ctrl, Cmd or Alt: shortcuts that belong to the app, not to viewport navigation.
    fn command_like(self) -> bool {
        self.ctrl || self.meta || self.alt
    }
}

/// A wheel or trackpad scroll event.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Wheel {
    pub delta_x: f64,
    pub delta_y: f64,
    pub delta_mode: DeltaMode,
    pub mods: Modifiers,
}

/// A key press. `key` uses the DOM `KeyboardEvent.key` names (`ArrowLeft`, `PageUp`, `+`, `f`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPress<'a> {
    pub key: &'a str,
    pub mods: Modifiers,
}

const LINE_PX: f64 = 16.0;
/// Zoom per pixel of wheel travel: a 100 px notch is about 14%.
const WHEEL_ZOOM_RATE: f64 = 0.0015;
const MAX_WHEEL_ZOOM: f64 = 4.0;
const ARROW_PX: f64 = 48.0;
const SHIFT_ARROW_PX: f64 = 240.0;

/// Wheel deltas in pixels, `(dx, dy)`, whatever unit the device reports.
pub fn wheel_pixels(delta_x: f64, delta_y: f64, mode: DeltaMode, page: Size) -> (f64, f64) {
    let (kx, ky) = match mode {
        DeltaMode::Pixel => (1.0, 1.0),
        DeltaMode::Line => (LINE_PX, LINE_PX),
        DeltaMode::Page => (page.width, page.height),
    };
    (delta_x * kx, delta_y * ky)
}

/// Plain wheel scrolls (both axes for a trackpad); Shift+wheel scrolls sideways; Ctrl/Cmd+wheel (also a
/// trackpad pinch) zooms time; Alt+wheel zooms pitch.
pub fn interpret_wheel(e: &Wheel, page: Size) -> Option<ViewAction> {
    let (dx, dy) = wheel_pixels(e.delta_x, e.delta_y, e.delta_mode, page);
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    let m = e.mods;
    if m.command_like() {
        let delta = if dy.abs() >= dx.abs() { dy } else { dx };
        let factor = (-delta * WHEEL_ZOOM_RATE).exp().clamp(1.0 / MAX_WHEEL_ZOOM, MAX_WHEEL_ZOOM);
        let axis = if m.alt && !m.ctrl && !m.meta { Axis::Y } else { Axis::X };
        return Some(ViewAction::Zoom { axis, factor });
    }
    if m.shift && dx == 0.0 {
        return Some(ViewAction::Scroll { dx: dy, dy: 0.0 });
    }
    Some(ViewAction::Scroll { dx, dy })
}

/// Keys on the focused piano roll: arrows scroll (Shift for bigger steps), PageUp/PageDown scroll a
/// page of pitches, + and - zoom time, ] and [ zoom pitch, F fits the notes. Anything with Ctrl, Cmd
/// or Alt is left to the app.
pub fn interpret_key(e: &KeyPress<'_>, page: Size) -> Option<ViewAction> {
    if e.mods.command_like() {
        return None;
    }
    let step = if e.mods.shift { SHIFT_ARROW_PX } else { ARROW_PX };
    let scroll = |dx, dy| Some(ViewAction::Scroll { dx, dy });
    let zoom = |axis, factor| Some(ViewAction::Zoom { axis, factor });
    match e.key {
        "ArrowLeft" => scroll(-step, 0.0),
        "ArrowRight" => scroll(step, 0.0),
        "ArrowUp" => scroll(0.0, -step),
        "ArrowDown" => scroll(0.0, step),
        "PageUp" => scroll(0.0, -page.height * 0.9),
        "PageDown" => scroll(0.0, page.height * 0.9),
        "+" | "=" => zoom(Axis::X, ZOOM_STEP),
        "-" | "_" => zoom(Axis::X, 1.0 / ZOOM_STEP),
        "]" => zoom(Axis::Y, ZOOM_STEP),
        "[" => zoom(Axis::Y, 1.0 / ZOOM_STEP),
        "f" | "F" => Some(ViewAction::Fit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Size = Size::new(800.0, 400.0);
    const NONE: Modifiers = Modifiers { ctrl: false, meta: false, shift: false, alt: false };
    const CTRL: Modifiers = Modifiers { ctrl: true, ..NONE };
    const META: Modifiers = Modifiers { meta: true, ..NONE };
    const ALT: Modifiers = Modifiers { alt: true, ..NONE };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };

    fn wheel(delta_x: f64, delta_y: f64, mods: Modifiers) -> Wheel {
        Wheel { delta_x, delta_y, delta_mode: DeltaMode::Pixel, mods }
    }

    fn key(key: &str, mods: Modifiers) -> Option<ViewAction> {
        interpret_key(&KeyPress { key, mods }, PAGE)
    }

    fn zoom_of(a: Option<ViewAction>) -> (Axis, f64) {
        match a {
            Some(ViewAction::Zoom { axis, factor }) => (axis, factor),
            other => panic!("expected a zoom, got {other:?}"),
        }
    }

    // wheel_pixels

    #[test]
    fn passes_pixel_deltas_through_and_scales_lines_and_pages() {
        assert_eq!(wheel_pixels(3.0, 4.0, DeltaMode::Pixel, PAGE), (3.0, 4.0));
        assert_eq!(wheel_pixels(1.0, 2.0, DeltaMode::Line, PAGE), (16.0, 32.0));
        assert_eq!(wheel_pixels(1.0, 1.0, DeltaMode::Page, PAGE), (800.0, 400.0));
    }

    // interpret_wheel

    #[test]
    fn does_nothing_for_a_zero_wheel_event() {
        assert_eq!(interpret_wheel(&Wheel::default(), PAGE), None);
    }

    #[test]
    fn scrolls_on_both_axes_for_a_plain_wheel_or_trackpad() {
        assert_eq!(
            interpret_wheel(&wheel(10.0, 30.0, NONE), PAGE),
            Some(ViewAction::Scroll { dx: 10.0, dy: 30.0 })
        );
    }

    #[test]
    fn turns_shift_wheel_into_sideways_scrolling() {
        assert_eq!(
            interpret_wheel(&wheel(0.0, 40.0, SHIFT), PAGE),
            Some(ViewAction::Scroll { dx: 40.0, dy: 0.0 })
        );
    }

    #[test]
    fn keeps_the_sideways_delta_when_already_swapped_for_shift() {
        assert_eq!(
            interpret_wheel(&wheel(40.0, 0.0, SHIFT), PAGE),
            Some(ViewAction::Scroll { dx: 40.0, dy: 0.0 })
        );
    }

    #[test]
    fn zooms_time_with_ctrl_or_cmd_wheel_up_in_and_down_out() {
        for mods in [CTRL, META] {
            let (axis, up) = zoom_of(interpret_wheel(&wheel(0.0, -100.0, mods), PAGE));
            let (_, down) = zoom_of(interpret_wheel(&wheel(0.0, 100.0, mods), PAGE));
            assert_eq!(axis, Axis::X);
            assert!(up > 1.0);
            assert!(down < 1.0);
        }
    }

    #[test]
    fn zooms_pitch_with_alt() {
        assert_eq!(zoom_of(interpret_wheel(&wheel(0.0, -100.0, ALT), PAGE)).0, Axis::Y);
    }

    #[test]
    fn treats_ctrl_alt_as_time_zoom() {
        let both = Modifiers { ctrl: true, alt: true, ..NONE };
        assert_eq!(zoom_of(interpret_wheel(&wheel(0.0, -100.0, both), PAGE)).0, Axis::X);
    }

    #[test]
    fn zoom_factors_are_symmetric_and_bounded() {
        let f = |dy| zoom_of(interpret_wheel(&wheel(0.0, dy, CTRL), PAGE)).1;
        assert!((f(100.0) * f(-100.0) - 1.0).abs() < 1e-12);
        assert!(f(1e6) > 0.0);
        assert!(f(-1e6) <= 4.0);
    }

    // interpret_key

    #[test]
    fn scrolls_with_the_arrow_keys_bigger_steps_with_shift() {
        let scroll = |dx, dy| Some(ViewAction::Scroll { dx, dy });
        assert_eq!(key("ArrowRight", NONE), scroll(48.0, 0.0));
        assert_eq!(key("ArrowLeft", NONE), scroll(-48.0, 0.0));
        assert_eq!(key("ArrowUp", NONE), scroll(0.0, -48.0));
        assert_eq!(key("ArrowDown", NONE), scroll(0.0, 48.0));
        assert_eq!(key("ArrowDown", SHIFT), scroll(0.0, 240.0));
    }

    #[test]
    fn scrolls_most_of_a_page_with_page_up_and_page_down() {
        assert_eq!(key("PageDown", NONE), Some(ViewAction::Scroll { dx: 0.0, dy: 360.0 }));
        assert_eq!(key("PageUp", NONE), Some(ViewAction::Scroll { dx: 0.0, dy: -360.0 }));
    }

    #[test]
    fn zooms_time_with_plus_and_minus_with_or_without_shift() {
        let x = |factor| Some(ViewAction::Zoom { axis: Axis::X, factor });
        assert_eq!(key("+", SHIFT), x(ZOOM_STEP));
        assert_eq!(key("=", NONE), x(ZOOM_STEP));
        assert_eq!(key("-", NONE), x(1.0 / ZOOM_STEP));
    }

    #[test]
    fn zooms_pitch_with_brackets() {
        let y = |factor| Some(ViewAction::Zoom { axis: Axis::Y, factor });
        assert_eq!(key("]", NONE), y(ZOOM_STEP));
        assert_eq!(key("[", NONE), y(1.0 / ZOOM_STEP));
    }

    #[test]
    fn fits_with_f() {
        assert_eq!(key("f", NONE), Some(ViewAction::Fit));
        assert_eq!(key("F", SHIFT), Some(ViewAction::Fit));
    }

    #[test]
    fn leaves_modified_keys_and_everything_else_alone() {
        for mods in [CTRL, META, ALT] {
            assert_eq!(key("ArrowLeft", mods), None);
            assert_eq!(key("-", mods), None);
        }
        for k in ["a", "Escape", " "] {
            assert_eq!(key(k, NONE), None);
        }
    }
}
