//! Project files (ports `src/core/project-file.ts`, plan T5.7, PRD 6.5): the `.synthlab.json` format
//! used by Save file and Open file, and the validation shared with autosave. Pure: no clock, no
//! storage, so the caller supplies the `savedAt` timestamp.
//!
//! File shape: `{ format, schemaVersion, savedAt, project }`. The envelope lets an import tell "this
//! is not a Synth Lab project" apart from "this is one, but the content is wrong".

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::contracts::{ContractError, Note, PROJECT_SCHEMA_VERSION, Patch, Project, Track};

pub const PROJECT_FILE_FORMAT: &str = "synth-lab-project";
pub const PROJECT_FILE_EXTENSION: &str = ".synthlab.json";

/// At most this many problems are listed in one error.
const MAX_PROBLEMS_SHOWN: usize = 5;

/// Why a file or stored project could not be opened. Every message is a sentence a person can act on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectFileError {
    #[error("the file is not valid JSON (it may be truncated or not a project file)")]
    NotJson,
    #[error("this is not a Synth Lab project file")]
    NotProjectFile,
    #[error("the file has no valid format version")]
    NoVersion,
    #[error(
        "it was saved by a newer version of Synth Lab (file format {found}; this version reads format {supported})"
    )]
    Newer { found: u64, supported: u32 },
    #[error("the file contains no project")]
    NoProject,
    /// The project itself is wrong. Each problem reads like `Track 1 › volumeDb: must be between -60 and 6`.
    #[error("{}", summarise(.0))]
    Invalid(Vec<String>),
}

fn summarise(problems: &[String]) -> String {
    let shown = problems.iter().take(MAX_PROBLEMS_SHOWN).cloned().collect::<Vec<_>>().join("; ");
    match problems.len().checked_sub(MAX_PROBLEMS_SHOWN) {
        Some(more) if more > 0 => format!("{shown}; and {more} more"),
        _ => shown,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<'a> {
    format: &'a str,
    schema_version: u32,
    saved_at: &'a str,
    project: &'a Project,
}

/// Serialises a project as a file. Pretty-printed so a saved file can be read and diffed by hand.
/// `saved_at` is an ISO 8601 timestamp such as `2026-01-02T03:04:05.000Z`.
pub fn serialise_project(project: &Project, saved_at: &str) -> String {
    let file =
        Envelope { format: PROJECT_FILE_FORMAT, schema_version: PROJECT_SCHEMA_VERSION, saved_at, project };
    serde_json::to_string_pretty(&file).expect("a project always serialises")
}

/// "My song!" becomes "my-song.synthlab.json"; an empty or symbol-only name falls back to "project".
pub fn project_file_name(name: &str) -> String {
    let mut slug = String::new();
    let mut gap = false;
    for c in name.chars().filter_map(fold_char).flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            gap = false;
            slug.push(c);
        } else {
            gap = true;
        }
    }
    // A trailing gap is dropped above, as the TS trims leading and trailing hyphens.
    slug.truncate(60);
    if slug.is_empty() {
        slug.push_str("project");
    }
    slug + PROJECT_FILE_EXTENSION
}

