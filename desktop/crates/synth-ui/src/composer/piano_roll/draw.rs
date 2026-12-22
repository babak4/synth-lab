//! Painter for the piano roll (ports `src/ui/composer/piano-roll/draw.ts`, plan T5.3a). All geometry
//! comes from `synth_core::piano_roll`; this file only turns rectangles and lines into shapes. One
//! rectangle holds the corner, the bar ruler along the top, the piano column on the left and the grid.
//!
//! Only what is on screen is drawn: notes come from `NoteIndex::query` through
//! `layout_visible_notes`, grid lines and key rows from the visible range, so a track of thousands
//! of notes costs what the visible ones cost.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use synth_core::contracts::{Project, Track};
use synth_core::piano_roll::gesture::Box as SelBox;
use synth_core::piano_roll::grid::{GridLineKind, bar_label_step, grid_lines, loop_span};
use synth_core::piano_roll::keys::key_rows;
use synth_core::piano_roll::notes::{NoteIndex, layout_visible_notes, velocity_opacity};
use synth_core::piano_roll::viewport::{Size, Viewport, pitch_to_y, tick_to_x, visible_range};
use synth_core::transport::song_end_tick;

use crate::theme::Palette;

/// Width of the piano column.
pub const KEY_WIDTH: f32 = 56.0;
/// Height of the bar ruler.
pub const RULER_HEIGHT: f32 = 24.0;

const WHITE_KEY: Color32 = Color32::from_rgb(0xf6, 0xf3, 0xec);
const BLACK_KEY: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2e);

/// What a frame drew, for tests and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameStats {
    pub notes: usize,
    pub selected_notes: usize,
    pub ghost_notes: usize,
    pub grid_lines: usize,
    /// Playhead x in grid-area pixels, when it is on screen.
    pub playhead_x: Option<f32>,
    /// Loop shading in grid-area pixels (may extend past the view), and whether the loop is on.
    pub loop_x: (f32, f32),
    pub loop_enabled: bool,
}

/// The note grid's size for a widget of `width` × `height` (right of the keys, below the ruler).
pub fn grid_size(width: f32, height: f32) -> Size {
    Size::new(f64::from((width - KEY_WIDTH).max(0.0)), f64::from((height - RULER_HEIGHT).max(0.0)))
}

/// Everything one frame draws.
pub(crate) struct Scene<'a> {
    pub project: &'a Project,
    pub track: &'a Track,
    /// The shown track's notes (the drag preview's while one runs).
    pub notes: &'a NoteIndex,
    /// The other tracks' colours and notes, drawn faintly when `ghost` is on.
    pub others: &'a [(Color32, NoteIndex)],
    pub ghost: bool,
    pub viewport: Viewport,
    pub content_ticks: f64,
    pub playhead_tick: Option<f64>,
    pub is_selected: &'a dyn Fn(&str) -> bool,
    pub sel_box: Option<SelBox>,
    /// Keyboard cursor: tick, pitch and the length Enter would add.
    pub cursor: Option<(u64, u8, u64)>,
}

/// A CSS `#rrggbb` colour; grey when unreadable.
pub fn css_colour(s: &str) -> Color32 {
    let hex = s.trim().trim_start_matches('#');
    let channel = |i: usize| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    match (hex.len(), channel(0), channel(2), channel(4)) {
        (6, Some(r), Some(g), Some(b)) => Color32::from_rgb(r, g, b),
        _ => Color32::GRAY,
    }
}

fn alpha(c: Color32, a: f64) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0) as f32)
}

/// Whether a note `w` by `h` is big enough for an edge: on a smaller one the two sides of the edge
/// would cover the fill, which shows the track's colour and the velocity.
fn edged(w: f64, h: f64) -> bool {
    const MIN_EDGED: f64 = 4.0;
    w >= MIN_EDGED && h >= MIN_EDGED
}

/// The edge of a note. A track colour (and a soft note's faint fill) need not stand out from the
/// grid, so the edge is what does, at 3:1 or better; a selected note's is twice as wide.
fn note_outline(p: &Palette, selected: bool) -> Stroke {
    if selected { Stroke::new(2.0, p.text) } else { Stroke::new(1.0, p.text_muted) }
}

