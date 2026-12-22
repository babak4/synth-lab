//! Track headers and the arrangement overview (plan R7.1; ports `src/ui/composer/tracks/TrackList.tsx`,
//! `TrackRow.tsx`, `TrackFader.tsx`, `TrackOverview.tsx` and the maths in `src/core/arrangement.ts`).
//!
//! [`track_list`] draws the list and returns what the user asked for as [`TrackAction`]s, each named
//! after the one `ProjectStore` call it maps onto. It never changes the project itself.
//!
//! Widgets are keyed by track id, so a moved row keeps keyboard focus on the button just used.

use egui::{
    Button, Color32, CornerRadius, Id, Key, Rect, RichText, Role, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, Vec2, WidgetInfo, pos2,
};
use synth_core::contracts::{MAX_TRACKS, Note, Project, Track};

use synth_state::ProjectStore;

use crate::kit;
use crate::theme;

#[cfg(test)]
mod tests;

/// Track fader range (the project contract: -60 dB is silence, +6 dB the ceiling).
pub const VOLUME_MIN_DB: f64 = -60.0;
pub const VOLUME_MAX_DB: f64 = 6.0;
pub const VOLUME_DEFAULT_DB: f64 = 0.0;
/// Longest track name (as `ProjectStore::rename_track` keeps).
pub const NAME_MAX_CHARS: usize = 40;

/// Smallest pitch span a lane is scaled to, so a single note is not stretched over the whole lane.
pub const MIN_PITCH_SPAN: u8 = 12;
/// Narrowest a mini note is drawn, as a fraction of the lane, so very short notes stay visible.
pub const MIN_MINI_WIDTH: f64 = 0.002;

pub const ADD_DISABLED_REASON: &str = "A project holds at most 8 tracks. Delete a track to add another.";

/// What the user asked of the track list. Each maps onto one `ProjectStore` call of the same name.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackAction {
    /// `ProjectStore::add_track()`.
    AddTrack,
    /// `select_track(id)`.
    SelectTrack(String),
    /// `rename_track(id, name)`; the name is trimmed and not empty.
    RenameTrack { id: String, name: String },
    /// `set_track_volume(id, db)`.
    SetTrackVolume { id: String, db: f64 },
    /// `set_track_mute(id, mute)`.
    SetTrackMute { id: String, mute: bool },
    /// `set_track_solo(id, solo)`.
    SetTrackSolo { id: String, solo: bool },
    /// `move_track(id, to_index)`.
    MoveTrack { id: String, to_index: isize },
    /// `duplicate_track(id)`.
    DuplicateTrack(String),
    /// `remove_track(id)`.
    RemoveTrack(String),
}

impl TrackAction {
    /// Applies the action to the project store (the one call it is named after).
    pub fn apply(self, store: &mut ProjectStore) {
        match self {
            TrackAction::AddTrack => store.add_track(),
            TrackAction::SelectTrack(id) => store.select_track(&id),
            TrackAction::RenameTrack { id, name } => store.rename_track(&id, &name),
            TrackAction::SetTrackVolume { id, db } => store.set_track_volume(&id, db),
            TrackAction::SetTrackMute { id, mute } => store.set_track_mute(&id, mute),
            TrackAction::SetTrackSolo { id, solo } => store.set_track_solo(&id, solo),
            TrackAction::MoveTrack { id, to_index } => store.move_track(&id, to_index),
            TrackAction::DuplicateTrack(id) => store.duplicate_track(&id),
            TrackAction::RemoveTrack(id) => store.remove_track(&id),
        }
    }
}

// ─── arrangement maths ───────────────────────────────────────────────────────────────────────

/// A note in a lane, as fractions of the lane: x and width along the project, y from the top, height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MiniNote {
    pub x: f64,
    pub w: f64,
    pub y: f64,
    pub h: f64,
}

