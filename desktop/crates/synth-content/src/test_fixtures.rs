//! Valid stub help content generated from the real registry, for testing the validator (ports
//! `src/content/test-fixtures.ts`).

use synth_core::params::{control_help_ids, section_help_ids};

use crate::load::factory_preset_ids;
use crate::validate::{ContentFile, ContentInput, SECTION_HEADINGS, required_beyond};

const FACTORY_PRESETS: &str = include_str!("../../../../src/presets/factory-presets.json");

fn words(n: usize) -> String {
    vec!["word"; n].join(" ")
}

/// Overrides for [`section_stub`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SectionOver<'a> {
    pub extra_body: Option<&'a str>,
    pub skip_heading: Option<&'a str>,
    pub front_matter: Option<&'a str>,
    pub beyond: Option<&'a str>,
}

pub fn section_stub(id: &str, over: SectionOver<'_>) -> ContentFile {
    let beyond = over.beyond.map_or_else(
        || format!("Bigger synths go further here: {}.", required_beyond(id).join(", ")),
        str::to_owned,
    );
    let part = |h: &str| match h {
        "What it is" => "This is a short and simple plain description of the thing.".to_owned(),
        "What you'll hear" => "You will hear a clear change in the sound when it moves.".to_owned(),
        "Try this" => "Move the control and listen to what happens next.".to_owned(),
        "The controls" => "- Each control has a line.".to_owned(),
        "Beyond this synth" => beyond.clone(),
        "Where you've heard it" => "You have heard it in many songs.".to_owned(),
        _ => "See the neighbouring entries.".to_owned(),
    };
    let body = SECTION_HEADINGS
        .iter()
        .filter(|h| Some(**h) != over.skip_heading)
        .map(|h| format!("## {h}\n\n{}\n", part(h)))
        .collect::<Vec<_>>()
        .join("\n");
    let front = over.front_matter.map_or_else(
        || {
            format!(
                "id: {id}\ntitle: {id}\nkind: section\nrelated: []\npresets: []\ntryThis:\n  - title: One\n    description: Try it.\n    patch: {{ filter-cutoff: 500 }}\n  - title: Two\n    description: Try it again.\n    patch: {{ filter-type: highpass }}"
            )
        },
        str::to_owned,
    );
    ContentFile {
        path: format!("sections/{id}.md"),
        raw: format!("---\n{front}\n---\n{body}\n{}\n{}", over.extra_body.unwrap_or_default(), words(130)),
    }
}

pub fn control_stub(id: &str, body: Option<&str>, front_matter: Option<&str>) -> ContentFile {
    let body = body.unwrap_or(
        "**What it does.** It changes the sound in a simple way that you can hear.\n\n**Range.** From low to high.\n\n**Tip.** Try moving it slowly while a note is held.",
    );
    let front = front_matter.map_or_else(
        || format!("id: {id}\ntitle: {id}\nkind: control\nrelated: []\npresets: []"),
        str::to_owned,
    );
    ContentFile { path: format!("controls/{id}.md"), raw: format!("---\n{front}\n---\n{body}\n") }
}

pub const GLOSSARY: &str =
    "harmonic:\n  term: Harmonic\n  definition: A whole-number multiple of the base frequency.\n";

pub fn stub_content() -> ContentInput {
    let files = section_help_ids()
        .into_iter()
        .map(|id| section_stub(id, SectionOver::default()))
        .chain(control_help_ids().map(|id| control_stub(id, None, None)))
        .collect();
    ContentInput::new(files, Some(GLOSSARY.to_owned()), factory_preset_ids(FACTORY_PRESETS).unwrap())
}

/// Replaces (or adds) one file in a content set.
pub fn with_file(mut input: ContentInput, file: ContentFile) -> ContentInput {
    input.files.retain(|f| f.path != file.path);
    input.files.push(file);
    input
}

pub fn without_file(mut input: ContentInput, path: &str) -> ContentInput {
    input.files.retain(|f| f.path != path);
    input
}
