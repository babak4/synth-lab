//! Project contract (plan R0.3, LOCKED; ports `src/core/contracts/project.ts`).
//! All time is stored in ticks; PPQ = 960. Serialises to the `project` object of a `.synthlab.json`.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::patch::{ContractError, Patch, check_len, check_version};
use super::time::Ticks;

pub const PPQ: u32 = 960;
pub const PROJECT_SCHEMA_VERSION: u32 = 1;
pub const MAX_TRACKS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TimeSignature {
    pub numerator: u32,
    pub denominator: u32,
}

impl TimeSignature {
    pub const THREE_FOUR: TimeSignature = TimeSignature { numerator: 3, denominator: 4 };
    pub const FOUR_FOUR: TimeSignature = TimeSignature { numerator: 4, denominator: 4 };
    pub const SIX_EIGHT: TimeSignature = TimeSignature { numerator: 6, denominator: 8 };
    /// The only signatures a project may use.
    pub const ALL: [TimeSignature; 3] = [Self::THREE_FOUR, Self::FOUR_FOUR, Self::SIX_EIGHT];

    /// Ticks in one bar: a whole note is 4 quarter notes. 4/4 is 3840, 3/4 and 6/8 are 2880.
    pub const fn ticks_per_bar(self) -> Ticks {
        Ticks((PPQ as u64 * 4 * self.numerator as u64) / self.denominator as u64)
    }
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self::FOUR_FOUR
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    /// MIDI note number 0 to 127 (C4 = 60).
    pub pitch: u8,
    /// Ticks from project start.
    pub start: Ticks,
    /// Ticks, at least 1.
    pub duration: Ticks,
    /// 1 to 127.
    pub velocity: u8,
}