/// Lay a track's notes out in a lane covering `total_ticks`. Notes beyond the project end are left
/// out; pitch is scaled to the track's own range (higher notes nearer the top).
pub fn layout_mini_notes(notes: &[Note], total_ticks: u64) -> Vec<MiniNote> {
    if notes.is_empty() || total_ticks == 0 {
        return Vec::new();
    }
    let lo = notes.iter().map(|n| n.pitch).min().unwrap_or(0);
    let hi = notes.iter().map(|n| n.pitch).max().unwrap_or(0);
    let range = f64::from(hi - lo) + 1.0;
    let span = f64::from(MIN_PITCH_SPAN).max(range);
    // Centre the range in the lane when it is narrower than the minimum span.
    let base = f64::from(lo) - (span - range) / 2.0;
    let total = total_ticks as f64;
    notes
        .iter()
        .filter(|n| n.start.0 < total_ticks)
        .map(|n| {
            let end = total_ticks.min(n.start.0 + n.duration.0);
            let x = n.start.0 as f64 / total;
            let w = (1.0 - x).min(MIN_MINI_WIDTH.max((end - n.start.0) as f64 / total));
            MiniNote { x, w, y: 1.0 - (f64::from(n.pitch) - base + 1.0) / span, h: 1.0 / span }
        })
        .collect()
}

/// Fractions (0 to 1) of the lane at which bar lines fall, excluding the start.
pub fn bar_lines(length_bars: u32) -> Vec<f64> {
    (1..length_bars).map(|i| f64::from(i) / f64::from(length_bars)).collect()
}

/// Index a track moves to when nudged one place up (-1) or down (+1), or `None` at the ends.
pub fn nudge_index(index: usize, direction: isize, count: usize) -> Option<isize> {
    let to = index.cast_signed() + direction;
    (index < count && to >= 0 && to.cast_unsigned() < count).then_some(to)
}

pub fn can_add_track(count: usize) -> bool {
    count < MAX_TRACKS
}

/// `#rrggbb` to a colour; anything else falls back to `fallback`.
pub fn parse_colour(css: &str, fallback: Color32) -> Color32 {
    Color32::from_hex(css).unwrap_or(fallback)
}

fn count_notes(n: usize) -> String {
    format!("{n} {}", if n == 1 { "note" } else { "notes" })
}

// ─── shared text field ───────────────────────────────────────────────────────────────────────

/// A one-line field that shows `current` and returns the typed text on Enter or when focus leaves,
/// and reverts on Escape (the `NameField` of `TrackRow.tsx`). The draft lives in egui memory.
pub(crate) fn commit_field(
    ui: &mut Ui,
    id: Id,
    current: &str,
    label: &str,
    width: f32,
    max: usize,
) -> Option<String> {
    let draft_id = id.with("draft");
    let mut text: String = ui.data(|d| d.get_temp(draft_id)).unwrap_or_else(|| current.to_owned());
    let response = ui
        .add(TextEdit::singleline(&mut text).id(id).desired_width(width).char_limit(max))
        .accessible_name(label);
    let mut out = None;
    if response.lost_focus() {
        if !ui.input(|i| i.key_pressed(Key::Escape)) {
            out = Some(text);
        }
        ui.data_mut(|d| d.remove::<String>(draft_id));
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft_id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(draft_id));
    }
    out
}

/// A button that reports a pressed state (`aria-pressed`).
pub(crate) fn toggle_button(
    ui: &mut Ui,
    text: impl Into<egui::WidgetText>,
    on: bool,
    label: &str,
    tip: &str,
) -> bool {
    let response = ui.add(Button::new(text).selected(on)).on_hover_text(tip);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, label));
    response.clicked()
}

/// Icons drawn as shapes (the bundled fonts have no arrows or media symbols).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Icon {
    Up,
    Down,
    Duplicate,
    Delete,
    Home,
    Play,
    Stop,
    Loop,
    Metronome,
}

