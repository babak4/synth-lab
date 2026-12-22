//! Visualisers and per-section plots (ports `src/ui/visualisers/`, plan R5.2 and R5.3): the
//! triggered oscilloscope, the labelled log-axis spectrum, the level meter with a clip latch, the
//! output strip that holds the three, and the envelope, filter-response and LFO plots.
//!
//! Each one is a painter-drawn area with an accessible role and name, like the JS canvases with
//! `role="img"` and an `aria-label`. The maths is in [`synth_core::viz`]; this module only scales
//! it to pixels and strokes it, in the colours of [`crate::theme::palette`].
//!
//! The JS app drives every canvas from one `requestAnimationFrame` loop (`raf-loop.ts`). Here the
//! frame loop is egui's: [`request_repaint_while_running`] asks for the next frame once for every
//! canvas, and only while there is something to animate (the app decides: audio on and something
//! sounding or still falling), so a silent app draws nothing between input events.
//! [`output_strip`] calls it, so the app need not, as the strip is pinned on every tab.

mod geometry;
mod meter;
mod output;
mod plots;
pub mod response;
mod scope;
mod spectrum;

pub use geometry::PlotArea;
pub use meter::{CLIP_LABEL, CLIPPED_LABEL, METER_LABEL, MeterResponse, meter};
pub use output::{OutputInput, OutputStripResponse, output_strip};
pub use plots::{
    EnvKind, FILTER_DB_MAX, FILTER_DB_MIN, LFO_PLOT_LABEL, envelope_plot, filter_plot, filter_plot_label,
    lfo_plot,
};
pub use scope::{SCOPE_LABEL, scope};
pub use spectrum::{SPECTRUM_LABEL, spectrum};

use egui::{Context, CornerRadius, Id, Painter, Response, Role, Sense, Ui, Vec2, WidgetInfo};

use crate::theme;

/// Height of the scope, spectrum and plots (`.viz` in `viz.css`).
pub const VIZ_HEIGHT: f32 = 72.0;

/// Longest frame step the meter is advanced by, so the first frame after a pause does not drop
/// the bar in one go (`MAX_DT` in `raf-loop.ts`).
pub const MAX_DT: f64 = 0.1;

/// Asks egui for another frame while `running`: there is something to animate. One request serves
/// every visualiser and plot; otherwise nothing is requested, and frames come only from input.
pub fn request_repaint_while_running(ctx: &Context, running: bool) {
    if running {
        ctx.request_repaint();
    }
}

/// Seconds since the last frame, at most [`MAX_DT`].
pub fn frame_dt(ctx: &Context) -> f64 {
    f64::from(ctx.input(|i| i.unstable_dt)).clamp(0.0, MAX_DT)
}

/// Allocates a canvas of `size`, gives it an accessible `role` and `label`, and fills its
/// background. Returns the response and a painter clipped to the canvas.
pub(crate) fn canvas(ui: &mut Ui, size: Vec2, role: Role, label: &str) -> (Response, Painter) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(role, true, label));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(theme::radius::MEDIUM), theme::palette(ui.ctx()).surface_2);
    (response, painter)
}

/// Runs `f` on a sample buffer of `len` kept in egui memory under `id`, so a frame does not
/// allocate a new one.
pub(crate) fn with_scratch<R>(ui: &Ui, id: Id, len: usize, f: impl FnOnce(&mut [f32]) -> R) -> R {
    let mut buf: Vec<f32> = ui.data_mut(|d| d.remove_temp(id)).unwrap_or_default();
    buf.resize(len, 0.0);
    let out = f(&mut buf);
    ui.data_mut(|d| d.insert_temp(id, buf));
    out
}

/// The canvas width to use: the JS width `preferred`, or less if less is available.
pub(crate) fn fit_width(ui: &Ui, preferred: f32) -> f32 {
    let available = ui.available_width();
    if available.is_finite() { available.clamp(40.0, preferred) } else { preferred }
}
