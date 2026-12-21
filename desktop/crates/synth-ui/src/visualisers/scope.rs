//! Oscilloscope of the output (ports `src/ui/visualisers/Scope.tsx`), triggered on the latest
//! note's period so a held note stands still.

use egui::{Pos2, Role, Shape, Stroke, Ui, pos2, vec2};
use synth_core::contracts::engine::AnalyserLike;
use synth_core::viz::scope::{ScopeTrace, scope_trace};

use super::{VIZ_HEIGHT, canvas, fit_width, with_scratch};
use crate::theme;

/// Accessible name of the scope.
pub const SCOPE_LABEL: &str = "Oscilloscope of the output";
/// Width of the scope (`.viz.scope`).
pub const SCOPE_WIDTH: f32 = 140.0;
/// Cycles of the held note shown.
const PERIODS: f64 = 3.0;

/// Draws the scope at its JS size, or narrower if the space is narrower. `hz` is the pitch of the
/// last note played, which sets the trigger window; `None` shows a quarter of the buffer.
pub fn scope(ui: &mut Ui, analyser: &dyn AnalyserLike, sample_rate: f64, hz: Option<f64>) {
    let width = fit_width(ui, SCOPE_WIDTH);
    scope_sized(ui, vec2(width, VIZ_HEIGHT), analyser, sample_rate, hz);
}

pub(crate) fn scope_sized(
    ui: &mut Ui,
    size: egui::Vec2,
    analyser: &dyn AnalyserLike,
    sample_rate: f64,
    hz: Option<f64>,
) {
    let (response, painter) = canvas(ui, size, Role::Image, SCOPE_LABEL);
    let rect = response.rect;
    let p = theme::palette(ui.ctx());
    let mid = rect.center().y;
    painter.line_segment([pos2(rect.left(), mid), pos2(rect.right(), mid)], Stroke::new(1.0, p.border));

    let points = with_scratch(ui, response.id.with("samples"), analyser.fft_size(), |buf| {
        analyser.float_time_domain_data(buf);
        let trace = scope_trace(buf, sample_rate, hz, PERIODS);
        trace_points(buf, trace, rect.left(), rect.width(), mid, rect.height() / 2.0 - 4.0)
    });
    if points.len() >= 2 {
        painter.add(Shape::line(points, Stroke::new(2.0, p.accent)));
    }
}

/// Screen points of a trace: sample `start + i` at x = (i - offset) / (length - 1) of the width,
/// so the sub-sample trigger keeps a held note still from frame to frame; full scale reaches
/// `half_height` from the middle.
fn trace_points(
    samples: &[f32],
    t: ScopeTrace,
    left: f32,
    width: f32,
    mid: f32,
    half_height: f32,
) -> Vec<Pos2> {
    if t.length < 2 {
        return Vec::new();
    }
    let span = (t.length - 1) as f64;
    samples[t.start..t.start + t.length]
        .iter()
        .enumerate()
        .map(|(i, &s)| pos2(left + ((i as f64 - t.offset) / span) as f32 * width, mid - s * half_height))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_spans_the_width_shifted_by_the_sub_sample_offset() {
        let samples = [0.0, 0.5, 1.0, 0.5, 0.0, -1.0];
        let t = ScopeTrace { start: 1, offset: 0.5, length: 5 };
        let pts = trace_points(&samples, t, 0.0, 80.0, 50.0, 40.0);
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0], pos2(-10.0, 30.0));
        assert_eq!(pts[1], pos2(10.0, 10.0));
        assert_eq!(pts[4], pos2(70.0, 90.0));
    }

    #[test]
    fn a_trace_shorter_than_two_samples_draws_nothing() {
        let t = ScopeTrace { start: 0, offset: 0.0, length: 1 };
        assert_eq!(trace_points(&[0.0; 4], t, 0.0, 10.0, 5.0, 5.0), Vec::<Pos2>::new());
    }
}
