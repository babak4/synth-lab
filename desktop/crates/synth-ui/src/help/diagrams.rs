//! Animated concept diagrams for help entries (ports `src/ui/help/Diagrams.tsx`, plan R6.4), painted
//! with the egui painter. The maths is in `synth_core::viz::diagrams` and `synth_core::viz::plots`,
//! shared with the plots.
//!
//! A diagram animates from egui's clock and asks for the next frame only while it is on screen.
//! When animations are off (`style.animation_time` is 0, the closest egui has to
//! `prefers-reduced-motion`) it holds one informative frame, as the JS diagrams do.

use std::f64::consts::PI;

use egui::{Align2, FontId, Pos2, Rect, Role, Sense, Shape, Stroke, Ui, WidgetInfo, vec2};
use synth_core::contracts::{EnvPosition, EnvStage};
use synth_core::params::LfoShape;
use synth_core::viz::diagrams::{HarmonicShape, beat_hz, harmonic_series, low_pass_gain, unison_frequencies};
use synth_core::viz::plots::{EnvShape, envelope_dot, envelope_points, lfo_value};

use crate::theme;

/// The diagram names `::diagram{name="…"}` may use.
pub const DIAGRAMS: [&str; 6] = ["harmonics", "filter-sweep", "adsr", "lfo-target", "beating", "unison"];

const W: f32 = 300.0;
const H: f32 = 110.0;

/// Draws the diagram called `name`. Unknown names draw nothing, as in the JS app (the content
/// check rejects them).
pub fn diagram(ui: &mut Ui, name: &str) {
    match name {
        "harmonics" => harmonics(ui, false),
        "filter-sweep" => harmonics(ui, true),
        "adsr" => adsr(ui),
        "lfo-target" => lfo_target(ui),
        "beating" => beating(ui),
        "unison" => unison(ui),
        _ => {}
    }
}

/// The figure's accessible label, as the JS `aria-label`.
pub fn label(name: &str, shape: HarmonicShape) -> String {
    match name {
        "harmonics" | "filter-sweep" => format!(
            "Bar chart of the first {COUNT} harmonics of a {} wave{}",
            shape_name(shape),
            if name == "filter-sweep" { ", with a low-pass filter sweeping across them" } else { "" }
        ),
        "adsr" => {
            "An ADSR envelope: attack, decay, sustain and release, with a dot following a note through them"
                .to_owned()
        }
        "lfo-target" => "A slow wave on the left moves a dot along a slider on the right".to_owned(),
        "beating" => "Two close tones added together: the combined wave swells and fades".to_owned(),
        "unison" => {
            "Five slightly detuned copies of one note, drawn as five lines that spread apart".to_owned()
        }
        _ => String::new(),
    }
}

fn shape_name(shape: HarmonicShape) -> &'static str {
    match shape {
        HarmonicShape::Sine => "sine",
        HarmonicShape::Triangle => "triangle",
        HarmonicShape::Sawtooth => "sawtooth",
        HarmonicShape::Square => "square",
    }
}

/// The time to draw: egui's clock, or `held` when animations are off. Asks for another frame while
/// animating.
fn clock(ui: &Ui, held: f64) -> f64 {
    if ui.style().animation_time <= 0.0 {
        return held;
    }
    ui.ctx().request_repaint();
    ui.input(|i| i.time)
}

/// A figure: the canvas with its accessible label, then the caption. `paint` gets the painter and a
/// function mapping diagram units (0..W, 0..H) to screen points.
fn figure(
    ui: &mut Ui,
    label: &str,
    caption: &str,
    paint: impl FnOnce(&egui::Painter, &dyn Fn(f32, f32) -> Pos2),
) {
    let width = ui.available_width().clamp(120.0, W * 1.2);
    let size = vec2(width, width * H / W);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, label));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, theme::radius::MEDIUM, theme::palette(ui.ctx()).surface_2);
        let scale = rect.width() / W;
        let at = move |x: f32, y: f32| rect.min + vec2(x, y) * scale;
        paint(&painter, &at);
    }
    let p = theme::palette(ui.ctx());
    ui.label(egui::RichText::new(caption).size(theme::font::LABEL).color(p.text_muted));
}