/// Approximates NFKD followed by stripping combining marks, for the characters a project name is
/// likely to hold: accented Latin letters lose their accent, full-width ASCII becomes ASCII and bare
/// combining marks vanish. Anything else is kept and later becomes a hyphen.
fn fold_char(c: char) -> Option<char> {
    const FOLDS: [(&str, char); 38] = [
        ("àáâãäåāăą", 'a'),
        ("ÀÁÂÃÄÅĀĂĄ", 'A'),
        ("çćĉċč", 'c'),
        ("ÇĆĈĊČ", 'C'),
        ("ď", 'd'),
        ("Ď", 'D'),
        ("èéêëēĕėęě", 'e'),
        ("ÈÉÊËĒĔĖĘĚ", 'E'),
        ("ĝğġģ", 'g'),
        ("ĜĞĠĢ", 'G'),
        ("ĥ", 'h'),
        ("Ĥ", 'H'),
        ("ĵ", 'j'),
        ("Ĵ", 'J'),
        ("ķ", 'k'),
        ("Ķ", 'K'),
        ("ĺļľ", 'l'),
        ("ĹĻĽ", 'L'),
        ("ìíîïĩīĭį", 'i'),
        ("ÌÍÎÏĨĪĬĮİ", 'I'),
        ("ñńņň", 'n'),
        ("ÑŃŅŇ", 'N'),
        ("òóôõöōŏő", 'o'),
        ("ÒÓÔÕÖŌŎŐ", 'O'),
        ("ŕŗř", 'r'),
        ("ŔŖŘ", 'R'),
        ("śŝşš", 's'),
        ("ŚŜŞŠ", 'S'),
        ("ţť", 't'),
        ("ŢŤ", 'T'),
        ("ùúûüũūŭůűų", 'u'),
        ("ÙÚÛÜŨŪŬŮŰŲ", 'U'),
        ("ŵ", 'w'),
        ("Ŵ", 'W'),
        ("ýÿŷ", 'y'),
        ("ÝŸŶ", 'Y'),
        ("źżž", 'z'),
        ("ŹŻŽ", 'Z'),
    ];
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
        return char::from_u32(u32::from(c) - 0xfee0);
    }
    Some(FOLDS.iter().find(|(from, _)| from.contains(c)).map_or(c, |&(_, to)| to))
}

/// Migration hook: turns data saved in an older format into the current one. Format 1 is the only
/// format so far, so this returns its input unchanged.
pub fn migrate_project(raw: Value) -> Value {
    raw
}

/// Parses the text of a project file.
pub fn parse_project_file(text: &str) -> Result<Project, ProjectFileError> {
    let raw: Value = serde_json::from_str(text).map_err(|_| ProjectFileError::NotJson)?;
    let Value::Object(mut file) = raw else { return Err(ProjectFileError::NotProjectFile) };
    if file.get("format").and_then(Value::as_str) != Some(PROJECT_FILE_FORMAT) {
        return Err(ProjectFileError::NotProjectFile);
    }
    let version = file.get("schemaVersion").and_then(whole_number).filter(|v| *v >= 1);
    let Some(version) = version else { return Err(ProjectFileError::NoVersion) };
    if version > u64::from(PROJECT_SCHEMA_VERSION) {
        return Err(ProjectFileError::Newer { found: version, supported: PROJECT_SCHEMA_VERSION });
    }
    let project = file.remove("project").ok_or(ProjectFileError::NoProject)?;
    parse_project_data(project)
}

/// A JSON number with no fractional part (JavaScript's `Number.isInteger`), so `2.0` counts.
fn whole_number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        v.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0 && *f < 2f64.powi(53)).map(|f| f as u64)
    })
}

/// Validates project data, from a file or from autosave storage. Runs the migration hook first and
/// reports readable problems, at most five of them.
pub fn parse_project_data(raw: Value) -> Result<Project, ProjectFileError> {
    let raw = migrate_project(raw);
    let mut project: Project = match serde_json::from_value(raw.clone()) {
        Ok(p) => p,
        Err(e) => {
            let (path, message) = locate_shape_error(&raw, &e);
            return Err(ProjectFileError::Invalid(vec![describe(&path, &plain_message(&message))]));
        }
    };
    if project.validate().is_ok() {
        return Ok(project);
    }
    let problems = validation_problems(&mut project);
    Err(ProjectFileError::Invalid(problems.iter().map(|(p, m)| describe(p, m)).collect()))
}

fn describe(path: &str, message: &str) -> String {
    format!("{}: {message}", describe_path(path))
}

