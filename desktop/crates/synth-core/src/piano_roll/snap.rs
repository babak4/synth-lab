//! Snap and note-length settings for the piano roll editor (ports `src/core/piano-roll/snap.ts`,
//! plan T5.3b).
//!
//! Both are a note division (1 = whole, 32 = thirty-second) plus a modifier, and resolve to a whole
//! number of ticks at PPQ 960 (1/32 triplet is 80, 1/1 dotted is 5760), so editing maths never leaves
//! the integer grid. Snap positions are multiples of the step counted from tick 0 (not from the bar
//! line), so they stay put when the time signature changes.

use crate::contracts::project::PPQ;

pub const WHOLE_TICKS: u64 = PPQ as u64 * 4;

/// A note division: whole to thirty-second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Division {
    Whole = 1,
    Half = 2,
    Quarter = 4,
    Eighth = 8,
    Sixteenth = 16,
    ThirtySecond = 32,
}

pub const DIVISIONS: [Division; 6] = [
    Division::Whole,
    Division::Half,
    Division::Quarter,
    Division::Eighth,
    Division::Sixteenth,
    Division::ThirtySecond,
];

impl Division {
    /// The denominator: 1, 2, 4, 8, 16 or 32.
    pub const fn value(self) -> u64 {
        self as u64
    }

    /// Ticks in one note of this division.
    pub const fn ticks(self) -> u64 {
        WHOLE_TICKS / self.value()
    }

    /// "whole", "quarter", "thirty-second".
    pub const fn name(self) -> &'static str {
        match self {
            Division::Whole => "whole",
            Division::Half => "half",
            Division::Quarter => "quarter",
            Division::Eighth => "eighth",
            Division::Sixteenth => "sixteenth",
            Division::ThirtySecond => "thirty-second",
        }
    }
}

/// Snap: a division with an optional triplet grid, or off (`division: None`, free placement in whole
/// ticks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SnapSetting {
    pub division: Option<Division>,
    pub triplet: bool,
}

impl SnapSetting {
    pub const OFF: SnapSetting = SnapSetting { division: None, triplet: false };

    pub const fn plain(d: Division) -> Self {
        SnapSetting { division: Some(d), triplet: false }
    }

    pub const fn triplet(d: Division) -> Self {
        SnapSetting { division: Some(d), triplet: true }
    }
}

impl Default for SnapSetting {
    fn default() -> Self {
        DEFAULT_SNAP
    }
}

/// A note length: a division, optionally dotted (x1.5) or triplet (x2/3), never both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LengthSetting {
    pub division: Division,
    pub dotted: bool,
    pub triplet: bool,
}

impl Default for LengthSetting {
    fn default() -> Self {
        DEFAULT_LENGTH
    }
}

/// A partial update for `with_length`; `None` fields stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LengthChange {
    pub division: Option<Division>,
    pub dotted: Option<bool>,
    pub triplet: Option<bool>,
}

pub const DEFAULT_SNAP: SnapSetting = SnapSetting::plain(Division::Sixteenth);
pub const DEFAULT_LENGTH: LengthSetting =
    LengthSetting { division: Division::Quarter, dotted: false, triplet: false };
/// When snap is off, keys that move "by the grid" use a sixteenth.
pub const FALLBACK_STEP: u64 = WHOLE_TICKS / 16;

pub const fn division_ticks(d: Division) -> u64 {
    d.ticks()
}

/// Ticks per grid step, or `None` when snap is off.
pub const fn snap_ticks(s: SnapSetting) -> Option<u64> {
    match s.division {
        None => None,
        Some(d) if s.triplet => Some(d.ticks() * 2 / 3),
        Some(d) => Some(d.ticks()),
    }
}

pub const fn length_ticks(l: LengthSetting) -> u64 {
    let base = l.division.ticks();
    if l.dotted {
        base * 3 / 2
    } else if l.triplet {
        base * 2 / 3
    } else {
        base
    }
}

/// Dotted and triplet exclude each other: turning one on turns the other off.
pub fn with_length(l: LengthSetting, change: LengthChange) -> LengthSetting {
    let mut next = LengthSetting {
        division: change.division.unwrap_or(l.division),
        dotted: change.dotted.unwrap_or(l.dotted),
        triplet: change.triplet.unwrap_or(l.triplet),
    };
    if change.dotted == Some(true) && change.triplet != Some(true) {
        next.triplet = false;
    }
    if change.triplet == Some(true) && change.dotted != Some(true) {
        next.dotted = false;
    }
    next
}

/// The step the grid-aware keys use.
pub fn grid_step(s: SnapSetting) -> u64 {
    snap_ticks(s).unwrap_or(FALLBACK_STEP)
}