fn polyline(points: impl IntoIterator<Item = Pos2>, stroke: Stroke) -> Shape {
    Shape::line(points.into_iter().collect(), stroke)
}

fn dashed(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: Stroke) {
    painter.extend(Shape::dashed_line(&[from, to], stroke, 4.0, 3.0));
}

fn axis_label(painter: &egui::Painter, at: Pos2, text: &str, colour: egui::Color32) {
    painter.text(at, Align2::CENTER_BOTTOM, text, FontId::proportional(theme::font::SMALL), colour);
}

// ── harmonics (and the filter sweeping them away) ──────────────────────────────────────────────

const COUNT: u32 = 16;
const SHAPES: [(HarmonicShape, &str); 4] = [
    (HarmonicShape::Sine, "Sine"),
    (HarmonicShape::Triangle, "Triangle"),
    (HarmonicShape::Sawtooth, "Saw"),
    (HarmonicShape::Square, "Square"),
];

/// Cutoff of the sweeping filter in harmonics, at `t` seconds.
pub fn sweep_cutoff(t: f64) -> f64 {
    2.0 + 13.0 * (0.5 + 0.5 * (t * 0.7 - 1.2).sin())
}

fn harmonics(ui: &mut Ui, sweep: bool) {
    let id = ui.scope_id().with(("diagram-harmonics", sweep));
    let mut shape = ui.data(|d| d.get_temp::<HarmonicShape>(id)).unwrap_or(HarmonicShape::Sawtooth);
    ui.horizontal(|ui| {
        for (s, name) in SHAPES {
            let response = ui.selectable_label(shape == s, name);
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, shape == s, name));
            if response.clicked() {
                shape = s;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, shape));

    let t = clock(ui, 6.0);
    let cutoff = if sweep { sweep_cutoff(t) } else { f64::INFINITY };
    let amps = harmonic_series(shape, COUNT);
    let p = theme::palette(ui.ctx());
    let caption = if sweep {
        "The filter cutoff (dashed) sweeps up and down; harmonics above it fade."
    } else {
        "Bars show how loud each harmonic is (1 is the fundamental)."
    };
    let name = if sweep { "filter-sweep" } else { "harmonics" };
    figure(ui, &label(name, shape), caption, |painter, at| {
        let bw = (W - 20.0) / COUNT as f32;
        for (i, a) in amps.iter().enumerate() {
            let gain = if sweep { low_pass_gain(i as f64 + 1.0, cutoff) } else { 1.0 };
            let h = (a * gain) as f32 * (H - 26.0);
            let x = 10.0 + i as f32 * bw + 2.0;
            painter.rect_filled(
                Rect::from_min_max(at(x, H - 14.0 - h), at(x + bw - 4.0, H - 14.0)),
                1.0,
                p.accent,
            );
        }
        if sweep {
            let x = 10.0 + (cutoff as f32 - 0.5) * bw;
            dashed(painter, at(x, 4.0), at(x, H - 14.0), Stroke::new(1.5, p.text));
        }
        painter.line_segment([at(10.0, H - 14.0), at(W - 10.0, H - 14.0)], Stroke::new(1.0, p.border));
        axis_label(painter, at(W / 2.0, H - 1.0), "harmonic number", p.text_muted);
    });
}

// ── ADSR ──────────────────────────────────────────────────────────────────────────────────────

const ADSR: EnvShape = EnvShape { attack: 0.12, decay: 0.3, sustain: 0.55, release: 0.5 };
const GATE: f64 = 1.6;
const CYCLE: f64 = 3.0;