/// An icon-only button. `pressed` makes it a toggle that reports its state.
pub(crate) fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    enabled: bool,
    pressed: Option<bool>,
    label: &str,
    tip: &str,
) -> bool {
    let button = Button::new("").min_size(Vec2::new(24.0, 22.0)).selected(pressed.unwrap_or(false));
    let response = ui.add_enabled(enabled, button).on_hover_text(tip).on_disabled_hover_text(tip);
    response.widget_info(|| match pressed {
        Some(on) => WidgetInfo::selected(Role::Button, enabled, on, label),
        None => WidgetInfo::labeled(Role::Button, enabled, label),
    });
    if ui.is_rect_visible(response.rect) {
        let colour = ui.style().interact_selectable(&response, pressed.unwrap_or(false)).fg_stroke.color;
        let colour = if enabled { colour } else { colour.gamma_multiply(0.4) };
        paint_icon(ui.painter(), icon, response.rect.center(), colour);
    }
    response.clicked()
}

fn paint_icon(painter: &egui::Painter, icon: Icon, c: egui::Pos2, colour: Color32) {
    use egui::Shape;
    let s = 5.0;
    let stroke = Stroke::new(1.6, colour);
    let tri = |pts: Vec<egui::Pos2>| Shape::convex_polygon(pts, colour, Stroke::NONE);
    match icon {
        Icon::Up => {
            painter.add(tri(vec![
                c + Vec2::new(0.0, -s),
                c + Vec2::new(s, s * 0.6),
                c + Vec2::new(-s, s * 0.6),
            ]));
        }
        Icon::Down => {
            painter.add(tri(vec![
                c + Vec2::new(-s, -s * 0.6),
                c + Vec2::new(s, -s * 0.6),
                c + Vec2::new(0.0, s),
            ]));
        }
        Icon::Duplicate => {
            painter.rect_stroke(
                Rect::from_center_size(c + Vec2::splat(-1.5), Vec2::splat(7.0)),
                1,
                stroke,
                StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_center_size(c + Vec2::splat(1.5), Vec2::splat(7.0)),
                1,
                stroke,
                StrokeKind::Middle,
            );
        }
        Icon::Delete => {
            painter.line_segment([c + Vec2::new(-s, -s), c + Vec2::new(s, s)], stroke);
            painter.line_segment([c + Vec2::new(-s, s), c + Vec2::new(s, -s)], stroke);
        }
        Icon::Home => {
            painter.rect_filled(
                Rect::from_min_size(c + Vec2::new(-s, -s), Vec2::new(2.0, 2.0 * s)),
                0,
                colour,
            );
            painter.add(tri(vec![c + Vec2::new(s, -s), c + Vec2::new(s, s), c + Vec2::new(-s + 3.0, 0.0)]));
        }
        Icon::Play => {
            painter.add(tri(vec![
                c + Vec2::new(-s * 0.8, -s),
                c + Vec2::new(s, 0.0),
                c + Vec2::new(-s * 0.8, s),
            ]));
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_center_size(c, Vec2::splat(2.0 * s)), 1, colour);
        }
        Icon::Loop => {
            painter.circle_stroke(c, s, stroke);
            painter.add(tri(vec![
                c + Vec2::new(s - 3.0, -s - 3.0),
                c + Vec2::new(s + 3.0, -s),
                c + Vec2::new(s - 3.0, -s + 3.0),
            ]));
        }
        Icon::Metronome => {
            painter.add(Shape::convex_polygon(
                vec![
                    c + Vec2::new(-2.0, -s),
                    c + Vec2::new(2.0, -s),
                    c + Vec2::new(s, s),
                    c + Vec2::new(-s, s),
                ],
                Color32::TRANSPARENT,
                stroke,
            ));
            painter.line_segment([c + Vec2::new(0.0, s * 0.6), c + Vec2::new(s * 0.7, -s)], stroke);
        }
    }
}

// ─── widgets ─────────────────────────────────────────────────────────────────────────────────

