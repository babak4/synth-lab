//! Output level meter with peak hold and a latched clip indicator (ports
//! `src/ui/visualisers/Meter.tsx`). The ballistics are [`MeterState`]; its state lives in egui
//! memory, keyed by the meter's place in the layout.

use egui::{
    Align2, CornerRadius, FontFamily, FontId, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use synth_core::contracts::engine::MeterReading;
use synth_core::viz::meter::{METER_FLOOR_DB, MeterState, meter_fraction};

use crate::theme::{self, space};

/// Accessible name of the bar.
pub const METER_LABEL: &str = "Output level";
/// Accessible name of the clip indicator while nothing has clipped.
pub const CLIP_LABEL: &str = "Clip indicator";
/// Accessible name of the clip indicator once the output has clipped.
pub const CLIPPED_LABEL: &str = "Output clipped. Click to reset";
/// Size of the bar (`.viz.meter`).
const BAR_SIZE: egui::Vec2 = vec2(22.0, 56.0);
const LED_SIZE: egui::Vec2 = vec2(30.0, 14.0);
/// Above this the bar turns to the danger colour.
const HOT_DB: f64 = -3.0;

/// What the user did with the meter this frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeterResponse {
    /// The clip indicator was clicked: call `AudioHost::reset_clip`.
    pub reset_clip: bool,
    /// The displayed level in dBFS after this frame.
    pub level_db: f64,
}

/// Draws the clip indicator above the level bar and advances the ballistics by `dt` seconds with
/// `reading.peak`. The indicator lights while `reading.clipped`; clicking it asks for a reset.
pub fn meter(ui: &mut Ui, reading: MeterReading, dt: f64) -> MeterResponse {
    let id = ui.make_persistent_id("output-meter");
    let state = ui.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<MeterState>(id);
        *s = s.step(f64::from(reading.peak), dt);
        *s
    });
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = space::XS;
        let reset_clip = clip_led(ui, reading.clipped).clicked();
        bar(ui, &state);
        MeterResponse { reset_clip, level_db: state.level_db }
    })
    .inner
}

fn clip_led(ui: &mut Ui, clipped: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(LED_SIZE, Sense::click());
    let label = if clipped { CLIPPED_LABEL } else { CLIP_LABEL };
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui.ctx());
        let (fill, stroke, text) = if clipped {
            (p.danger, p.danger, p.accent_contrast)
        } else {
            (p.surface, p.border, p.text_muted)
        };
        let corner = CornerRadius::same(theme::radius::SMALL);
        ui.painter().rect(rect, corner, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        let font = FontId::new(9.0, FontFamily::Proportional);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "CLIP", font, text);
        if response.has_focus() {
            let ring = Stroke::new(theme::FOCUS_RING_WIDTH, p.focus);
            ui.painter().rect_stroke(rect.expand(2.0), corner, ring, StrokeKind::Outside);
        }
    }
    response
}

fn bar(ui: &mut Ui, state: &MeterState) {
    let (rect, response) = ui.allocate_exact_size(BAR_SIZE, Sense::hover());
    let level = state.level_db.round();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Meter, true, METER_LABEL);
        info.value = Some(level);
        info.current_text_value = Some(format!("{level} dB"));
        info
    });
    ui.ctx().accesskit_node_builder(response.id, |b| {
        b.set_min_numeric_value(METER_FLOOR_DB);
        b.set_max_numeric_value(0.0);
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = theme::palette(ui.ctx());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(theme::radius::MEDIUM), p.surface_2);
    let (level_rect, hold_rect) = bar_rects(rect, state);
    painter.rect_filled(
        level_rect,
        CornerRadius::ZERO,
        if state.level_db > HOT_DB { p.danger } else { p.accent },
    );
    painter.rect_filled(hold_rect, CornerRadius::ZERO, p.text);
}

/// The filled level and the 2 px peak-hold marker inside the bar.
fn bar_rects(rect: Rect, state: &MeterState) -> (Rect, Rect) {
    let h = rect.height();
    let level = meter_fraction(state.level_db) as f32 * h;
    let hold = (rect.bottom() - meter_fraction(state.hold_db) as f32 * h).min(rect.bottom() - 2.0);
    (
        Rect::from_min_max(pos2(rect.left(), rect.bottom() - level), rect.max),
        Rect::from_min_max(pos2(rect.left(), hold), pos2(rect.right(), hold + 2.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_fills_to_the_level_and_holds_the_peak_above_it() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), BAR_SIZE);
        let state = MeterState { level_db: -30.0, hold_db: -6.0, hold_age: 0.0 };
        let (level, hold) = bar_rects(rect, &state);
        assert_eq!(level, Rect::from_min_max(pos2(0.0, 28.0), pos2(22.0, 56.0)));
        assert!((hold.top() - 5.6).abs() < 1e-4);
        assert!((hold.height() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn hold_marker_stays_inside_at_the_floor() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), BAR_SIZE);
        let (level, hold) = bar_rects(rect, &MeterState::default());
        assert_eq!(level.height(), 0.0);
        assert_eq!(hold.bottom(), 56.0);
    }
}