/// Where a note held for [`GATE`] seconds is on the example envelope, `t` seconds into a cycle.
pub fn adsr_position(time: f64) -> EnvPosition {
    let s = ADSR;
    let t = time % CYCLE;
    let ln = 1000f64.ln();
    let (stage, elapsed) = if t < s.attack {
        (EnvStage::Attack, t)
    } else if t < s.attack + s.decay {
        (EnvStage::Decay, t - s.attack)
    } else if t < GATE {
        (EnvStage::Sustain, t - s.attack - s.decay)
    } else {
        (EnvStage::Release, t - GATE)
    };
    let level = match stage {
        EnvStage::Attack => elapsed / s.attack,
        EnvStage::Decay => s.sustain + (1.0 - s.sustain) * (-elapsed / s.decay * ln).exp(),
        EnvStage::Sustain => s.sustain,
        EnvStage::Release => s.sustain * (-elapsed / s.release * ln).exp(),
    };
    EnvPosition { stage, elapsed, level }
}

fn adsr(ui: &mut Ui) {
    let t = clock(ui, 1.0);
    let p = theme::palette(ui.ctx());
    let pts = envelope_points(&ADSR, 24);
    let dot = envelope_dot(&ADSR, &adsr_position(t), 1.0);
    let map = |x: f64, y: f64| (10.0 + x as f32 * (W - 20.0), H - 18.0 - y as f32 * (H - 36.0));
    figure(
        ui,
        &label("adsr", HarmonicShape::Sine),
        "A key is pressed (attack, decay, sustain) then released (release).",
        |painter, at| {
            let to = |x: f64, y: f64| {
                let (x, y) = map(x, y);
                at(x, y)
            };
            painter.add(polyline(pts.iter().map(|q| to(q.x, q.y)), Stroke::new(2.0, p.accent)));
            painter.circle_filled(to(dot.x, dot.y), 5.0, p.text);
            let n = pts.len() as f64;
            for (frac, letter) in [(0.1, "A"), (0.4, "D"), (0.62, "S"), (0.87, "R")] {
                let x = pts[(n * frac) as usize].x;
                axis_label(painter, at(map(x, 0.0).0, H - 2.0), letter, p.text_muted);
            }
        },
    );
}

// ── LFO moving a target ───────────────────────────────────────────────────────────────────────

fn lfo_target(ui: &mut Ui) {
    let t = clock(ui, 0.25);
    let p = theme::palette(ui.ctx());
    let phase = (t * 0.5) % 1.0;
    let v = lfo_value(LfoShape::Sine, phase) as f32;
    figure(
        ui,
        &label("lfo-target", HarmonicShape::Sine),
        "The LFO (left) moves the setting it is aimed at (right), such as the filter cutoff.",
        |painter, at| {
            axis_label(painter, at(100.0, 14.0), "LFO", p.text_muted);
            let curve = (0..=100).map(|i| {
                let x = f64::from(i) / 100.0;
                at(20.0 + x as f32 * 160.0, 34.0 - lfo_value(LfoShape::Sine, x) as f32 * 22.0)
            });
            painter.add(polyline(curve, Stroke::new(2.0, p.accent)));
            painter.circle_filled(at(20.0 + phase as f32 * 160.0, 34.0 - v * 22.0), 4.0, p.text);
            axis_label(painter, at(235.0, 14.0), "target (e.g. cutoff)", p.text_muted);
            painter.rect_filled(Rect::from_min_max(at(190.0, 30.0), at(280.0, 38.0)), 4.0, p.border);
            painter.circle_filled(at(190.0 + (0.5 + 0.5 * v) * 90.0, 34.0), 7.0, p.accent);
        },
    );
}

// ── beating ───────────────────────────────────────────────────────────────────────────────────