// Choosing a snap value in the UI

/// One entry of the snap menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapOption {
    /// Stable id: "off", "1/16", "1/8T".
    pub id: &'static str,
    /// Menu text: "Off", "1/16", "1/8 triplet".
    pub label: &'static str,
    pub setting: SnapSetting,
    pub ticks: Option<u64>,
}

const fn option(id: &'static str, label: &'static str, setting: SnapSetting) -> SnapOption {
    SnapOption { id, label, setting, ticks: snap_ticks(setting) }
}

/// Off, 1/1 to 1/32, then the triplet grids.
pub const SNAP_OPTIONS: [SnapOption; 13] = [
    option("off", "Off", SnapSetting::OFF),
    option("1/1", "1/1", SnapSetting::plain(Division::Whole)),
    option("1/2", "1/2", SnapSetting::plain(Division::Half)),
    option("1/4", "1/4", SnapSetting::plain(Division::Quarter)),
    option("1/8", "1/8", SnapSetting::plain(Division::Eighth)),
    option("1/16", "1/16", SnapSetting::plain(Division::Sixteenth)),
    option("1/32", "1/32", SnapSetting::plain(Division::ThirtySecond)),
    option("1/1T", "1/1 triplet", SnapSetting::triplet(Division::Whole)),
    option("1/2T", "1/2 triplet", SnapSetting::triplet(Division::Half)),
    option("1/4T", "1/4 triplet", SnapSetting::triplet(Division::Quarter)),
    option("1/8T", "1/8 triplet", SnapSetting::triplet(Division::Eighth)),
    option("1/16T", "1/16 triplet", SnapSetting::triplet(Division::Sixteenth)),
    option("1/32T", "1/32 triplet", SnapSetting::triplet(Division::ThirtySecond)),
];

/// The menu entry for a setting. "Off with triplet" is just off.
pub fn snap_option(s: SnapSetting) -> &'static SnapOption {
    let normal = if s.division.is_none() { SnapSetting::OFF } else { s };
    SNAP_OPTIONS.iter().find(|o| o.setting == normal).unwrap_or(&SNAP_OPTIONS[0])
}

pub fn snap_id(s: SnapSetting) -> &'static str {
    snap_option(s).id
}

pub fn snap_from_id(id: &str) -> Option<SnapSetting> {
    SNAP_OPTIONS.iter().find(|o| o.id == id).map(|o| o.setting)
}

pub fn snap_label(s: SnapSetting) -> &'static str {
    snap_option(s).label
}

// Snapping a position

/// JavaScript's `Math.round`: halves round towards positive infinity.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Nearest grid line (or the nearest whole tick when `step` is `None`). Never negative.
pub fn snap_round(tick: f64, step: Option<u64>) -> u64 {
    let t = match step {
        None => js_round(tick),
        Some(s) => js_round(tick / s as f64) * s as f64,
    };
    t.max(0.0) as u64
}

/// Grid line at or before `tick`: the cell a click lands in. Never negative.
pub fn snap_floor(tick: f64, step: Option<u64>) -> u64 {
    let t = match step {
        None => js_round(tick),
        Some(s) => (tick / s as f64 + 1e-9).floor() * s as f64,
    };
    t.max(0.0) as u64
}

/// The step in force for one gesture: Alt bypasses snap.
pub fn step_for(s: SnapSetting, alt_key: bool) -> Option<u64> {
    if alt_key { None } else { snap_ticks(s) }
}

// Names

pub fn division_name(d: Division) -> &'static str {
    d.name()
}

/// "quarter", "dotted eighth", "eighth triplet".
pub fn length_name(l: LengthSetting) -> String {
    format!(
        "{}{}{}",
        if l.dotted { "dotted " } else { "" },
        l.division.name(),
        if l.triplet { " triplet" } else { "" }
    )
}

