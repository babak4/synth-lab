//! The synth panel (ports `src/ui/synth/SynthPanel.tsx`, plan R5.1, JS T2.1 and T2.2): each tab's
//! registry sections in signal-flow order, joined by connector lines, so the layout itself teaches
//! the architecture (PRD section 2): sources, mixer, filter, amp; modulation; then effects.
//!
//! Like the shell, the panel owns no state. [`tab_body`] reads the patch and returns the edits the
//! user made this frame in a [`PanelOutput`]; the app applies them to its patch store. The output
//! (scope, spectrum, meter) is pinned beside the keyboard, so no tab draws it.

mod panels;
mod section;

pub use section::{Section, SectionResponse, section_def};

use egui::{Id, Pos2, Rect, Shape, Stroke, Ui, Vec2, vec2};
use synth_core::params::{ParamId, ParamValue, PatchParams, SectionId};
use synth_core::tabs::TabId;

use crate::theme;
use panels::Controls;

/// Width of a connector between two sections (the CSS `flex: 0 0 26px`).
pub const CONNECTOR_WIDTH: f32 = 26.0;

/// Space between wrapped sections and between rows (the CSS `gap: 10px`).
const WRAP_GAP: f32 = 10.0;

/// What the panel asked for this frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelOutput {
    /// Parameter edits, in the order they were made.
    pub edits: Vec<(ParamId, ParamValue)>,
    /// A drag/edit gesture finished (for undo coalescing).
    pub gesture_ended: bool,
}

/// Extra content a section can show, e.g. plots (R5.3 fills this in the app). Default: nothing.
pub trait SectionExtras {
    /// Drawn inside `section`'s frame, below its controls. (The JS shows its plots above the
    /// controls of the filter, envelope and LFO sections.)
    fn after_controls(&mut self, _ui: &mut Ui, _section: SectionId, _params: &PatchParams) {}
}

/// No extra content.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoExtras;

impl SectionExtras for NoExtras {}

/// The line between two sections: the audio path (solid, with an arrowhead) or a modulation
/// route (dashed, no arrowhead, as in `synth.css`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    Signal,
    Modulation,
}

/// The connectors between a tab's consecutive sections (one fewer than its sections).
pub fn connectors(tab: TabId) -> &'static [Connector] {
    use Connector::{Modulation, Signal};
    match tab {
        // Oscillators -> mixer.
        TabId::Sound => &[Signal],
        // Filter envelope ~> filter -> amp envelope.
        TabId::Shape => &[Modulation, Signal],
        // Voicing ~> LFO.
        TabId::Modulation => &[Modulation],
        // Distortion -> delay -> reverb.
        TabId::Effects => &[Signal, Signal],
        TabId::Composition => &[],
    }
}

/// Section sizes from the previous frame, for wrapping and stretching (immediate mode lays out in
/// one pass, so a row cannot know its sections' sizes before drawing them).
#[derive(Debug, Clone, Default)]
struct FlowMemory {
    widths: Vec<f32>,
    heights: Vec<f32>,
}

/// Draws the tab's sections in signal-flow order with connectors. Composition tab: draw nothing
/// (the app handles it).
///
/// The sections sit in one row when they fit, stretched to the tallest; when they do not (a
/// narrow window or the help drawer open), they wrap and the connectors are hidden, because they
/// would dangle (the CSS container query below 1,230 px).
pub fn tab_body(
    ui: &mut Ui,
    tab: TabId,
    params: &PatchParams,
    extras: &mut dyn SectionExtras,
) -> PanelOutput {
    let sections = tab.sections();
    let mut controls = Controls { params, out: PanelOutput::default() };
    if sections.is_empty() {
        return controls.out;
    }
    let links = connectors(tab);
    debug_assert_eq!(links.len() + 1, sections.len(), "{tab:?}: one connector between each pair");

    let memory_id = Id::unique(("synth-flow", tab.as_str()));
    let memory: FlowMemory = ui.data(|d| d.get_temp(memory_id)).unwrap_or_default();
    let known = memory.widths.len() == sections.len();
    let one_row = known.then(|| memory.widths.iter().sum::<f32>() + links.len() as f32 * CONNECTOR_WIDTH);
    let fits = one_row.is_none_or(|w| w <= ui.available_width() + 0.5);
    let rows =
        if fits { vec![(0..sections.len()).collect()] } else { wrap(&memory.widths, ui.available_width()) };

    let mut next = FlowMemory { widths: vec![0.0; sections.len()], heights: vec![0.0; sections.len()] };
    let mut state = (&mut controls, extras);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = WRAP_GAP;
        for row in rows {
            let height = row.iter().filter_map(|&i| memory.heights.get(i)).fold(0.0_f32, |a, &b| a.max(b));
            let mut gaps = Vec::new();
            let row_rect = ui
                .horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = if fits { 0.0 } else { WRAP_GAP };
                    for (k, &i) in row.iter().enumerate() {
                        if fits && k > 0 {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(CONNECTOR_WIDTH, 0.0), egui::Sense::hover());
                            gaps.push((rect.x_range(), links[i - 1]));
                        }
                        let section = sections[i];
                        let drawn = Section::new(section).min_height(height).show(
                            ui,
                            &mut state,
                            |ui, (c, extras)| {
                                panels::section_controls(ui, section, c);
                                extras.after_controls(ui, section, c.params);
                            },
                        );
                        next.widths[i] = drawn.response.rect.width();
                        next.heights[i] = drawn.natural_height;
                    }
                })
                .response
                .rect;
            for (x, kind) in gaps {
                paint_connector(ui, Rect::from_x_y_ranges(x, row_rect.y_range()), kind);
            }
        }
    });
    let changed = next.widths != memory.widths || next.heights != memory.heights;
    ui.data_mut(|d| d.insert_temp(memory_id, next));
    if changed {
        // Lay out again with the measured sizes before the user sees the guess.
        ui.ctx().request_discard("synth panel sizes changed");
    }
    controls.out
}

/// Greedy rows of section indices that fit `width`.
fn wrap(widths: &[f32], width: f32) -> Vec<Vec<usize>> {
    let gap = WRAP_GAP;
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for (i, &w) in widths.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if used + gap + w <= width => {
                row.push(i);
                used += gap + w;
            }
            _ => {
                rows.push(vec![i]);
                used = w;
            }
        }
    }
    rows
}

/// A thin horizontal line across the middle of `rect`, with an arrowhead for the audio path.
fn paint_connector(ui: &Ui, rect: Rect, kind: Connector) {
    let colour = theme::palette(ui.ctx()).border;
    let stroke = Stroke::new(2.0, colour);
    let y = rect.center().y;
    let (start, end) = (Pos2::new(rect.left(), y), Pos2::new(rect.right(), y));
    let painter = ui.painter();
    match kind {
        Connector::Signal => {
            let tip = end + Vec2::X;
            painter.line_segment([start, tip - Vec2::X * 6.0], stroke);
            painter.add(Shape::convex_polygon(
                vec![tip, tip + vec2(-7.0, -4.0), tip + vec2(-7.0, 4.0)],
                colour,
                Stroke::NONE,
            ));
        }
        Connector::Modulation => {
            painter.extend(Shape::dashed_line(&[start, end], stroke, 4.0, 3.0));
        }
    }
}