fn beating(ui: &mut Ui) {
    const F1: f64 = 20.0;
    const F2: f64 = 22.0; // 2 beats per window
    let t = clock(ui, 0.0);
    let p = theme::palette(ui.ctx());
    figure(
        ui,
        &label("beating", HarmonicShape::Sine),
        "Two tones a hair apart drift in and out of step. The volume pulses at the difference in frequency.",
        |painter, at| {
            for sign in [1.0, -1.0] {
                let env = (0..=100).map(|i| {
                    let x = f64::from(i) / 100.0;
                    let y = sign * (PI * beat_hz(F1, F2) * x).cos().abs();
                    at(10.0 + x as f32 * (W - 20.0), H / 2.0 - y as f32 * 40.0)
                });
                painter.extend(Shape::dashed_line(
                    &env.collect::<Vec<_>>(),
                    Stroke::new(1.0, p.text_muted),
                    3.0,
                    3.0,
                ));
            }
            let sum = (0..=220).map(|i| {
                let x = f64::from(i) / 220.0;
                let shift = x + t * 0.05;
                let y = f64::midpoint((2.0 * PI * F1 * shift).sin(), (2.0 * PI * F2 * shift).sin());
                at(10.0 + x as f32 * (W - 20.0), H / 2.0 - y as f32 * 40.0)
            });
            painter.add(polyline(sum, Stroke::new(1.5, p.accent)));
        },
    );
}

// ── unison ────────────────────────────────────────────────────────────────────────────────────

const VOICES: u32 = 5;

/// The x position (in diagram units) of each unison voice at `t` seconds.
pub fn unison_lines(t: f64) -> Vec<f32> {
    let spread = 4.0 + 26.0 * (0.5 + 0.5 * (t * 0.8 - 1.5).sin());
    unison_frequencies(440.0, VOICES, spread)
        .into_iter()
        .map(|f| W / 2.0 + (1200.0 * (f / 440.0).log2()) as f32 * 3.6)
        .collect()
}

fn unison(ui: &mut Ui) {
    let t = clock(ui, 18.0);
    let p = theme::palette(ui.ctx());
    let lines = unison_lines(t);
    figure(
        ui,
        &label("unison", HarmonicShape::Sine),
        "Unison stacks several copies of a note, each a few cents off. More spread sounds wider and thicker.",
        |painter, at| {
            for x in lines {
                painter.line_segment([at(x, 20.0), at(x, H - 20.0)], Stroke::new(2.0, p.accent));
            }
            painter.line_segment([at(10.0, H - 20.0), at(W - 10.0, H - 20.0)], Stroke::new(1.0, p.border));
            axis_label(painter, at(W / 2.0, H - 4.0), "frequency", p.text_muted);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sweep_stays_within_the_bars() {
        for i in 0..200 {
            let c = sweep_cutoff(f64::from(i) * 0.1);
            assert!((2.0..=15.0).contains(&c), "{c}");
        }
    }

    #[test]
    fn the_adsr_dot_goes_through_every_stage_and_holds_at_sustain() {
        assert_eq!(adsr_position(0.06).stage, EnvStage::Attack);
        assert!((adsr_position(0.06).level - 0.5).abs() < 1e-9);
        assert_eq!(adsr_position(0.2).stage, EnvStage::Decay);
        assert_eq!(adsr_position(1.0).stage, EnvStage::Sustain);
        assert_eq!(adsr_position(1.0).level, ADSR.sustain);
        assert_eq!(adsr_position(2.0).stage, EnvStage::Release);
        assert_eq!(adsr_position(CYCLE + 0.06).stage, EnvStage::Attack);
    }

    #[test]
    fn unison_lines_spread_symmetrically_around_the_note() {
        let lines = unison_lines(0.0);
        assert_eq!(lines.len(), VOICES as usize);
        let mean = lines.iter().sum::<f32>() / lines.len() as f32;
        assert!((mean - W / 2.0).abs() < 1.0, "{mean}");
    }

    #[test]
    fn every_diagram_has_a_label() {
        for name in DIAGRAMS {
            assert!(!label(name, HarmonicShape::Square).is_empty(), "{name}");
        }
        assert!(label("harmonics", HarmonicShape::Square).contains("square wave"));
    }
}
