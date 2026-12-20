//! Help-content validation (ports `src/content/validate.ts`; plan T4.2, PRD 4.4). Pure: takes file
//! contents and the registry facts, returns errors (fail the build) and warnings (print only).
//! Run by `cargo xtask check-content` and unit-tested against deliberately broken fixtures.

use std::collections::{BTreeSet, HashMap, HashSet};

use synth_core::params::{ParamDef, ParamKind, ParamScope, REGISTRY, control_help_ids, section_help_ids};

use crate::markdown::{Block, block_text, collect_links, prose_text, word_count};
use crate::readability::flesch_kincaid_grade;
use crate::schema::{EntryKind, Glossary, HelpEntry, TryValue, parse_entry, parse_glossary};

/// One Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentFile {
    /// Path relative to `content/help`, for example `sections/filter.md`.
    pub path: String,
    pub raw: String,
}

/// Everything the validator looks at.
#[derive(Debug, Clone)]
pub struct ContentInput {
    pub files: Vec<ContentFile>,
    /// Raw `glossary.yml`, or `None` if it is missing.
    pub glossary: Option<String>,
    /// Every registry control's help id.
    pub control_help_ids: Vec<&'static str>,
    /// Every section help id (long entries).
    pub section_help_ids: Vec<&'static str>,
    pub params: &'static [ParamDef],
    pub preset_ids: Vec<String>,
}

impl ContentInput {
    /// Input checked against the real registry.
    pub fn new(files: Vec<ContentFile>, glossary: Option<String>, preset_ids: Vec<String>) -> Self {
        ContentInput {
            files,
            glossary,
            control_help_ids: control_help_ids().collect(),
            section_help_ids: section_help_ids(),
            params: REGISTRY,
            preset_ids,
        }
    }
}

/// The outcome of a check.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// Parsed entries in file order (a later duplicate id replaces the earlier entry in place).
    pub entries: Vec<HelpEntry>,
    pub glossary: Glossary,
}

impl Report {
    pub fn entry(&self, id: &str) -> Option<&HelpEntry> {
        self.entries.iter().find(|e| e.front.id == id)
    }
}

/// The required H2 headings of a section entry, in order (PRD 4.2).
pub const SECTION_HEADINGS: [&str; 7] = [
    "What it is",
    "What you'll hear",
    "Try this",
    "The controls",
    "Beyond this synth",
    "Where you've heard it",
    "Related",
];

/// Short control entries lead each paragraph with one of these (PRD 4.2).
pub const CONTROL_LEADS: [&str; 3] = ["**What it does.**", "**Range.**", "**Tip.**"];

/// Minimum content for "Beyond this synth" per entry, from the table in PRD 4.3 (case-insensitive).
pub const REQUIRED_BEYOND: &[(&str, &[&str])] = &[
    ("oscillators", &["wavetable", "FM", "additive", "granular", "unison", "hard sync", "anti-aliasing"]),
    ("mixer", &["filter", "drive"]),
    ("filter", &["Moog", "24 dB", "state-variable", "self-oscillat"]),
    ("envelopes", &["multi-stage", "MSEG", "curve", "loop"]),
    ("lfo", &["mod matrix", "audio-rate", "macro"]),
    ("voicing", &["paraphonic", "MPE", "arpeggiator"]),
    ("effects", &["chorus", "phaser", "compressor", "reorder"]),
    ("master", &["oversampling"]),
    ("keyboard", &["aftertouch", "MPE", "MIDI"]),
    ("composition", &["automation", "quantise", "step sequencer", "MIDI export"]),
];

/// The keywords "Beyond this synth" must mention for a section entry.
pub fn required_beyond(id: &str) -> &'static [&'static str] {
    REQUIRED_BEYOND.iter().find(|(k, _)| *k == id).map_or(&[], |(_, kws)| kws)
}

/// Diagram names the drawer can render (T4.5). Keep in step with the help diagrams.
pub const DIAGRAMS: [&str; 6] = ["harmonics", "adsr", "lfo-target", "beating", "unison", "filter-sweep"];

/// An American spelling, matched case-insensitively at a word start: one of `stems`, then (when
/// `ends` is given) one of `ends` and a word boundary.
struct Spelling {
    stems: &'static [&'static str],
    ends: Option<&'static [&'static str]>,
    hint: &'static str,
}

const WHOLE: Option<&[&str]> = Some(&[""]);