/// The whole track list: header with the count and Add track, then one row per track.
pub fn track_list(ui: &mut Ui, project: &Project, selected: &str) -> Vec<TrackAction> {
    let mut actions = Vec::new();
    let count = project.tracks.len();
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.heading("Tracks");
        ui.label(RichText::new(format!("{count} of {MAX_TRACKS}")).color(p.text_muted));
        let addable = can_add_track(count);
        let response = ui.add_enabled(addable, Button::new("Add track"));
        let response = if addable { response } else { response.on_disabled_hover_text(ADD_DISABLED_REASON) };
        response.widget_info(|| WidgetInfo::labeled(Role::Button, addable, "Add track"));
        if response.clicked() {
            actions.push(TrackAction::AddTrack);
        }
        if !addable {
            ui.label(RichText::new(ADD_DISABLED_REASON).small().color(p.text_muted));
        }
    });
    for (index, track) in project.tracks.iter().enumerate() {
        // Each row is a named group, so a screen reader can tell the rows' controls apart even
        // when two tracks share a name.
        let row = UiBuilder::new()
            .id_salt(("synth-ui::track", &track.id))
            .accessibility_role(Role::Group)
            .accessibility_label(format!("Track row {}: {}", index + 1, track.name));
        ui.scope_builder(row, |ui| {
            track_row(ui, project, track, index, track.id == selected, &mut actions);
        });
    }
    actions
}

fn track_row(
    ui: &mut Ui,
    project: &Project,
    track: &Track,
    index: usize,
    selected: bool,
    actions: &mut Vec<TrackAction>,
) {
    let p = theme::palette(ui.ctx());
    let count = project.tracks.len();
    let colour = parse_colour(&track.colour, p.accent);
    let (id, name) = (&track.id, track.name.as_str());
    let frame = egui::Frame::new()
        .inner_margin(theme::space::XS)
        .corner_radius(CornerRadius::same(theme::radius::SMALL))
        .fill(if selected { p.accent_soft } else { Color32::TRANSPARENT })
        .stroke(Stroke::new(1.0, if selected { colour } else { p.border.gamma_multiply(0.3) }));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            // Select (the colour swatch).
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
            ui.painter().rect_filled(rect.shrink(3.0), CornerRadius::same(3), colour);
            if selected {
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(4),
                    Stroke::new(2.0, p.text),
                    StrokeKind::Inside,
                );
            }
            kit::paint_focus(ui, &response, rect, theme::radius::SMALL);
            let label = format!("Select {name}");
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &label));
            if response.on_hover_text(format!("{name}, track {} of {count}", index + 1)).clicked() {
                actions.push(TrackAction::SelectTrack(id.clone()));
            }

            // Name.
            if let Some(typed) = commit_field(
                ui,
                ui.scope_id().with("name"),
                name,
                &format!("Name of {name}"),
                110.0,
                NAME_MAX_CHARS,
            ) {
                let trimmed = typed.trim();
                if !trimmed.is_empty() && trimmed != name {
                    actions.push(TrackAction::RenameTrack { id: id.clone(), name: trimmed.to_owned() });
                }
            }

            // Fader and its typed value.
            fader(ui, track, actions);

            if toggle_button(ui, "M", track.mute, &format!("Mute {name}"), "Mute") {
                actions.push(TrackAction::SetTrackMute { id: id.clone(), mute: !track.mute });
            }
            if toggle_button(ui, "S", track.solo, &format!("Solo {name}"), "Solo") {
                actions.push(TrackAction::SetTrackSolo { id: id.clone(), solo: !track.solo });
            }
            for (icon, dir, word) in [(Icon::Up, -1, "up"), (Icon::Down, 1, "down")] {
                let to = nudge_index(index, dir, count);
                let label = format!("Move {name} {word}");
                if icon_button(ui, icon, to.is_some(), None, &label, &format!("Move {word}"))
                    && let Some(to_index) = to
                {
                    actions.push(TrackAction::MoveTrack { id: id.clone(), to_index });
                }
            }
            let full = count >= MAX_TRACKS;
            let tip = if full { format!("At the {MAX_TRACKS}-track limit") } else { "Duplicate".to_owned() };
            if icon_button(ui, Icon::Duplicate, !full, None, &format!("Duplicate {name}"), &tip) {
                actions.push(TrackAction::DuplicateTrack(id.clone()));
            }
            let last = count <= 1;
            let tip = if last { "A project needs at least one track" } else { "Delete" };
            if icon_button(ui, Icon::Delete, !last, None, &format!("Delete {name}"), tip) {
                actions.push(TrackAction::RemoveTrack(id.clone()));
            }

            if overview(ui, project, track, selected, colour) {
                actions.push(TrackAction::SelectTrack(id.clone()));
            }
        });
    });
}