/// Every validation problem, one per field group: the project's own fields, each track's fields and
/// each note. [`Project::validate`] stops at the first problem, so the parts are checked separately.
fn validation_problems(project: &mut Project) -> Vec<(String, String)> {
    fn push(out: &mut Vec<(String, String)>, r: Result<(), ContractError>) {
        match r {
            Ok(()) => {}
            Err(ContractError::Invalid { path, message }) => out.push((path, message)),
            Err(ContractError::Json(message)) => out.push((String::new(), message)),
        }
    }
    let mut out = Vec::new();
    let mut tracks = std::mem::take(&mut project.tracks);
    push(&mut out, project.validate());
    if tracks.len() > crate::contracts::MAX_TRACKS {
        let full = Project { tracks: tracks.clone(), ..project.clone() };
        push(&mut out, full.validate());
    }
    for (i, track) in tracks.iter_mut().enumerate() {
        let notes = std::mem::take(&mut track.notes);
        push(&mut out, track.validate().map_err(|e| e.within(&format!("tracks.{i}"))));
        for (j, note) in notes.iter().enumerate() {
            push(&mut out, note.validate().map_err(|e| e.within(&format!("tracks.{i}.notes.{j}"))));
        }
        track.notes = notes;
    }
    project.tracks = tracks;
    if out.is_empty() {
        push(&mut out, project.validate());
    }
    out
}

/// serde stops at the first shape error and does not say where it was, so this finds the innermost
/// part (time signature, loop, track, sound or note) that fails on its own.
fn locate_shape_error(raw: &Value, whole: &serde_json::Error) -> (String, String) {
    fn fails<T: DeserializeOwned>(v: &Value) -> Option<String> {
        serde_json::from_value::<T>(v.clone()).err().map(|e| e.to_string())
    }
    let at = |path: String, message: String| split_missing_field(path, message);

    if let Some(time) = raw.get("timeSignature")
        && let Some(e) = fails::<crate::contracts::TimeSignature>(time)
    {
        return at("timeSignature".into(), e);
    }
    if let Some(l) = raw.get("loop")
        && let Some(e) = fails::<crate::contracts::LoopRegion>(l)
    {
        return at("loop".into(), e);
    }
    for (i, t) in raw.get("tracks").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(e) = fails::<Track>(t) else { continue };
        for (j, n) in t.get("notes").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if let Some(e) = fails::<Note>(n) {
                return at(format!("tracks.{i}.notes.{j}"), e);
            }
        }
        if let Some(e) = t.get("patch").and_then(fails::<Patch>) {
            // Parameter errors read "filter-cutoff: must be at most 20000".
            return match e.split_once(": ") {
                Some((key, rest)) if !key.contains(char::is_whitespace) => {
                    (format!("tracks.{i}.patch.params.{key}"), rest.to_owned())
                }
                _ => at(format!("tracks.{i}.patch"), e),
            };
        }
        return at(format!("tracks.{i}"), e);
    }
    at(String::new(), whole.to_string())
}

/// Moves the field of "missing field `name`" into the path, so it reads "Track 1 › name: is missing".
fn split_missing_field(path: String, message: String) -> (String, String) {
    match message.strip_prefix("missing field `").and_then(|m| m.strip_suffix('`')) {
        Some(field) if path.is_empty() => (field.to_owned(), "is missing".into()),
        Some(field) => (format!("{path}.{field}"), "is missing".into()),
        None => (path, message),
    }
}

/// serde's type messages, reworded: "invalid type: string \"x\", expected u8" becomes
/// "should be u8 (found string \"x\")".
fn plain_message(message: &str) -> String {
    let reworded = ["invalid type: ", "invalid value: "].iter().find_map(|prefix| {
        let (found, expected) = message.strip_prefix(prefix)?.rsplit_once(", expected ")?;
        Some(format!("should be {expected} (found {found})"))
    });
    reworded.unwrap_or_else(|| message.to_owned())
}

/// Labels for path segments that read badly as raw keys.
fn label(segment: &str) -> &str {
    match segment {
        "tracks" => "Track",
        "notes" => "Note",
        "patch" => "Sound",
        "params" => "Setting",
        "timeSignature" => "Time signature",
        "loop" => "Loop",
        other => other,
    }
}