/// American spellings that must not appear (plain British English, PRD 4.4).
const AMERICAN: &[Spelling] = &[
    Spelling { stems: &["color"], ends: Some(&["", "s", "ed", "ing"]), hint: "color → colour" },
    Spelling { stems: &["behavior"], ends: None, hint: "behavior → behaviour" },
    Spelling { stems: &["center"], ends: Some(&["", "s", "ed", "ing"]), hint: "center → centre" },
    Spelling { stems: &["analyz"], ends: None, hint: "analyze → analyse" },
    Spelling { stems: &["synthesizer"], ends: None, hint: "synthesizer → synthesiser" },
    Spelling {
        stems: &["model"], ends: Some(&["ing", "ed"]), hint: "modeling/modeled → modelling/modelled"
    },
    Spelling { stems: &["label"], ends: Some(&["ed", "ing"]), hint: "labeled → labelled" },
    Spelling { stems: &["neighbor"], ends: None, hint: "neighbor → neighbour" },
    Spelling { stems: &["favorite"], ends: None, hint: "favorite → favourite" },
    Spelling { stems: &["flavor"], ends: None, hint: "flavor → flavour" },
    Spelling {
        stems: &["organiz", "realiz", "recogniz", "optimiz", "summariz", "normaliz"],
        ends: None,
        hint: "-ize → -ise",
    },
    Spelling { stems: &["gray"], ends: WHOLE, hint: "gray → grey" },
    Spelling {
        stems: &[
            "sound like it's gonna",
            "sounds like it's gonna",
            "sound like it’s gonna",
            "sounds like it’s gonna",
        ],
        ends: WHOLE,
        hint: "informal wording",
    },
];

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl Spelling {
    fn found_in(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        (0..bytes.len()).any(|p| {
            lower.is_char_boundary(p)
                && (p == 0 || !is_word_byte(bytes[p - 1]))
                && self.stems.iter().any(|stem| {
                    let Some(rest) = lower[p..].strip_prefix(stem) else { return false };
                    self.ends.is_none_or(|ends| {
                        ends.iter().any(|end| {
                            rest.strip_prefix(end)
                                .is_some_and(|after| !after.bytes().next().is_some_and(is_word_byte))
                        })
                    })
                })
        })
    }
}

/// `’` read as `'`, so headings match whichever apostrophe the writer typed.
fn plain_apostrophes(s: &str) -> String {
    s.replace('’', "'")
}

/// The blocks under the last H2 called `heading`, up to the next H2.
fn blocks_under<'a>(blocks: &'a [Block], heading: &str) -> Vec<&'a Block> {
    let mut out = Vec::new();
    let mut inside = false;
    for b in blocks {
        match b {
            Block::Heading { level: 2, text } => {
                inside = plain_apostrophes(text) == heading;
                if inside {
                    out.clear();
                }
            }
            _ if inside => out.push(b),
            _ => {}
        }
    }
    out
}

fn describe(value: &TryValue) -> String {
    match value {
        TryValue::Number(n) => n.to_string(),
        TryValue::Text(s) => s.clone(),
        TryValue::Bool(b) => b.to_string(),
    }
}

fn check_try_this_value(def: &ParamDef, value: &TryValue) -> Option<String> {
    match def.kind {
        ParamKind::Continuous(c) => match value {
            TryValue::Number(n) if n.is_finite() => {
                (*n < c.min || *n > c.max).then(|| format!("{}={} is outside {}…{}", def.id, n, c.min, c.max))
            }
            _ => Some(format!("{} needs a number", def.id)),
        },
        ParamKind::Bool { .. } => {
            (!matches!(value, TryValue::Bool(_))).then(|| format!("{} needs true or false", def.id))
        }
        ParamKind::Enum { options, .. } => {
            let ok = matches!(value, TryValue::Text(s) if options.iter().any(|o| o.value == s));
            (!ok).then(|| {
                let all: Vec<&str> = options.iter().map(|o| o.value).collect();
                format!("{}=\"{}\" is not one of {}", def.id, describe(value), all.join(", "))
            })
        }
    }
}

fn where_of(entry: &HelpEntry) -> String {
    format!("{}/{}.md", entry.front.kind.dir(), entry.front.id)
}

