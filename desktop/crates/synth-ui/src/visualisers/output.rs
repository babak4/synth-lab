//! The output strip: scope, spectrum and level meter side by side (ports the visualiser half of
//! `src/ui/OutputStrip.tsx`). Pinned with the keyboard so it is visible on every tab.

use egui::{Ui, vec2};
use synth_core::contracts::engine::{AnalyserLike, MeterReading};

use super::scope::{SCOPE_WIDTH, scope_sized};
use super::spectrum::{SPECTRUM_WIDTH, spectrum_sized};
use super::{VIZ_HEIGHT, frame_dt, meter, request_repaint_while_running};

/// Width kept for the meter column (the clip indicator is the widest part).
const METER_COLUMN: f32 = 30.0;

/// What the output strip shows this frame.
#[derive(Clone, Copy)]
pub struct OutputInput<'a> {
    /// The master analyser (`AudioHost::analyser`).
    pub analyser: &'a dyn AnalyserLike,
    /// `AudioHost::sample_rate`.
    pub sample_rate: f64,
    /// `AudioHost::meter`.
    pub meter: MeterReading,
    /// Pitch in Hz of the last note played, for the scope's trigger window.
    pub held_hz: Option<f64>,
    /// Master tune, for the spectrum's note gridlines.
    pub a4: f64,
    /// Whether there is anything to animate; only then is the next frame requested.
    pub animate: bool,
}

impl std::fmt::Debug for OutputInput<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputInput")
            .field("sample_rate", &self.sample_rate)
            .field("meter", &self.meter)
            .field("held_hz", &self.held_hz)
            .field("a4", &self.a4)
            .field("animate", &self.animate)
            .finish_non_exhaustive()
    }
}

/// What the user did in the output strip.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OutputStripResponse {
    /// The clip indicator was clicked: call `AudioHost::reset_clip`.
    pub reset_clip: bool,
}

/// Draws scope, spectrum and meter in a row across the available width (the scope and spectrum
/// share it 140 to 220, as in the JS), and requests the next frame while there is something to animate.
pub fn output_strip(ui: &mut Ui, input: &OutputInput<'_>) -> OutputStripResponse {
    request_repaint_while_running(ui.ctx(), input.animate);
    let dt = frame_dt(ui.ctx());
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let (scope_w, spectrum_w) = split(ui.available_width(), gap);
        scope_sized(ui, vec2(scope_w, VIZ_HEIGHT), input.analyser, input.sample_rate, input.held_hz);
        spectrum_sized(ui, vec2(spectrum_w, VIZ_HEIGHT), input.analyser, input.sample_rate, input.a4);
        let m = ui.allocate_ui(vec2(METER_COLUMN, VIZ_HEIGHT + 20.0), |ui| meter(ui, input.meter, dt)).inner;
        OutputStripResponse { reset_clip: m.reset_clip }
    })
    .inner
}

/// Widths of the scope and spectrum in `available` pixels, leaving the meter column and two gaps.
/// They share what is left in the JS proportions, and never shrink below a quarter of their JS
/// widths.
fn split(available: f32, gap: f32) -> (f32, f32) {
    let total = SCOPE_WIDTH + SPECTRUM_WIDTH;
    let room = if available.is_finite() { available - METER_COLUMN - 2.0 * gap } else { total };
    let room = room.max(total / 4.0);
    (room * SCOPE_WIDTH / total, room * SPECTRUM_WIDTH / total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_shell_strip_in_the_js_proportions() {
        let (scope, spectrum) = split(440.0, 8.0);
        assert!((scope + spectrum + METER_COLUMN + 16.0 - 440.0).abs() < 1e-3);
        assert!((scope / spectrum - 140.0 / 220.0).abs() < 1e-4);
    }

    #[test]
    fn never_collapses_and_survives_unbounded_space() {
        let (scope, spectrum) = split(10.0, 8.0);
        assert!(scope > 30.0 && spectrum > 50.0);
        assert_eq!(split(f32::INFINITY, 8.0), (SCOPE_WIDTH, SPECTRUM_WIDTH));
    }
}
