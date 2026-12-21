//! Plot coordinates to screen pixels (the `PAD` maths of `Plots.tsx` and the per-canvas scaling
//! in `Scope.tsx` and `Spectrum.tsx`).

use egui::{Pos2, Rect, pos2};
use synth_core::viz::Point;

/// Maps 0 to 1 plot coordinates (x right, y up) onto a screen rectangle inset by `pad`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotArea {
    pub rect: Rect,
    pub pad: f32,
}

impl PlotArea {
    pub fn new(rect: Rect, pad: f32) -> Self {
        Self { rect, pad }
    }

    /// Screen position of a plot point: (0, 0) is the bottom left of the inset area.
    pub fn to_screen(&self, p: Point) -> Pos2 {
        let r = self.rect.shrink(self.pad);
        pos2(r.left() + p.x as f32 * r.width(), r.bottom() - p.y as f32 * r.height())
    }

    /// [`PlotArea::to_screen`] for a polyline.
    pub fn polyline(&self, points: &[Point]) -> Vec<Pos2> {
        points.iter().map(|&p| self.to_screen(p)).collect()
    }

    /// Screen x of a 0 to 1 plot x.
    pub fn x(&self, x: f64) -> f32 {
        self.to_screen(Point { x, y: 0.0 }).x
    }

    /// Screen y of a 0 to 1 plot y.
    pub fn y(&self, y: f64) -> f32 {
        self.to_screen(Point { x: 0.0, y }).y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn maps_the_unit_square_onto_the_padded_rect_with_y_up() {
        let area = PlotArea::new(Rect::from_min_size(pos2(10.0, 20.0), vec2(108.0, 58.0)), 4.0);
        assert_eq!(area.to_screen(Point { x: 0.0, y: 0.0 }), pos2(14.0, 74.0));
        assert_eq!(area.to_screen(Point { x: 1.0, y: 1.0 }), pos2(114.0, 24.0));
        assert_eq!(area.to_screen(Point { x: 0.5, y: 0.5 }), pos2(64.0, 49.0));
        assert_eq!(area.x(0.25), 39.0);
        assert_eq!(area.y(0.0), 74.0);
    }

    #[test]
    fn polyline_keeps_order() {
        let area = PlotArea::new(Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0)), 0.0);
        let pts = [Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 0.5 }];
        assert_eq!(area.polyline(&pts), vec![pos2(0.0, 10.0), pos2(10.0, 5.0)]);
    }
}