/// Parses `glossary.yml` and warns about over-long definitions.
fn read_glossary(raw: Option<&str>, errors: &mut Vec<String>, warnings: &mut Vec<String>) -> Glossary {
    let glossary = match raw.map(parse_glossary) {
        None => {
            errors.push("glossary.yml is missing".to_owned());
            Glossary::default()
        }
        Some(Ok(g)) => g,
        Some(Err(e)) => {
            errors.push(e);
            Glossary::default()
        }
    };
    for t in &glossary.terms {
        let len = t.definition.encode_utf16().count();
        if len > 180 {
            warnings.push(format!(
                "glossary \"{}\": definition is {len} characters; keep it to one line (≤ 180)",
                t.key
            ));
        }
    }
    glossary
}

/// Parses every entry, checking its folder, file name and id. Returns the entries in file order and
/// an index from id to position.
fn parse_files(files: &[ContentFile], errors: &mut Vec<String>) -> (Vec<HelpEntry>, HashMap<String, usize>) {
    let mut entries: Vec<HelpEntry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for f in files {
        let dir = f.path.split('/').next().unwrap_or_default();
        let file_name = f.path.rsplit('/').next().unwrap_or_default();
        let base = file_name.strip_suffix(".md").unwrap_or(file_name);
        let folder_kind = match dir {
            "sections" => EntryKind::Section,
            "controls" => EntryKind::Control,
            _ => {
                errors.push(format!("{}: Markdown files must live in sections/ or controls/", f.path));
                continue;
            }
        };
        let e = match parse_entry(&f.raw, &f.path) {
            Ok(e) => e,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        if e.front.id != base {
            errors.push(format!(
                "{}: front-matter id \"{}\" must match the file name \"{base}\"",
                f.path, e.front.id
            ));
        }
        if e.front.kind != folder_kind {
            errors.push(format!(
                "{}: kind \"{}\" does not match its folder ({dir})",
                f.path,
                e.front.kind.id()
            ));
        }
        if let Some(&at) = index.get(&e.front.id) {
            errors.push(format!("{}: duplicate entry id \"{}\"", f.path, e.front.id));
            entries[at] = e;
        } else {
            index.insert(e.front.id.clone(), entries.len());
            entries.push(e);
        }
    }
    (entries, index)
}

/// Parses every file and the glossary, then checks coverage, links, templates and writing rules.
pub fn validate_content(input: &ContentInput) -> Report {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let glossary = read_glossary(input.glossary.as_deref(), &mut errors, &mut warnings);
    let (entries, index) = parse_files(&input.files, &mut errors);
    let kind_of = |id: &str| index.get(id).map(|&i| entries[i].front.kind);

    // every registry id has an entry; no entries without a registry id
    for id in &input.section_help_ids {
        if kind_of(id) != Some(EntryKind::Section) {
            errors.push(format!("missing section entry: content/help/sections/{id}.md"));
        }
    }
    for id in &input.control_help_ids {
        if kind_of(id) != Some(EntryKind::Control) {
            errors.push(format!("missing control entry: content/help/controls/{id}.md"));
        }
    }
    let known: HashSet<&str> =
        input.section_help_ids.iter().chain(&input.control_help_ids).copied().collect();
    for e in &entries {
        if !known.contains(e.front.id.as_str()) {
            errors.push(format!(
                "{}: no control or section in the registry uses this help id (orphan)",
                where_of(e)
            ));
        }
    }

    let presets: HashSet<&str> = input.preset_ids.iter().map(String::as_str).collect();
    let mut used_terms = BTreeSet::new();

    for e in &entries {
        let fm = &e.front;
        let place = where_of(e);

        for r in &fm.related {
            if !index.contains_key(r) {
                errors.push(format!("{place}: related entry \"{r}\" does not exist"));
            }
        }
        for p in &fm.presets {
            if !presets.contains(p.as_str()) {
                errors.push(format!("{place}: preset \"{p}\" does not exist"));
            }
        }

        check_links(e, &place, &index, &glossary, &mut used_terms, &mut errors);
        check_try_this(e, &place, input.params, &mut errors);

        let prose = prose_text(&e.blocks);
        let words = word_count(&prose);
        if words < 15 {
            errors.push(format!("{place}: only {words} words; write the entry"));
        }

        match fm.kind {
            EntryKind::Section => check_section(e, &place, words, &mut errors, &mut warnings),
            EntryKind::Control => check_control(e, &place, words, &mut errors, &mut warnings),
        }

        for rule in AMERICAN {
            if rule.found_in(&e.body) || rule.found_in(&fm.title) {
                errors.push(format!("{place}: American spelling ({})", rule.hint));
            }
        }

        if words >= 40 {
            let grade = flesch_kincaid_grade(&prose);
            if grade > 9.0 {
                warnings.push(format!("{place}: reading level grade {grade:.1} (aim for ≤ 9)"));
            }
        }
    }

    for t in &glossary.terms {
        if !used_terms.contains(&t.key) {
            warnings.push(format!("glossary \"{}\" is never linked from any entry", t.key));
        }
    }

    Report { errors, warnings, entries, glossary }
}

/// Links may only point at existing entries (`help:`) and glossary terms (`term:`).
fn check_links(
    e: &HelpEntry,
    place: &str,
    index: &HashMap<String, usize>,
    glossary: &Glossary,
    used_terms: &mut BTreeSet<String>,
    errors: &mut Vec<String>,
) {
    for link in collect_links(&e.blocks) {
        let (scheme, target) = link.href.split_once(':').unwrap_or((link.href.as_str(), link.href.as_str()));
        match scheme {
            "help" if !index.contains_key(target) => {
                errors.push(format!("{place}: link to missing entry \"{target}\" (\"{}\")", link.text));
            }
            "term" => {
                used_terms.insert(target.to_owned());
                if glossary.get(target).is_none() {
                    errors.push(format!(
                        "{place}: link to unknown glossary term \"{target}\" (\"{}\")",
                        link.text
                    ));
                }
            }
            "help" => {}
            _ => errors.push(format!(
                "{place}: only help: and term: links are allowed (found \"{}\"); no external links",
                link.href
            )),
        }
    }

    for b in &e.blocks {
        if let Block::Diagram { name } = b
            && !DIAGRAMS.contains(&name.as_str())
        {
            errors.push(format!("{place}: unknown diagram \"{name}\" (known: {})", DIAGRAMS.join(", ")));
        }
    }
}

/// "Try this" experiments must set real patch parameters to valid values.
fn check_try_this(e: &HelpEntry, place: &str, params: &[ParamDef], errors: &mut Vec<String>) {
    for (i, t) in e.front.try_this.iter().enumerate() {
        let n = i + 1;
        for (pid, value) in &t.patch {
            match params.iter().find(|d| d.id == pid) {
                None => errors.push(format!("{place}: tryThis #{n} sets unknown parameter \"{pid}\"")),
                Some(def) if def.scope != ParamScope::Patch => {
                    errors
                        .push(format!("{place}: tryThis #{n} sets \"{pid}\", which is not part of a patch"));
                }
                Some(def) => {
                    if let Some(problem) = check_try_this_value(def, value) {
                        errors.push(format!("{place}: tryThis #{n}: {problem}"));
                    }
                }
            }
        }
        if t.patch.is_empty() {
            errors.push(format!("{place}: tryThis #{n} changes nothing"));
        }
    }
}

/// The control template: three lead-ins, no headings, 30 to 80 words.
fn check_control(
    e: &HelpEntry,
    place: &str,
    words: usize,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let missing: Vec<&str> = CONTROL_LEADS.iter().copied().filter(|l| !e.body.contains(l)).collect();
    if !missing.is_empty() {
        errors.push(format!(
            "{place}: control entries need paragraphs starting {}; missing {}",
            CONTROL_LEADS.join(" "),
            missing.join(" ")
        ));
    }
    if e.blocks.iter().any(|b| matches!(b, Block::Heading { .. })) {
        warnings.push(format!("{place}: control entries are short and should not have headings"));
    }
    if !(30..=80).contains(&words) {
        warnings.push(format!("{place}: {words} words (target 30–80)"));
    }
}

/// The section template (PRD 4.2) and its "Beyond this synth" minimum (PRD 4.3).
fn check_section(
    e: &HelpEntry,
    place: &str,
    words: usize,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let heads: Vec<String> = e
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading { level: 2, text } => Some(plain_apostrophes(text)),
            _ => None,
        })
        .collect();
    let missing: Vec<String> = SECTION_HEADINGS
        .iter()
        .filter(|h| !heads.iter().any(|x| x == *h))
        .map(|h| format!("\"## {h}\""))
        .collect();
    if !missing.is_empty() {
        errors.push(format!("{place}: missing required heading(s): {}", missing.join(", ")));
    } else if !heads.iter().map(String::as_str).filter(|h| SECTION_HEADINGS.contains(h)).eq(SECTION_HEADINGS)
    {
        errors.push(format!("{place}: headings must appear in this order: {}", SECTION_HEADINGS.join(" → ")));
    }

    let beyond = blocks_under(&e.blocks, "Beyond this synth")
        .into_iter()
        .map(|b| if matches!(b, Block::Heading { .. }) { String::new() } else { block_text(b) })
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    for kw in required_beyond(&e.front.id) {
        if !beyond.contains(&kw.to_lowercase()) {
            errors.push(format!("{place}: \"Beyond this synth\" must mention \"{kw}\" (PRD §4.3)"));
        }
    }
    let n = e.front.try_this.len();
    if !(2..=3).contains(&n) {
        warnings
            .push(format!("{place}: has {n} \"Try this\" experiments; the template asks for two or three"));
    }
    if !(150..=400).contains(&words) {
        warnings.push(format!("{place}: {words} words (target 150–400)"));
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::test_fixtures::{
        GLOSSARY, SectionOver, control_stub, section_stub, stub_content, with_file, without_file,
    };

    fn errors_for(input: &ContentInput) -> Vec<String> {
        validate_content(input).errors
    }

    fn has(errors: &[String], text: &str) -> bool {
        errors.iter().any(|e| e.contains(text))
    }

    fn with(file: ContentFile) -> Vec<String> {
        errors_for(&with_file(stub_content(), file))
    }

    fn raw(path: &str, raw: &str) -> ContentFile {
        ContentFile { path: path.to_owned(), raw: raw.to_owned() }
    }

    fn control_front(front: &str) -> ContentFile {
        control_stub("filter-cutoff", None, Some(front))
    }

    fn section(over: SectionOver<'_>) -> ContentFile {
        section_stub("filter", over)
    }

    // stub content for every help id

    #[test]
    fn stub_content_passes_with_no_errors() {
        let input = stub_content();
        let r = validate_content(&input);
        assert_eq!(r.errors, Vec::<String>::new());
        assert_eq!(r.entries.len(), input.files.len());
    }

    // coverage

    #[test]
    fn fails_when_a_control_has_no_entry_naming_the_file_to_write() {
        let e = errors_for(&without_file(stub_content(), "controls/filter-cutoff.md"));
        assert!(e.contains(&"missing control entry: content/help/controls/filter-cutoff.md".to_owned()));
    }

    #[test]
    fn fails_when_a_section_has_no_entry() {
        let e = errors_for(&without_file(stub_content(), "sections/filter.md"));
        assert!(has(&e, "missing section entry: content/help/sections/filter.md"));
    }

    #[test]
    fn fails_on_an_orphan_entry() {
        let e = with(control_stub("not-a-control", None, None));
        assert!(has(
            &e,
            "controls/not-a-control.md: no control or section in the registry uses this help id"
        ));
    }

    #[test]
    fn fails_when_a_file_is_in_the_wrong_place() {
        assert!(has(&with(raw("misc/x.md", "---\nid: x\n---\n")), "must live in sections/ or controls/"));
    }

    // front-matter

    #[test]
    fn reports_a_missing_or_malformed_block_clearly() {
        let path = "controls/filter-cutoff.md";
        assert!(has(&with(raw(path, "no front matter")), "controls/filter-cutoff.md: missing front-matter"));
        assert!(has(&with(raw(path, "---\nid: [oops\n---\nbody")), "not valid YAML"));
        assert!(has(&with(control_front("id: filter-cutoff\nkind: control")), "invalid front-matter (title"));
        assert!(has(
            &with(control_front("id: filter-cutoff\ntitle: x\nkind: gadget")),
            "invalid front-matter (kind"
        ));
    }

    #[test]
    fn requires_the_id_to_match_the_file_and_the_kind_the_folder() {
        assert!(has(
            &with(control_front("id: filter-resonance\ntitle: x\nkind: control")),
            "must match the file name"
        ));
        assert!(has(
            &with(control_front("id: filter-cutoff\ntitle: x\nkind: section")),
            "does not match its folder"
        ));
    }

    // links

    fn with_body(body: &str, fm: &str) -> Vec<String> {
        let body = format!("**What it does.** {body}\n\n**Range.** Wide.\n\n**Tip.** Try it.");
        let front = format!("id: filter-cutoff\ntitle: x\nkind: control\n{fm}");
        with(control_stub("filter-cutoff", Some(&body), Some(&front)))
    }

    #[test]
    fn catches_a_related_id_that_does_not_exist() {
        assert!(has(&with_body("text", "related: [ghost]"), "related entry \"ghost\" does not exist"));
    }

    #[test]
    fn catches_links_to_missing_entries_and_glossary_terms() {
        assert!(has(&with_body("See [x](help:ghost).", ""), "link to missing entry \"ghost\""));
        assert!(has(&with_body("A [thing](term:nonsense).", ""), "unknown glossary term \"nonsense\""));
    }

    #[test]
    fn accepts_links_that_resolve() {
        let body = "See [res](help:filter-resonance) for the boost at the cutoff, and a [harmonic](term:harmonic) for the pieces of the sound that it removes first.";
        assert_eq!(with_body(body, ""), Vec::<String>::new());
    }

    #[test]
    fn refuses_external_links() {
        assert!(has(&with_body("Visit [site](https://example.com).", ""), "no external links"));
    }

    #[test]
    fn catches_a_preset_that_does_not_exist() {
        assert!(has(
            &with_body("text", "presets: [no-such-preset]"),
            "preset \"no-such-preset\" does not exist"
        ));
    }

    #[test]
    fn catches_an_unknown_diagram() {
        let bad =
            section(SectionOver { extra_body: Some("::diagram{name=\"nope\"}"), ..SectionOver::default() });
        assert!(has(&with(bad), "unknown diagram \"nope\""));
        let good = section(SectionOver {
            extra_body: Some("::diagram{name=\"harmonics\"}"),
            ..SectionOver::default()
        });
        assert_eq!(with(good), Vec::<String>::new());
    }

    // section template (PRD 4.2)

    #[test]
    fn requires_every_heading_naming_the_missing_one() {
        for h in ["What it is", "Beyond this synth", "Where you've heard it"] {
            let e = with(section(SectionOver { skip_heading: Some(h), ..SectionOver::default() }));
            assert!(has(&e, &format!("\"## {h}\"")), "{h}");
        }
    }

    #[test]
    fn requires_headings_in_order() {
        let body: String = SECTION_HEADINGS.iter().rev().fold(String::new(), |mut out, h| {
            let _ = write!(out, "## {h}\n\nSome words here.\n");
            out
        });
        let front = "id: filter\ntitle: Filter\nkind: section";
        let e = with(raw("sections/filter.md", &format!("---\n{front}\n---\n{body}")));
        assert!(has(&e, "headings must appear in this order"));
    }

    #[test]
    fn requires_beyond_this_synth_to_cover_the_minimum() {
        let e = with(section(SectionOver {
            beyond: Some("Some filters are fancier."),
            ..SectionOver::default()
        }));
        assert!(has(&e, "\"Beyond this synth\" must mention \"Moog\""));
        assert!(has(&e, "must mention \"24 dB\""));
    }

    #[test]
    fn matches_keywords_case_insensitively() {
        let beyond = "MOOG ladder, 24 DB slopes, State-Variable designs, self-oscillation.";
        assert_eq!(
            with(section(SectionOver { beyond: Some(beyond), ..SectionOver::default() })),
            Vec::<String>::new()
        );
    }

    // control template

    #[test]
    fn requires_the_three_lead_ins() {
        let e =
            with(control_stub("filter-cutoff", Some("**What it does.** Something.\n\n**Tip.** Try."), None));
        assert!(has(&e, "missing **Range.**"));
    }

    // "Try this" experiments

    fn try_with(patch: &str) -> Vec<String> {
        let front = format!(
            "id: filter\ntitle: Filter\nkind: section\ntryThis:\n  - title: T\n    description: D\n    patch: {patch}"
        );
        with(section(SectionOver { front_matter: Some(&front), ..SectionOver::default() }))
    }

    #[test]
    fn accepts_valid_parameter_changes() {
        assert_eq!(
            try_with("{ filter-cutoff: 300, filter-type: bandpass, lfo-sync: true }"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn rejects_unknown_params_out_of_range_numbers_bad_options_and_wrong_types() {
        assert!(has(&try_with("{ bogus: 1 }"), "unknown parameter \"bogus\""));
        assert!(has(&try_with("{ filter-cutoff: 5 }"), "filter-cutoff=5 is outside 20…20000"));
        assert!(has(
            &try_with("{ filter-type: comb }"),
            "filter-type=\"comb\" is not one of lowpass, highpass, bandpass, notch"
        ));
        assert!(has(&try_with("{ lfo-sync: yes please }"), "lfo-sync needs true or false"));
        assert!(has(&try_with("{ filter-cutoff: loud }"), "filter-cutoff needs a number"));
    }

    #[test]
    fn rejects_settings_outside_a_patch_and_empty_experiments() {
        assert!(has(&try_with("{ master-volume: -6 }"), "\"master-volume\", which is not part of a patch"));
        assert!(has(&try_with("{}"), "changes nothing"));
    }

    // writing standards

    #[test]
    fn rejects_american_spellings_naming_the_british_form() {
        let body = "**What it does.** Changes the color and behavior of the synthesizer.\n\n**Range.** Wide.\n\n**Tip.** Analyze it.";
        let e = with(control_stub("filter-cutoff", Some(body), None));
        for hint in
            ["color → colour", "behavior → behaviour", "synthesizer → synthesiser", "analyze → analyse"]
        {
            assert!(has(&e, hint), "{hint}");
        }
    }

    #[test]
    fn accepts_british_spellings() {
        let body = "**What it does.** Changes the colour and behaviour of the synthesiser.\n\n**Range.** Wide.\n\n**Tip.** Analyse it.";
        assert_eq!(with(control_stub("filter-cutoff", Some(body), None)), Vec::<String>::new());
    }

    #[test]
    fn american_spelling_rules_respect_word_boundaries() {
        let found =
            |text: &str| AMERICAN.iter().filter(|r| r.found_in(text)).map(|r| r.hint).collect::<Vec<_>>();
        assert_eq!(
            found("Colored, CENTERING, labeling, modeled, grayscale"),
            [
                "color → colour",
                "center → centre",
                "modeling/modeled → modelling/modelled",
                "labeled → labelled"
            ]
        );
        assert!(found("discolor multicolored model label gray-blue").contains(&"gray → grey"));
        assert_eq!(found("discolor multicolored model label"), Vec::<&str>::new());
        assert_eq!(found("It sounds like it’s gonna"), ["informal wording"]);
        assert_eq!(found("Normalizing realized"), ["-ize → -ise"]);
    }

    #[test]
    fn requires_a_glossary_and_flags_an_empty_entry() {
        let input = ContentInput { glossary: None, ..stub_content() };
        assert!(errors_for(&input).contains(&"glossary.yml is missing".to_owned()));
        assert!(has(
            &with(control_stub("filter-cutoff", Some("**What it does.**"), None)),
            "write the entry"
        ));
    }

    // warnings do not fail the build

    #[test]
    fn warns_about_length_reading_level_and_unused_glossary_terms() {
        let dense = "**What it does.** Notwithstanding considerable disagreement regarding electromagnetic interference, characteristically sophisticated instrumentation necessitates comprehensive calibration procedures across heterogeneous configurations, notwithstanding unprecedented technological complexity.\n\n**Range.** Characteristically unpredictable, notwithstanding considerable experimental investigation.\n\n**Tip.** Systematically experiment with extraordinarily comprehensive instrumentation, notwithstanding considerable organisational difficulties.";
        let glossary = format!("{GLOSSARY}unused:\n  term: Unused\n  definition: Never linked.\n");
        let input = ContentInput { glossary: Some(glossary), ..stub_content() };
        let r = validate_content(&with_file(input, control_stub("filter-cutoff", Some(dense), None)));
        assert_eq!(r.errors, Vec::<String>::new());
        assert!(r.warnings.iter().any(|w| w.contains("reading level")));
        assert!(r.warnings.iter().any(|w| w.contains("glossary \"unused\" is never linked")));
    }

    #[test]
    fn warns_without_failing_when_a_control_entry_is_outside_the_word_target() {
        let short = "**What it does.** Moves the sound about a bit.\n\n**Range.** Low to high.\n\n**Tip.** Play with it.";
        let r =
            validate_content(&with_file(stub_content(), control_stub("filter-cutoff", Some(short), None)));
        assert_eq!(r.errors, Vec::<String>::new());
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("controls/filter-cutoff.md") && w.contains("words (target 30–80)"))
        );
    }
}