/// "quarter note", "dotted eighth note", "eighth triplet note", or "123 ticks" for a length that
/// matches no preset.
pub fn describe_length(ticks: u64) -> String {
    for division in DIVISIONS {
        for (dotted, triplet) in [(false, false), (true, false), (false, true)] {
            let l = LengthSetting { division, dotted, triplet };
            if length_ticks(l) == ticks {
                return format!("{} note", length_name(l));
            }
        }
    }
    format!("{ticks} {}", if ticks == 1 { "tick" } else { "ticks" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(f: impl Fn(Division) -> u64) -> Vec<u64> {
        DIVISIONS.into_iter().map(f).collect()
    }

    // snap values

    #[test]
    fn plain_divisions_are_3840_to_120_ticks() {
        assert_eq!(all(|d| snap_ticks(SnapSetting::plain(d)).unwrap()), [3840, 1920, 960, 480, 240, 120]);
    }

    #[test]
    fn triplet_grids_are_two_thirds_of_the_plain_step_in_whole_ticks() {
        assert_eq!(all(|d| snap_ticks(SnapSetting::triplet(d)).unwrap()), [2560, 1280, 640, 320, 160, 80]);
    }

    #[test]
    fn off_has_no_step_and_the_grid_keys_fall_back_to_a_sixteenth() {
        assert_eq!(snap_ticks(SnapSetting::OFF), None);
        assert_eq!(grid_step(SnapSetting::OFF), FALLBACK_STEP);
        assert_eq!(grid_step(DEFAULT_SNAP), 240);
    }

    #[test]
    fn alt_bypasses_snap_for_the_gesture() {
        assert_eq!(step_for(DEFAULT_SNAP, false), Some(240));
        assert_eq!(step_for(DEFAULT_SNAP, true), None);
    }

    #[test]
    fn offers_off_six_plain_and_six_triplet_values_and_ids_round_trip() {
        assert_eq!(SNAP_OPTIONS.len(), 13);
        assert_eq!(SNAP_OPTIONS[0].id, "off");
        for o in &SNAP_OPTIONS {
            assert_eq!(snap_from_id(o.id), Some(o.setting));
            assert_eq!(snap_id(o.setting), o.id);
            assert_eq!(snap_ticks(o.setting), o.ticks);
        }
        assert_eq!(snap_from_id("nonsense"), None);
        assert_eq!(snap_label(SnapSetting::triplet(Division::Eighth)), "1/8 triplet");
        assert_eq!(snap_label(SnapSetting { division: None, triplet: true }), "Off");
    }

    // snapping a position

    #[test]
    fn rounds_to_the_nearest_line_floors_to_the_cell_and_never_goes_negative() {
        assert_eq!(snap_round(359.0, Some(240)), 240);
        assert_eq!(snap_round(361.0, Some(240)), 480);
        assert_eq!(snap_round(-500.0, Some(240)), 0);
        assert_eq!(snap_floor(479.0, Some(240)), 240);
        assert_eq!(snap_floor(480.0, Some(240)), 480);
        assert_eq!(snap_floor(-10.0, Some(240)), 0);
    }

    #[test]
    fn with_no_step_positions_are_whole_ticks() {
        assert_eq!(snap_round(100.6, None), 101);
        assert_eq!(snap_floor(100.4, None), 100);
    }

    #[test]
    fn triplet_positions_are_multiples_of_160_at_a_sixteenth_triplet() {
        assert_eq!(snap_round(330.0, Some(160)), 320);
        assert_eq!(snap_floor(479.0, Some(160)), 320);
    }

    #[test]
    fn floor_is_not_thrown_by_floating_point_error_just_under_a_line() {
        assert_eq!(snap_floor(480.0 - 1e-12, Some(240)), 480);
    }

    // note lengths

    #[test]
    fn plain_dotted_and_triplet_lengths() {
        let len = |dotted, triplet| all(|division| length_ticks(LengthSetting { division, dotted, triplet }));
        assert_eq!(len(false, false), [3840, 1920, 960, 480, 240, 120]);
        assert_eq!(len(true, false), [5760, 2880, 1440, 720, 360, 180]);
        assert_eq!(len(false, true), [2560, 1280, 640, 320, 160, 80]);
    }

    #[test]
    fn dotted_and_triplet_exclude_each_other() {
        let dotted = with_length(DEFAULT_LENGTH, LengthChange { dotted: Some(true), ..Default::default() });
        assert!(dotted.dotted && !dotted.triplet);
        let triplet = with_length(dotted, LengthChange { triplet: Some(true), ..Default::default() });
        assert!(!triplet.dotted && triplet.triplet);
        let plain = with_length(triplet, LengthChange { triplet: Some(false), ..Default::default() });
        assert!(!plain.dotted && !plain.triplet);
        let eighth =
            with_length(triplet, LengthChange { division: Some(Division::Eighth), ..Default::default() });
        assert_eq!(eighth.division, Division::Eighth);
        assert!(eighth.triplet);
    }

    #[test]
    fn names_a_length_for_the_status_region() {
        assert_eq!(describe_length(960), "quarter note");
        assert_eq!(describe_length(1440), "dotted quarter note");
        assert_eq!(describe_length(640), "quarter triplet note");
        assert_eq!(describe_length(120), "thirty-second note");
        assert_eq!(describe_length(123), "123 ticks");
        assert_eq!(describe_length(1), "1 tick");
        assert_eq!(division_name(Division::Half), "half");
    }
}