impl Note {
    pub fn validate(&self) -> Result<(), ContractError> {
        check_len("id", &self.id, 1, usize::MAX)?;
        if self.pitch > 127 {
            return Err(ContractError::invalid("pitch", "must be at most 127"));
        }
        if self.duration.0 < 1 {
            return Err(ContractError::invalid("duration", "must be at least 1"));
        }
        if !(1..=127).contains(&self.velocity) {
            return Err(ContractError::invalid("velocity", "must be between 1 and 127"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    /// CSS colour string, e.g. `#e4572e`.
    pub colour: String,
    /// Fader in dB; at or below -60 is silence.
    pub volume_db: f64,
    pub mute: bool,
    pub solo: bool,
    pub patch: Patch,
    pub notes: Vec<Note>,
}

impl Track {
    /// A new track: the `index`th colour, named "Track n", fader at 0 dB, no notes.
    pub fn new(index: usize, patch: Patch) -> Self {
        Track {
            id: new_id("trk"),
            name: format!("Track {}", index + 1),
            colour: TRACK_COLOURS[index % TRACK_COLOURS.len()].to_owned(),
            volume_db: 0.0,
            mute: false,
            solo: false,
            patch,
            notes: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        check_len("id", &self.id, 1, usize::MAX)?;
        check_len("name", &self.name, 1, 40)?;
        check_len("colour", &self.colour, 1, usize::MAX)?;
        if !self.volume_db.is_finite() || !(-60.0..=6.0).contains(&self.volume_db) {
            return Err(ContractError::invalid("volumeDb", "must be between -60 and 6"));
        }
        self.patch.validate().map_err(|e| e.within("patch"))?;
        for (i, note) in self.notes.iter().enumerate() {
            note.validate().map_err(|e| e.within(&format!("notes.{i}")))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopRegion {
    pub enabled: bool,
    /// Zero-based first bar, inclusive.
    pub start_bar: u32,
    /// Zero-based end bar, exclusive.
    pub end_bar: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub schema_version: u32,
    pub name: String,
    pub tempo: f64,
    pub time_signature: TimeSignature,
    pub length_bars: u32,
    #[serde(rename = "loop")]
    pub loop_region: LoopRegion,
    pub tracks: Vec<Track>,
}

impl Default for Project {
    /// "Untitled", 120 BPM, 4/4, eight bars looped, one track.
    fn default() -> Self {
        Project {
            schema_version: PROJECT_SCHEMA_VERSION,
            name: "Untitled".to_owned(),
            tempo: 120.0,
            time_signature: TimeSignature::FOUR_FOUR,
            length_bars: 8,
            loop_region: LoopRegion { enabled: true, start_bar: 0, end_bar: 8 },
            tracks: vec![Track::new(0, Patch::default())],
        }
    }
}

impl Project {
    /// Every rule of the zod `ProjectSchema`. The error names the first problem's path.
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version("schemaVersion", self.schema_version, PROJECT_SCHEMA_VERSION)?;
        check_len("name", &self.name, 1, 80)?;
        if !self.tempo.is_finite() || !(40.0..=240.0).contains(&self.tempo) {
            return Err(ContractError::invalid("tempo", "must be between 40 and 240"));
        }
        if !TimeSignature::ALL.contains(&self.time_signature) {
            return Err(ContractError::invalid("timeSignature", "Time signature must be 3/4, 4/4 or 6/8"));
        }
        if !(1..=64).contains(&self.length_bars) {
            return Err(ContractError::invalid("lengthBars", "must be between 1 and 64"));
        }
        let l = self.loop_region;
        if l.end_bar < 1 || l.start_bar >= l.end_bar || l.end_bar > self.length_bars {
            return Err(ContractError::invalid("loop", "Loop must satisfy startBar < endBar ≤ lengthBars"));
        }
        if self.tracks.len() > MAX_TRACKS {
            return Err(ContractError::invalid("tracks", format!("must have at most {MAX_TRACKS} tracks")));
        }
        let mut ids = HashSet::new();
        for (i, track) in self.tracks.iter().enumerate() {
            track.validate().map_err(|e| e.within(&format!("tracks.{i}")))?;
            if !ids.insert(track.id.as_str()) {
                return Err(ContractError::invalid(format!("tracks.{i}.id"), "Duplicate track id"));
            }
        }
        Ok(())
    }

    /// Parses and validates a project object from JSON, as `parseProject` does.
    pub fn from_json(json: &str) -> Result<Project, ContractError> {
        Self::from_value(serde_json::from_str(json)?)
    }

    pub fn from_value(value: serde_json::Value) -> Result<Project, ContractError> {
        let project: Project = serde_json::from_value(value)?;
        project.validate()?;
        Ok(project)
    }
}

pub const TRACK_COLOURS: [&str; 8] =
    ["#e4572e", "#f3a712", "#a8c686", "#29a19c", "#4a90d9", "#7b6cd9", "#c264b5", "#8d8d8d"];

/// Short unique id such as `trk_3f9a12bc`: random per process, plus a counter so ids never repeat.
pub fn new_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let rand = RandomState::new().hash_one(n) as u32;
    format!("{prefix}_{rand:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_per_bar_matches_the_js_plan() {
        assert_eq!(TimeSignature::FOUR_FOUR.ticks_per_bar(), Ticks(3840));
        assert_eq!(TimeSignature::THREE_FOUR.ticks_per_bar(), Ticks(2880));
        assert_eq!(TimeSignature::SIX_EIGHT.ticks_per_bar(), Ticks(2880));
    }

    #[test]
    fn a_new_project_is_valid() {
        let p = Project::default();
        p.validate().unwrap();
        assert_eq!(p.tracks[0].name, "Track 1");
        assert_eq!(p.tracks[0].colour, "#e4572e");
        assert_ne!(new_id("trk"), new_id("trk"));
    }

    #[test]
    fn validation_names_the_problem() {
        let mut p = Project::default();
        p.loop_region.end_bar = 9;
        assert!(p.validate().unwrap_err().to_string().starts_with("loop:"));

        let mut p = Project::default();
        p.tracks.push(p.tracks[0].clone());
        assert_eq!(p.validate().unwrap_err(), ContractError::invalid("tracks.1.id", "Duplicate track id"));

        let p =
            Project { time_signature: TimeSignature { numerator: 5, denominator: 4 }, ..Project::default() };
        assert!(p.validate().is_err());

        let mut p = Project::default();
        p.tracks[0].notes.push(Note {
            id: "n".into(),
            pitch: 60,
            start: Ticks(0),
            duration: Ticks(0),
            velocity: 100,
        });
        assert_eq!(
            p.validate().unwrap_err(),
            ContractError::invalid("tracks.0.notes.0.duration", "must be at least 1")
        );

        let p = Project {
            tracks: (0..9).map(|i| Track::new(i, Patch::default())).collect(),
            ..Project::default()
        };
        assert!(p.validate().is_err());
    }
}