/// "tracks.0.name" becomes "Track 1 › name": a numeric segment becomes the 1-based number of the item
/// before it.
fn describe_path(path: &str) -> String {
    if path.is_empty() {
        return "Project".into();
    }
    let mut parts: Vec<String> = Vec::new();
    for seg in path.split('.') {
        match (seg.parse::<usize>(), parts.last_mut()) {
            (Ok(n), Some(last)) => *last = format!("{last} {}", n + 1),
            (Ok(n), None) => parts.push((n + 1).to_string()),
            (Err(_), _) => parts.push(label(seg).to_owned()),
        }
    }
    parts.join(" › ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::contracts::Ticks;

    fn sample() -> Project {
        let mut p = Project { name: "Night drive".into(), tempo: 96.0, ..Project::default() };
        let t = &mut p.tracks[0];
        t.name = "Bass".into();
        t.notes =
            vec![Note { id: "n1".into(), pitch: 40, start: Ticks(0), duration: Ticks(480), velocity: 100 }];
        p
    }

    fn sample_value() -> Value {
        serde_json::to_value(sample()).unwrap()
    }

    fn file_with(project: &Value) -> String {
        json!({ "format": "synth-lab-project", "schemaVersion": 1, "project": project }).to_string()
    }

    fn error_of(text: &str) -> String {
        parse_project_file(text).unwrap_err().to_string()
    }

    #[test]
    fn round_trips_a_project_exactly() {
        let p = sample();
        assert_eq!(parse_project_file(&serialise_project(&p, "")).unwrap(), p);
    }

    #[test]
    fn writes_an_envelope_that_names_the_format_and_version() {
        let text = serialise_project(&sample(), "2026-01-02T03:04:05.000Z");
        let file: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(file["format"], "synth-lab-project");
        assert_eq!(file["schemaVersion"], PROJECT_SCHEMA_VERSION);
        assert_eq!(file["savedAt"], "2026-01-02T03:04:05.000Z");
        assert_eq!(file["project"]["name"], "Night drive");
        assert!(text.starts_with("{\n  \"format\": \"synth-lab-project\",\n  \"schemaVersion\": 1,"));
    }

    #[test]
    fn explains_bad_json() {
        assert_eq!(parse_project_file(r#"{"format": "synth-lab-pro"#), Err(ProjectFileError::NotJson));
        assert!(error_of("{").contains("not valid JSON"));
    }

    #[test]
    fn rejects_files_that_are_not_synth_lab_projects() {
        let other = json!({ "format": "something-else", "project": sample_value() }).to_string();
        for text in ["[1,2,3]", "null", other.as_str()] {
            assert_eq!(parse_project_file(text), Err(ProjectFileError::NotProjectFile));
        }
        assert_eq!(error_of("null"), "this is not a Synth Lab project file");
    }

    #[test]
    fn says_when_the_file_came_from_a_newer_version() {
        let text =
            json!({ "format": "synth-lab-project", "schemaVersion": 2, "savedAt": "", "project": sample_value() })
                .to_string();
        assert!(
            error_of(&text)
                .contains("newer version of Synth Lab (file format 2; this version reads format 1)")
        );
    }

    #[test]
    fn rejects_a_missing_or_malformed_format_version() {
        for version in [Value::Null, json!(1.5), json!(0), json!("1"), json!(-1)] {
            let mut file = json!({ "format": "synth-lab-project", "project": sample_value() });
            if !version.is_null() {
                file["schemaVersion"] = version;
            }
            assert_eq!(parse_project_file(&file.to_string()), Err(ProjectFileError::NoVersion));
        }
        let whole = json!({ "format": "synth-lab-project", "schemaVersion": 1.0, "project": sample_value() });
        assert!(parse_project_file(&whole.to_string()).is_ok());
    }

    #[test]
    fn says_when_the_envelope_has_no_project() {
        let text = r#"{"format":"synth-lab-project","schemaVersion":1}"#;
        assert_eq!(error_of(text), "the file contains no project");
    }

    #[test]
    fn names_the_invalid_field_in_human_terms() {
        let mut p = sample_value();
        p["tracks"][0]["volumeDb"] = json!(20);
        assert_eq!(error_of(&file_with(&p)), "Track 1 › volumeDb: must be between -60 and 6");
    }

    #[test]
    fn names_shape_errors_in_human_terms() {
        let mut p = sample_value();
        p["tracks"][0]["notes"][0]["pitch"] = json!(300);
        let e = error_of(&file_with(&p));
        assert!(e.starts_with("Track 1 › Note 1: should be u8 (found integer `300`)"), "{e}");

        let mut p = sample_value();
        p["tracks"][0].as_object_mut().unwrap().remove("name");
        assert_eq!(error_of(&file_with(&p)), "Track 1 › name: is missing");

        let mut p = sample_value();
        p.as_object_mut().unwrap().remove("tempo");
        assert_eq!(error_of(&file_with(&p)), "tempo: is missing");

        let mut p = sample_value();
        p["tracks"][0]["patch"]["params"]["filter-cutoff"] = json!(99999);
        let e = error_of(&file_with(&p));
        assert_eq!(e, "Track 1 › Sound › Setting › filter-cutoff: must be at most 20000");

        let mut p = sample_value();
        p["timeSignature"] = json!("4/4");
        assert!(error_of(&file_with(&p)).starts_with("Time signature: should be"));
    }

    #[test]
    fn reports_at_most_five_problems_and_says_how_many_were_left_out() {
        let mut p = sample_value();
        p["tracks"][0]["notes"] = (0..7)
            .map(|i| json!({ "id": format!("n{i}"), "pitch": 200, "start": 0, "duration": 1, "velocity": 1 }))
            .collect();
        let e = parse_project_data(p).unwrap_err().to_string();
        assert!(e.starts_with("Track 1 › Note 1 › pitch: must be at most 127"), "{e}");
        assert!(e.ends_with("; and 2 more"), "{e}");
    }

    #[test]
    fn lists_problems_from_different_places() {
        let mut p = sample_value();
        p["tempo"] = json!(999);
        p["tracks"][0]["notes"][0]["velocity"] = json!(0);
        let e = parse_project_data(p).unwrap_err().to_string();
        assert_eq!(
            e,
            "tempo: must be between 40 and 240; Track 1 › Note 1 › velocity: must be between 1 and 127"
        );
    }

    #[test]
    fn validates_stored_data_the_same_way() {
        assert!(parse_project_data(sample_value()).is_ok());
        assert!(parse_project_data(json!("garbage")).is_err());
        assert!(parse_project_data(json!({ "schemaVersion": 0 })).is_err());
        let mut dup = sample_value();
        let track = dup["tracks"][0].clone();
        dup["tracks"].as_array_mut().unwrap().push(track);
        assert_eq!(parse_project_data(dup).unwrap_err().to_string(), "Track 2 › id: Duplicate track id");
    }

    #[test]
    fn describes_paths() {
        assert_eq!(describe_path(""), "Project");
        assert_eq!(describe_path("tracks.0.notes.3.pitch"), "Track 1 › Note 4 › pitch");
        assert_eq!(describe_path("loop"), "Loop");
        assert_eq!(describe_path("0"), "1");
    }

    #[test]
    fn slugifies_the_project_name() {
        assert_eq!(project_file_name("My song!"), "my-song.synthlab.json");
        assert_eq!(project_file_name("  Café  Déjà vu "), "cafe-deja-vu.synthlab.json");
        assert_eq!(project_file_name("Ｂｅａｔ 2 Šťastný"), "beat-2-stastny.synthlab.json");
        assert_eq!(project_file_name("e\u{301}te\u{301}"), "ete.synthlab.json");
        assert_eq!(project_file_name(&"a".repeat(80)), format!("{}.synthlab.json", "a".repeat(60)));
    }

    #[test]
    fn falls_back_when_nothing_usable_is_left() {
        assert_eq!(project_file_name("???"), "project.synthlab.json");
        assert_eq!(project_file_name(""), "project.synthlab.json");
    }
}
