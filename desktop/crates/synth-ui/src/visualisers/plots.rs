//! Per-section plots (ports `src/ui/visualisers/Plots.tsx`, plan R5.3): the ADSR shape with a dot
//! for every sounding voice, the filter's frequency response moving with its modulation, and one
//! LFO cycle with a phase marker. The geometry is [`synth_core::viz::plots`].

use egui::{Color32, Pos2, Role, Shape, Stroke, Ui, pos2, vec2};
use synth_core::contracts::engine::VoiceState;
use synth_core::modulation::velocity_scale;
use synth_core::params::{LfoShape, ParamId, PatchParams, scale::format_value};
use synth_core::viz::Point;
use synth_core::viz::plots::{
    EnvShape, FilterParams, effective_cutoff_hz, envelope_dot, envelope_points, lfo_marker, lfo_points,
};
use synth_core::viz::spectrum::{db_to_y, freq_x};

use super::response::response_curve;
use super::{PlotArea, VIZ_HEIGHT, canvas, fit_width};
use crate::theme;

/// Inset of every plot, in pixels.
const PAD: f32 = 4.0;
/// dB at the bottom and top of the filter plot.
pub const FILTER_DB_MIN: f64 = -36.0;
pub const FILTER_DB_MAX: f64 = 24.0;
/// Points on a filter response curve.
const FILTER_POINTS: usize = 160;
/// At most this many voices get their own (fainter) filter curve.
const FILTER_VOICES: usize = 4;
/// Accessible name of the LFO plot.
pub const LFO_PLOT_LABEL: &str = "LFO shape";

const ENV_WIDTH: f32 = 300.0;
const FILTER_WIDTH: f32 = 260.0;
const LFO_WIDTH: f32 = 200.0;
const LFO_HEIGHT: f32 = 64.0;

/// Which envelope a plot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvKind {
    Amp,
    Filter,
}

impl EnvKind {
    /// Accessible name of its plot.
    pub fn label(self) -> &'static str {
        match self {
            Self::Amp => "Amp envelope shape",
            Self::Filter => "Filter envelope shape",
        }
    }

    pub fn shape(self, p: &PatchParams) -> EnvShape {
        match self {
            Self::Amp => EnvShape::amp(p),
            Self::Filter => EnvShape::filter(p),
        }
    }

    /// The envelope's velocity sensitivity.
    pub fn velocity_sensitivity(self, p: &PatchParams) -> f64 {
        match self {
            Self::Amp => p.amp_env_velocity,
            Self::Filter => p.filter_env_velocity,
        }
    }

    fn position(self, v: &VoiceState) -> &synth_core::contracts::engine::EnvPosition {
        match self {
            Self::Amp => &v.amp,
            Self::Filter => &v.filter,
        }
    }
}

/// The ADSR of `kind` from `params`, with a dot for each of `voices` where it is in the envelope;
/// held notes get a larger dot. Each dot is measured against its voice's velocity-scaled peak, so
/// a quiet note rides the same curve.
pub fn envelope_plot(ui: &mut Ui, kind: EnvKind, params: &PatchParams, voices: &[VoiceState]) {
    let size = vec2(fit_width(ui, ENV_WIDTH), VIZ_HEIGHT);
    let (response, painter) = canvas(ui, size, Role::Image, kind.label());
    let area = PlotArea::new(response.rect, PAD);
    let p = theme::palette(ui.ctx());
    let shape = kind.shape(params);
    let sensitivity = kind.velocity_sensitivity(params);
    painter.add(polyline(&area, &envelope_points(&shape, 24), p.text, 2.0));
    for v in voices {
        let peak = velocity_scale(f64::from(v.velocity), sensitivity);
        let dot = envelope_dot(&shape, kind.position(v), peak);
        painter.circle_filled(area.to_screen(dot), if v.held { 4.5 } else { 3.5 }, p.accent);
    }
}

/// Accessible name of the filter plot, e.g. "Filter response: Low-pass at 8.00 kHz".
pub fn filter_plot_label(params: &PatchParams) -> String {
    let value = |id: ParamId| params.get(id).map_or_default(|v| format_value(id.def(), v));
    format!("Filter response: {} at {}", value(ParamId::FilterType), value(ParamId::FilterCutoff))
}

