//! Spectrum analyser of the output (ports `src/ui/visualisers/Spectrum.tsx`): log frequency axis,
//! labelled with octave Cs (C2, C3, ...) and decade marks.

use egui::{Align2, Color32, FontId, Mesh, Pos2, Rect, Role, Stroke, Ui, pos2, vec2};
use synth_core::contracts::engine::AnalyserLike;
use synth_core::viz::spectrum::{
    SPECTRUM_MAX_HZ, SPECTRUM_MIN_HZ, bins_to_columns, db_to_y, spectrum_grid, visible_labels,
};

use super::{VIZ_HEIGHT, canvas, fit_width, with_scratch};
use crate::theme;

/// Accessible name of the spectrum.
pub const SPECTRUM_LABEL: &str = "Spectrum analyser of the output";
/// Width of the spectrum (`.viz.spectrum`).
pub const SPECTRUM_WIDTH: f32 = 220.0;
/// Room left above the tallest column, as in the JS.
const TOP_ROOM: f32 = 14.0;
/// Minimum label width and gap between labels, in pixels (`visibleLabels` defaults).
const LABEL_PX: f64 = 24.0;
const LABEL_GAP_PX: f64 = 6.0;

/// Draws the spectrum at its JS size, or narrower if the space is narrower. `a4` (master tune)
/// places the note gridlines.
pub fn spectrum(ui: &mut Ui, analyser: &dyn AnalyserLike, sample_rate: f64, a4: f64) {
    let width = fit_width(ui, SPECTRUM_WIDTH);
    spectrum_sized(ui, vec2(width, VIZ_HEIGHT), analyser, sample_rate, a4);
}

pub(crate) fn spectrum_sized(
    ui: &mut Ui,
    size: egui::Vec2,
    analyser: &dyn AnalyserLike,
    sample_rate: f64,
    a4: f64,
) {
    let (response, painter) = canvas(ui, size, Role::Image, SPECTRUM_LABEL);
    let rect = response.rect;
    let p = theme::palette(ui.ctx());

    let grid = spectrum_grid(a4);
    let labelled = visible_labels(&grid, f64::from(rect.width()), LABEL_PX, LABEL_GAP_PX);
    let font = FontId::proportional(10.0);
    for (i, g) in grid.iter().enumerate() {
        let x = (rect.left() + g.x as f32 * rect.width()).round() + 0.5;
        let colour = if g.strong { p.text_muted.gamma_multiply(0.6) } else { p.border.gamma_multiply(0.35) };
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, colour));
        if labelled.contains(&i) {
            painter.text(
                pos2(x + 2.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                &g.label,
                font.clone(),
                p.text_muted,
            );
        }
    }

    let bins = analyser.frequency_bin_count();
    if bins < 2 {
        return;
    }
    let (min_db, max_db) = (f64::from(analyser.min_decibels()), f64::from(analyser.max_decibels()));
    let columns = (rect.width().floor() as usize).max(2);
    let heights = with_scratch(ui, response.id.with("bins"), bins, |buf| {
        analyser.float_frequency_data(buf);
        bins_to_columns(buf, sample_rate, columns, SPECTRUM_MIN_HZ, SPECTRUM_MAX_HZ)
            .into_iter()
            .map(|db| db_to_y(f64::from(db), min_db, max_db) as f32)
            .collect::<Vec<_>>()
    });
    painter.add(filled_area(rect, &heights, rect.height() - TOP_ROOM, p.accent.gamma_multiply(0.85)));
}

/// A mesh filling from the bottom of `rect` up to each column's height (0 to 1 of `span` pixels),
/// columns spread evenly across the width. A mesh, because the outline is not convex.
fn filled_area(rect: Rect, heights: &[f32], span: f32, colour: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    let last = heights.len().saturating_sub(1).max(1) as f32;
    for (c, &h) in heights.iter().enumerate() {
        let x = rect.left() + c as f32 / last * rect.width();
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), colour);
        mesh.colored_vertex(Pos2::new(x, rect.bottom() - h * span), colour);
        if c > 0 {
            let i = (2 * c) as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_rises_from_the_bottom_to_each_column() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 72.0));
        let mesh = filled_area(rect, &[0.0, 1.0, 0.5], 58.0, Color32::WHITE);
        let ys: Vec<(f32, f32)> = mesh.vertices.iter().map(|v| (v.pos.x, v.pos.y)).collect();
        assert_eq!(
            ys,
            vec![(0.0, 72.0), (0.0, 72.0), (50.0, 72.0), (50.0, 14.0), (100.0, 72.0), (100.0, 43.0)]
        );
        assert_eq!(mesh.indices.len(), 12);
        assert!(mesh.is_valid());
    }
}