/// Paints the whole piano roll into `rect`.
#[allow(clippy::too_many_lines)]
pub(crate) fn paint(painter: &Painter, rect: Rect, p: &Palette, scene: &Scene<'_>) -> FrameStats {
    let mut stats = FrameStats::default();
    let grid = grid_size(rect.width(), rect.height());
    let vp = scene.viewport;
    let sig = scene.project.time_signature;
    let range = visible_range(&vp, grid);
    let origin = rect.min + vec2(KEY_WIDTH, RULER_HEIGHT);
    let gw = grid.width as f32;
    let gh = grid.height as f32;
    let grid_rect = Rect::from_min_size(origin, vec2(gw, gh));
    let at = |x: f64, y: f64| origin + vec2(x as f32, y as f32);
    let x_of = |tick: f64| tick_to_x(&vp, tick) as f32;
    let font = FontId::proportional(11.0);

    painter.rect_filled(rect, 0.0, p.bg);

    // ---- note grid ------------------------------------------------------------------------
    let gp = painter.with_clip_rect(grid_rect.intersect(painter.clip_rect()));
    let rows = key_rows(&vp, grid);
    for row in &rows {
        if row.black {
            gp.rect_filled(
                Rect::from_min_size(at(0.0, row.y), vec2(gw, row.h as f32)),
                0.0,
                alpha(Color32::BLACK, 0.14),
            );
        }
        let line_alpha = if row.pitch % 12 == 0 { 0.7 } else { 0.22 };
        let y = (row.y + row.h).round() as f32 - 1.0;
        gp.rect_filled(
            Rect::from_min_size(origin + vec2(0.0, y), vec2(gw, 1.0)),
            0.0,
            alpha(p.border, line_alpha),
        );
    }

    // Past the end of the song.
    let end_x = x_of(song_end_tick(scene.project.length_bars, sig).0 as f64);
    if end_x < gw {
        let x0 = end_x.max(0.0);
        gp.rect_filled(
            Rect::from_min_max(origin + vec2(x0, 0.0), origin + vec2(gw, gh)),
            0.0,
            alpha(Color32::BLACK, 0.22),
        );
    }

    // Loop region.
    let lp = scene.project.loop_region;
    let span = loop_span(&lp, sig);
    let (lx0, lx1) = (x_of(span.start_tick as f64), x_of(span.end_tick as f64));
    stats.loop_x = (lx0, lx1);
    stats.loop_enabled = lp.enabled;
    if lx1 > 0.0 && lx0 < gw {
        let r = Rect::from_min_max(origin + vec2(lx0.max(0.0), 0.0), origin + vec2(lx1.min(gw), gh));
        gp.rect_filled(r, 0.0, alpha(p.accent_soft, if lp.enabled { 0.5 } else { 0.18 }));
    }

    // Bar, beat and sub-beat lines.
    let lines = grid_lines(sig, range.tick_from, range.tick_to, vp.px_per_tick);
    stats.grid_lines = lines.len();
    for l in &lines {
        let x = x_of(l.tick as f64).round() + 0.5;
        let (c, a) = match l.kind {
            GridLineKind::Bar => (p.text_muted, 0.9),
            GridLineKind::Beat => (p.border, 0.55),
            GridLineKind::Sub => (p.border, 0.22),
        };
        gp.line_segment([origin + vec2(x, 0.0), origin + vec2(x, gh)], Stroke::new(1.0, alpha(c, a)));
    }

    // Ghost notes: other tracks, faint and flat.
    if scene.ghost {
        for (colour, index) in scene.others {
            let fill = alpha(*colour, 0.25);
            for r in layout_visible_notes(index, &vp, grid) {
                gp.rect_filled(Rect::from_min_size(at(r.x, r.y), vec2(r.w as f32, r.h as f32)), 0.0, fill);
                stats.ghost_notes += 1;
            }
        }
    }

    // This track's notes: harder notes more opaque; selected ones lit and outlined.
    let colour = css_colour(&scene.track.colour);
    for r in layout_visible_notes(scene.notes, &vp, grid) {
        stats.notes += 1;
        let nr = Rect::from_min_size(at(r.x, r.y), vec2(r.w as f32, r.h as f32));
        gp.rect_filled(nr, 0.0, alpha(colour, velocity_opacity(r.velocity)));
        if (scene.is_selected)(&r.id) {
            stats.selected_notes += 1;
            gp.rect_filled(nr, 0.0, alpha(Color32::WHITE, 0.35));
            gp.rect_stroke(nr.shrink(1.0), 0.0, note_outline(p, true), StrokeKind::Inside);
        } else if edged(r.w, r.h) {
            gp.rect_stroke(nr, 0.0, note_outline(p, false), StrokeKind::Inside);
        }
        if r.w >= 14.0 && r.h >= 6.0 {
            let handle =
                Rect::from_min_size(nr.min + vec2(nr.width() - 3.0, 2.0), vec2(2.0, nr.height() - 4.0));
            gp.rect_filled(handle, 0.0, alpha(Color32::BLACK, 0.35));
        }
    }

    // Selection box.
    if let Some(b) = scene.sel_box {
        let r = Rect::from_two_pos(
            at(tick_to_x(&vp, b.tick0), pitch_to_y(&vp, b.pitch1 - 1.0)),
            at(tick_to_x(&vp, b.tick1), pitch_to_y(&vp, b.pitch0 - 1.0)),
        );
        gp.rect_filled(r, 0.0, alpha(p.accent_soft, 0.4));
        gp.add(Shape::dashed_line(
            &[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
            Stroke::new(1.0, p.accent),
            4.0,
            3.0,
        ));
    }

    // Keyboard cursor.
    if let Some((tick, pitch, length)) = scene.cursor {
        let cx = tick_to_x(&vp, tick as f64);
        let cw = (length as f64 * vp.px_per_tick).max(6.0);
        let cy = pitch_to_y(&vp, f64::from(pitch));
        let r = Rect::from_min_size(
            at(cx + 1.0, cy + 1.0),
            vec2((cw - 2.0) as f32, (vp.row_height - 2.0) as f32),
        );
        gp.rect_filled(r, 0.0, alpha(p.text, 0.18));
        gp.add(Shape::dashed_line(
            &[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
            Stroke::new(2.0, p.text),
            5.0,
            3.0,
        ));
    }

    // Playhead.
    if let Some(tick) = scene.playhead_tick {
        let x = x_of(tick).round();
        if (0.0..=gw).contains(&x) {
            stats.playhead_x = Some(x);
            gp.line_segment([origin + vec2(x, 0.0), origin + vec2(x, gh)], Stroke::new(2.0, p.text));
        }
    }

    // Scroll indicators: thin bars at the right and bottom edges, only where there is more to see.
    let thumb = alpha(p.text_muted, 0.55);
    let content_h = 128.0 * vp.row_height as f32;
    if content_h > gh + 1.0 {
        let th = (gh / content_h * gh).max(16.0);
        let ty = vp.scroll_y as f32 / (content_h - gh) * (gh - th);
        gp.rect_filled(Rect::from_min_size(origin + vec2(gw - 4.0, ty), vec2(3.0, th)), 0.0, thumb);
    }
    let content_w = (scene.content_ticks * vp.px_per_tick) as f32;
    if content_w > gw + 1.0 {
        let tw = (gw / content_w * gw).max(16.0);
        let tx = (vp.scroll_tick * vp.px_per_tick) as f32 / (content_w - gw) * (gw - tw);
        gp.rect_filled(Rect::from_min_size(origin + vec2(tx.max(0.0), gh - 4.0), vec2(tw, 3.0)), 0.0, thumb);
    }

    // ---- ruler ----------------------------------------------------------------------------
    let ruler_origin = rect.min + vec2(KEY_WIDTH, 0.0);
    let rp = painter.with_clip_rect(
        Rect::from_min_size(ruler_origin, vec2(gw, RULER_HEIGHT)).intersect(painter.clip_rect()),
    );
    if lp.enabled && lx1 > 0.0 && lx0 < gw {
        let r = Rect::from_min_max(
            ruler_origin + vec2(lx0.max(0.0), RULER_HEIGHT - 5.0),
            ruler_origin + vec2(lx1.min(gw), RULER_HEIGHT - 1.0),
        );
        rp.rect_filled(r, 0.0, p.accent);
    }
    let step = bar_label_step(sig, vp.px_per_tick).max(1);
    for l in &lines {
        if l.kind == GridLineKind::Sub {
            continue;
        }
        let x = x_of(l.tick as f64).round() + 0.5;
        let top = if l.kind == GridLineKind::Bar { 4.0 } else { RULER_HEIGHT - 12.0 };
        rp.line_segment(
            [ruler_origin + vec2(x, top), ruler_origin + vec2(x, RULER_HEIGHT - 6.0)],
            Stroke::new(1.0, p.text_muted),
        );
        if l.kind == GridLineKind::Bar && l.bar % u64::from(step) == 0 {
            rp.text(
                ruler_origin + vec2(x + 4.0, 9.0),
                Align2::LEFT_CENTER,
                (l.bar + 1).to_string(),
                font.clone(),
                p.text,
            );
        }
    }
    if let Some(tick) = scene.playhead_tick {
        let x = x_of(tick);
        if x >= -6.0 && x <= gw + 6.0 {
            let pts: Vec<Pos2> = vec![
                ruler_origin + vec2(x - 5.0, RULER_HEIGHT - 9.0),
                ruler_origin + vec2(x + 5.0, RULER_HEIGHT - 9.0),
                ruler_origin + vec2(x, RULER_HEIGHT - 2.0),
            ];
            rp.add(Shape::convex_polygon(pts, p.text, Stroke::NONE));
        }
    }

    // ---- piano column ---------------------------------------------------------------------
    let key_origin = rect.min + vec2(0.0, RULER_HEIGHT);
    let kp = painter
        .with_clip_rect(Rect::from_min_size(key_origin, vec2(KEY_WIDTH, gh)).intersect(painter.clip_rect()));
    for row in &rows {
        let y = row.y as f32;
        let h = row.h as f32;
        kp.rect_filled(Rect::from_min_size(key_origin + vec2(0.0, y), vec2(KEY_WIDTH, h)), 0.0, WHITE_KEY);
        kp.rect_filled(
            Rect::from_min_size(key_origin + vec2(0.0, (y + h).round() - 1.0), vec2(KEY_WIDTH, 1.0)),
            0.0,
            alpha(Color32::BLACK, 0.25),
        );
        if row.black {
            kp.rect_filled(
                Rect::from_min_size(key_origin + vec2(0.0, y), vec2(KEY_WIDTH * 0.62, (h - 1.0).max(0.0))),
                0.0,
                BLACK_KEY,
            );
        }
        if let Some(label) = &row.label {
            let c = if row.black { WHITE_KEY } else { BLACK_KEY };
            kp.text(
                key_origin + vec2(KEY_WIDTH - 5.0, y + h / 2.0),
                Align2::RIGHT_CENTER,
                label,
                font.clone(),
                c,
            );
        }
    }

    // ---- corner and frame -----------------------------------------------------------------
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(KEY_WIDTH, RULER_HEIGHT)), 0.0, p.bg);
    let name: String = scene.track.name.chars().take(7).collect();
    painter.text(rect.min + vec2(6.0, RULER_HEIGHT / 2.0), Align2::LEFT_CENTER, name, font, p.text_muted);
    let frame = Stroke::new(1.0, p.text_muted);
    painter.line_segment([pos2(origin.x - 0.5, rect.top()), pos2(origin.x - 0.5, rect.bottom())], frame);
    painter.line_segment([pos2(rect.left(), origin.y - 0.5), pos2(rect.right(), origin.y - 0.5)], frame);
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DARK, LIGHT, contrast};

    /// What `c`, possibly translucent, looks like over the opaque `bg`.
    fn over(c: Color32, bg: Color32) -> Color32 {
        let under = |top: u8, bottom: u8| {
            top.saturating_add((f32::from(bottom) * (1.0 - f32::from(c.a()) / 255.0)).round() as u8)
        };
        Color32::from_rgb(under(c.r(), bg.r()), under(c.g(), bg.g()), under(c.b(), bg.b()))
    }

    #[test]
    fn note_edges_stand_out_from_every_grid_background() {
        for (name, p) in [("light", LIGHT), ("dark", DARK)] {
            let black_row = over(alpha(Color32::BLACK, 0.14), p.bg);
            let backgrounds = [
                ("white row", p.bg),
                ("black row", black_row),
                ("past the end", over(alpha(Color32::BLACK, 0.22), p.bg)),
                ("black row past the end", over(alpha(Color32::BLACK, 0.22), black_row)),
                ("loop", over(alpha(p.accent_soft, 0.5), p.bg)),
                ("black row in the loop", over(alpha(p.accent_soft, 0.5), black_row)),
            ];
            for (state, edge) in [("note", note_outline(&p, false)), ("selected", note_outline(&p, true))] {
                for (ground, bg) in backgrounds {
                    let ratio = contrast(edge.color, bg);
                    assert!(ratio >= 3.0, "{name} {state} on {ground}: {ratio:.2}");
                }
            }
        }
    }

    #[test]
    fn a_tiny_note_has_no_edge_over_its_fill() {
        assert!(!edged(3.9, 10.0));
        assert!(!edged(10.0, 3.9));
        for (w, h) in [(4.0, 4.0), (24.0, 8.0)] {
            assert!(edged(w, h));
            let both_sides = 2.0 * f64::from(note_outline(&LIGHT, false).width);
            assert!(w > both_sides && h > both_sides);
        }
    }

    #[test]
    fn a_selected_note_has_a_wider_edge() {
        assert!(note_outline(&LIGHT, true).width >= 2.0 * note_outline(&LIGHT, false).width);
    }

    #[test]
    fn reads_css_hex_colours() {
        assert_eq!(css_colour("#e4572e"), Color32::from_rgb(0xe4, 0x57, 0x2e));
        assert_eq!(css_colour("nope"), Color32::GRAY);
    }

    #[test]
    fn grid_size_leaves_room_for_the_keys_and_ruler() {
        assert_eq!(grid_size(856.0, 424.0), Size::new(800.0, 400.0));
        assert_eq!(grid_size(10.0, 10.0), Size::new(0.0, 0.0));
    }
}