fn fader(ui: &mut Ui, track: &Track, actions: &mut Vec<TrackAction>) {
    let label = format!("Volume, {}", track.name);
    let mut db = track.volume_db.clamp(VOLUME_MIN_DB, VOLUME_MAX_DB);
    let response = ui
        .add_sized(
            [90.0, 18.0],
            egui::Slider::new(&mut db, VOLUME_MIN_DB..=VOLUME_MAX_DB).show_value(false).step_by(0.1),
        )
        .accessible_name(&label);
    let value_text = format_db(track.volume_db);
    ui.ctx().accesskit_node_builder(response.id, |b| b.set_value(value_text));
    if response.double_clicked() {
        actions.push(TrackAction::SetTrackVolume { id: track.id.clone(), db: VOLUME_DEFAULT_DB });
    } else if response.changed() {
        actions.push(TrackAction::SetTrackVolume { id: track.id.clone(), db });
    }
    let shown = format_db(track.volume_db);
    if let Some(typed) =
        commit_field(ui, ui.scope_id().with("volume"), &shown, &format!("{label} value"), 56.0, 12)
        && typed != shown
        && let Some(db) = parse_db(&typed)
    {
        actions.push(TrackAction::SetTrackVolume { id: track.id.clone(), db });
    }
}

/// The fader readout with a true minus sign: `−6.0 dB`, `−∞ dB` at the bottom.
pub fn format_db(db: f64) -> String {
    if db <= VOLUME_MIN_DB { "−∞ dB".to_owned() } else { format!("{db:.1} dB").replace('-', "−") }
}

/// A typed fader value (`-6`, `-6 dB`, `+3db`), clamped to the fader range; `None` if unreadable.
pub fn parse_db(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase().replace('−', "-");
    let t = t.strip_suffix("db").unwrap_or(&t).trim();
    if t == "-∞" || t == "-inf" {
        return Some(VOLUME_MIN_DB);
    }
    let v: f64 = t.trim_start_matches('+').parse().ok()?;
    v.is_finite().then(|| v.clamp(VOLUME_MIN_DB, VOLUME_MAX_DB))
}

/// One track's notes in miniature along the whole project. Returns `true` when clicked (select).
fn overview(ui: &mut Ui, project: &Project, track: &Track, selected: bool, colour: Color32) -> bool {
    let p = theme::palette(ui.ctx());
    let width = ui.available_width().max(80.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let total = project.time_signature.ticks_per_bar().0 * u64::from(project.length_bars);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(theme::radius::SMALL), p.surface);
        for x in bar_lines(project.length_bars) {
            let x = rect.left() + x as f32 * rect.width();
            painter.line_segment(
                [pos2(x, rect.top()), pos2(x, rect.bottom())],
                Stroke::new(1.0, p.border.gamma_multiply(0.35)),
            );
        }
        for m in layout_mini_notes(&track.notes, total) {
            let min = pos2(rect.left() + m.x as f32 * rect.width(), rect.top() + m.y as f32 * rect.height());
            let size = Vec2::new(m.w as f32 * rect.width(), (m.h as f32 * rect.height()).max(2.0));
            painter.rect_filled(Rect::from_min_size(min, size), CornerRadius::ZERO, colour);
        }
        let stroke =
            if selected { Stroke::new(1.5, colour) } else { Stroke::new(1.0, p.border.gamma_multiply(0.5)) };
        painter.rect_stroke(rect, CornerRadius::same(theme::radius::SMALL), stroke, StrokeKind::Inside);
        kit::paint_focus(ui, &response, rect, theme::radius::SMALL);
    }
    let label = format!(
        "Select {}: {} over {} bars",
        track.name,
        count_notes(track.notes.len()),
        project.length_bars
    );
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &label));
    response.clicked()
}