/// The filter's response at the set cutoff, plus a fainter curve for each of the last four
/// `voices` at its live cutoff (moved by the filter envelope, key tracking and the LFO at
/// `lfo_phase`). `sample_rate` is the audio host's.
pub fn filter_plot(
    ui: &mut Ui,
    params: &PatchParams,
    voices: &[VoiceState],
    lfo_phase: f64,
    sample_rate: f64,
) {
    let size = vec2(fit_width(ui, FILTER_WIDTH), VIZ_HEIGHT);
    let (response, painter) = canvas(ui, size, Role::Image, &filter_plot_label(params));
    let rect = response.rect;
    let area = PlotArea::new(rect, PAD);
    let p = theme::palette(ui.ctx());

    let grid = Stroke::new(1.0, p.border.gamma_multiply(0.5));
    let zero = area.y(db_to_y(0.0, FILTER_DB_MIN, FILTER_DB_MAX)).round() + 0.5;
    painter.line_segment([pos2(rect.left(), zero), pos2(rect.right(), zero)], grid);
    for hz in [100.0, 1000.0, 10000.0] {
        let x = area.x(freq_x(hz)).round() + 0.5;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], grid);
    }

    let curve = |cutoff: f64| {
        response_curve(
            params.filter_type,
            cutoff,
            params.filter_resonance,
            sample_rate,
            FILTER_POINTS,
            (FILTER_DB_MIN, FILTER_DB_MAX),
        )
    };
    let fp = FilterParams::from(params);
    for v in &voices[voices.len().saturating_sub(FILTER_VOICES)..] {
        let cutoff = effective_cutoff_hz(&fp, Some(v), lfo_phase, sample_rate / 2.0);
        let alpha = if v.held { 0.55 } else { 0.25 };
        painter.add(polyline(&area, &curve(cutoff), p.accent.gamma_multiply(alpha), 1.5));
    }
    painter.add(polyline(&area, &curve(params.filter_cutoff), p.text, 2.0));
}

/// One cycle of `shape` with a marker at `phase` (which may run past 1).
pub fn lfo_plot(ui: &mut Ui, shape: LfoShape, phase: f64) {
    let size = vec2(fit_width(ui, LFO_WIDTH), LFO_HEIGHT);
    let (response, painter) = canvas(ui, size, Role::Image, LFO_PLOT_LABEL);
    let rect = response.rect;
    let area = PlotArea::new(rect, PAD);
    let p = theme::palette(ui.ctx());
    let mid = rect.center().y.round() + 0.5;
    painter.line_segment(
        [pos2(rect.left(), mid), pos2(rect.right(), mid)],
        Stroke::new(1.0, p.border.gamma_multiply(0.5)),
    );
    painter.add(polyline(&area, &lfo_points(shape, 128), p.text, 2.0));
    painter.circle_filled(area.to_screen(lfo_marker(shape, phase)), 4.5, p.accent);
}

fn polyline(area: &PlotArea, points: &[Point], colour: Color32, width: f32) -> Shape {
    let pts: Vec<Pos2> = area.polyline(points);
    Shape::line(pts, Stroke::new(width, colour))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_label_names_type_and_cutoff() {
        let p = PatchParams { filter_cutoff: 8000.0, ..PatchParams::default() };
        let label = filter_plot_label(&p);
        assert!(label.starts_with("Filter response: "), "{label}");
        assert!(label.ends_with(" at 8.00 kHz"), "{label}");
    }

    #[test]
    fn env_kinds_read_their_own_parameters() {
        let p = PatchParams { amp_env_velocity: 0.25, filter_env_velocity: 0.75, ..PatchParams::default() };
        assert_eq!(EnvKind::Amp.velocity_sensitivity(&p), 0.25);
        assert_eq!(EnvKind::Filter.velocity_sensitivity(&p), 0.75);
        assert_eq!(EnvKind::Filter.shape(&p), EnvShape::filter(&p));
    }
}
