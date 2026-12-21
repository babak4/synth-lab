//! The help entry and glossary model (ports `src/content/schema.ts`): YAML front-matter checked
//! with the same rules as the zod schemas, and a parsed Markdown body.
//!
//! The YAML is read into a `serde_yaml_ng::Value` and checked by hand rather than derived with
//! serde, so every problem is reported at once with a zod-like path (`tryThis.0.title: Required`).

use std::fmt::Write as _;

use serde_yaml_ng::{Mapping, Value};

use crate::markdown::{Block, parse_markdown};

/// Whether an entry is a long section entry or a short control entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Section,
    Control,
}

impl EntryKind {
    /// The front-matter spelling.
    pub const fn id(self) -> &'static str {
        match self {
            EntryKind::Section => "section",
            EntryKind::Control => "control",
        }
    }

    /// The folder under `content/help/` that holds entries of this kind.
    pub const fn dir(self) -> &'static str {
        match self {
            EntryKind::Section => "sections",
            EntryKind::Control => "controls",
        }
    }
}

/// A value a "Try this" experiment sets. Checked against the registry by the validator.
#[derive(Debug, Clone, PartialEq)]
pub enum TryValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

/// One "Try this" experiment.
#[derive(Debug, Clone, PartialEq)]
pub struct TryThis {
    pub title: String,
    /// One or two sentences: what to do and what to listen for.
    pub description: String,
    /// Parameters to change, by registry id, in file order. Everything else is left as it is.
    pub patch: Vec<(String, TryValue)>,
    /// MIDI note to play so the effect can be heard straight away.
    pub note: Option<u8>,
}

impl TryThis {
    /// The experiment's changes as registry values. Unknown ids and values of the wrong type are
    /// left out; the validator reports them.
    pub fn changes(&self) -> Vec<(synth_core::params::ParamId, synth_core::params::ParamValue)> {
        use synth_core::contracts::patch::value_from_json;
        use synth_core::params::ParamId;
        self.patch
            .iter()
            .filter_map(|(id, value)| {
                let id = ParamId::from_id(id)?;
                let json = match value {
                    TryValue::Number(n) => serde_json::json!(n),
                    TryValue::Text(s) => serde_json::json!(s),
                    TryValue::Bool(b) => serde_json::json!(b),
                };
                value_from_json(id, &json).ok().map(|v| (id, v))
            })
            .collect()
    }
}

/// The validated front-matter of a help entry.
#[derive(Debug, Clone, PartialEq)]
pub struct FrontMatter {
    pub id: String,
    pub title: String,
    pub kind: EntryKind,
    pub related: Vec<String>,
    pub presets: Vec<String>,
    pub try_this: Vec<TryThis>,
}

/// A parsed help entry.
#[derive(Debug, Clone, PartialEq)]
pub struct HelpEntry {
    pub front: FrontMatter,
    /// Source Markdown without the front-matter, trimmed.
    pub body: String,
    pub blocks: Vec<Block>,
}

/// One glossary term.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryTerm {
    pub key: String,
    pub term: String,
    pub definition: String,
}

/// The glossary, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glossary {
    pub terms: Vec<GlossaryTerm>,
}

impl Glossary {
    pub fn get(&self, key: &str) -> Option<&GlossaryTerm> {
        self.terms.iter().find(|t| t.key == key)
    }

    pub fn len(&self) -> usize {
        self.terms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}

// ── zod-like checking ───────────────────────────────────────────────────────────────────────

/// Collects problems with their paths, like zod's issue list.
#[derive(Default)]
struct Issues(Vec<String>);

impl Issues {
    fn push(&mut self, path: &str, message: impl AsRef<str>) {
        let path = if path.is_empty() { "(root)" } else { path };
        self.0.push(format!("{path}: {}", message.as_ref()));
    }

    fn joined(&self) -> String {
        self.0.join("; ")
    }
}

fn type_name(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Sequence(_)) => "array",
        Some(Value::Mapping(_) | Value::Tagged(_)) => "object",
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_owned() } else { format!("{path}.{key}") }
}

/// A mapping key as JavaScript sees it once YAML becomes an object.
fn key_string(key: &Value) -> String {
    match key {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        _ => "[object]".to_owned(),
    }
}

fn expected(issues: &mut Issues, path: &str, want: &str, got: Option<&Value>) {
    if got.is_none() {
        issues.push(path, "Required");
    } else {
        issues.push(path, format!("Expected {want}, received {}", type_name(got)));
    }
}

fn object<'a>(issues: &mut Issues, path: &str, v: Option<&'a Value>) -> Option<&'a Mapping> {
    match v {
        Some(Value::Mapping(m)) => Some(m),
        other => {
            expected(issues, path, "object", other);
            None
        }
    }
}

/// `z.string()`, with `.min(1)` when `non_empty`.
fn string(issues: &mut Issues, path: &str, v: Option<&Value>, non_empty: bool) -> Option<String> {
    match v {
        Some(Value::String(s)) if non_empty && s.is_empty() => {
            issues.push(path, "String must contain at least 1 character(s)");
            None
        }
        Some(Value::String(s)) => Some(s.clone()),
        other => {
            expected(issues, path, "string", other);
            None
        }
    }
}

/// `z.string().regex(/^[a-z0-9-]+$/)`.
fn is_slug(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `z.array(item).default([])`.
fn array<T>(
    issues: &mut Issues,
    path: &str,
    v: Option<&Value>,
    mut item: impl FnMut(&mut Issues, &str, &Value) -> Option<T>,
) -> Vec<T> {
    match v {
        None => Vec::new(),
        Some(Value::Sequence(items)) => items
            .iter()
            .enumerate()
            .filter_map(|(i, x)| item(issues, &join(path, &i.to_string()), x))
            .collect(),
        other => {
            expected(issues, path, "array", other);
            Vec::new()
        }
    }
}

fn try_value(issues: &mut Issues, path: &str, v: &Value) -> Option<TryValue> {
    match v {
        Value::Number(n) => n.as_f64().map(TryValue::Number),
        Value::String(s) => Some(TryValue::Text(s.clone())),
        Value::Bool(b) => Some(TryValue::Bool(*b)),
        _ => {
            issues.push(path, "Invalid input");
            None
        }
    }
}

fn note(issues: &mut Issues, path: &str, v: Option<&Value>) -> Option<u8> {
    let n = match v {
        None => return None,
        Some(Value::Number(n)) => n.as_f64()?,
        other => {
            expected(issues, path, "number", other);
            return None;
        }
    };
    if n.fract() != 0.0 {
        issues.push(path, "Expected integer, received float");
    } else if !(0.0..=127.0).contains(&n) {
        issues.push(path, "Number must be between 0 and 127");
    } else {
        return Some(n as u8);
    }
    None
}

fn try_this(issues: &mut Issues, path: &str, v: &Value) -> Option<TryThis> {
    let m = object(issues, path, Some(v))?;
    let title = string(issues, &join(path, "title"), m.get("title"), true);
    let description = string(issues, &join(path, "description"), m.get("description"), true);
    let patch_path = join(path, "patch");
    let changes = object(issues, &patch_path, m.get("patch")).map(|p| {
        p.iter()
            .filter_map(|(k, v)| {
                let key = key_string(k);
                try_value(issues, &join(&patch_path, &key), v).map(|v| (key, v))
            })
            .collect()
    });
    let note = note(issues, &join(path, "note"), m.get("note"));
    Some(TryThis { title: title?, description: description?, patch: changes?, note })
}

fn front_matter(issues: &mut Issues, v: &Value) -> Option<FrontMatter> {
    let m = object(issues, "", Some(v))?;
    let id = string(issues, "id", m.get("id"), false).filter(|id| {
        is_slug(id) || {
            issues.push("id", "id must be lower-case letters, digits and hyphens");
            false
        }
    });
    let title = string(issues, "title", m.get("title"), true);
    let kind = match m.get("kind") {
        Some(Value::String(s)) if s == "section" => Some(EntryKind::Section),
        Some(Value::String(s)) if s == "control" => Some(EntryKind::Control),
        Some(Value::String(s)) => {
            issues
                .push("kind", format!("Invalid enum value. Expected 'section' | 'control', received '{s}'"));
            None
        }
        other => {
            expected(issues, "kind", "'section' | 'control'", other);
            None
        }
    };
    let strings = |issues: &mut Issues, path: &str, v: &Value| string(issues, path, Some(v), false);
    let related = array(issues, "related", m.get("related"), strings);
    let presets = array(issues, "presets", m.get("presets"), strings);
    let try_this = array(issues, "tryThis", m.get("tryThis"), try_this);
    Some(FrontMatter { id: id?, title: title?, kind: kind?, related, presets, try_this })
}

/// Splits `raw` into the YAML between the opening and closing `---` lines and the rest, as the TS
/// regex `^---\r?\n([\s\S]*?)\r?\n---\r?\n?([\s\S]*)$` does.
fn split_front(raw: &str) -> Option<(&str, &str)> {
    let start = raw.strip_prefix("---\r\n").or_else(|| raw.strip_prefix("---\n"))?;
    let offset = raw.len() - start.len();
    (offset..raw.len()).filter(|&k| raw.is_char_boundary(k)).find_map(|k| {
        let rest = &raw[k..];
        let after = rest.strip_prefix("\r\n---").or_else(|| rest.strip_prefix("\n---"))?;
        let after = after.strip_prefix('\r').unwrap_or(after);
        let after = after.strip_prefix('\n').unwrap_or(after);
        Some((&raw[offset..k], after))
    })
}

fn first_line(e: &impl std::fmt::Display) -> String {
    e.to_string().lines().next().unwrap_or_default().to_owned()
}

/// Splits a file into validated front-matter and a parsed body. `source` names the file in errors.
pub fn parse_entry(raw: &str, source: &str) -> Result<HelpEntry, String> {
    let Some((yaml, body)) = split_front(raw) else {
        return Err(format!("{source}: missing front-matter (--- … ---)"));
    };
    let data: Value = serde_yaml_ng::from_str(yaml)
        .map_err(|e| format!("{source}: front-matter is not valid YAML ({})", first_line(&e)))?;
    let mut issues = Issues::default();
    match front_matter(&mut issues, &data) {
        Some(front) if issues.0.is_empty() => {
            let body = body.trim().to_owned();
            let blocks = parse_markdown(&body);
            Ok(HelpEntry { front, body, blocks })
        }
        _ => Err(format!("{source}: invalid front-matter ({})", issues.joined())),
    }
}

/// Parses and checks `glossary.yml`: a map of slug keys to `{ term, definition }`.
pub fn parse_glossary(raw: &str) -> Result<Glossary, String> {
    let data: Value = serde_yaml_ng::from_str(raw)
        .map_err(|e| format!("glossary.yml is not valid YAML ({})", first_line(&e)))?;
    let mut issues = Issues::default();
    let mut terms = Vec::new();
    if let Some(m) = object(&mut issues, "", Some(&data)) {
        for (k, v) in m {
            let key = key_string(k);
            if !is_slug(&key) {
                issues.push(&key, "Invalid");
            }
            let Some(entry) = object(&mut issues, &key, Some(v)) else { continue };
            let term = string(&mut issues, &join(&key, "term"), entry.get("term"), true);
            let definition = string(&mut issues, &join(&key, "definition"), entry.get("definition"), true);
            if let (Some(term), Some(definition)) = (term, definition) {
                terms.push(GlossaryTerm { key, term, definition });
            }
        }
    }
    if issues.0.is_empty() {
        Ok(Glossary { terms })
    } else {
        let mut msg = String::from("glossary.yml: ");
        let _ = write!(msg, "{}", issues.joined());
        Err(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_matter_and_body() {
        let raw = "---\nid: filter\ntitle: Filter\nkind: section\ntryThis:\n  - title: T\n    description: D\n    patch: { filter-cutoff: 300, filter-type: bandpass, lfo-sync: true }\n    note: 48\n---\n\n## What it is\n\nText.\n";
        let e = parse_entry(raw, "sections/filter.md").unwrap();
        assert_eq!(e.front.id, "filter");
        assert_eq!(e.front.kind, EntryKind::Section);
        assert_eq!(e.front.related, Vec::<String>::new());
        let t = &e.front.try_this[0];
        assert_eq!(t.note, Some(48));
        assert_eq!(
            t.patch,
            vec![
                ("filter-cutoff".to_owned(), TryValue::Number(300.0)),
                ("filter-type".to_owned(), TryValue::Text("bandpass".to_owned())),
                ("lfo-sync".to_owned(), TryValue::Bool(true)),
            ]
        );
        assert_eq!(e.body, "## What it is\n\nText.");
        assert_eq!(e.blocks.len(), 2);
    }

    #[test]
    fn reports_every_front_matter_problem_with_its_path() {
        let err =
            parse_entry("---\nid: Bad Id\nkind: gadget\ntryThis:\n  - title: ''\n---\n", "x.md").unwrap_err();
        assert!(err.starts_with("x.md: invalid front-matter ("), "{err}");
        for part in [
            "id: id must be lower-case",
            "title: Required",
            "kind: Invalid enum value",
            "tryThis.0.title: String must contain",
            "tryThis.0.patch: Required",
        ] {
            assert!(err.contains(part), "{part} in {err}");
        }
        assert!(parse_entry("---\n- a list\n---\n", "x.md").unwrap_err().contains("(root): Expected object"));
        assert!(parse_entry("---\nid: a\ntitle: t\nkind: control\ntryThis:\n  - {title: t, description: d, patch: {}, note: 200}\n---\n", "x.md").unwrap_err().contains("tryThis.0.note"));
    }

    #[test]
    fn needs_both_front_matter_fences() {
        assert!(parse_entry("no front matter", "a.md").unwrap_err().contains("a.md: missing front-matter"));
        assert!(parse_entry("---\nid: a\n", "a.md").is_err());
        assert!(parse_entry("---\r\nid: a\r\ntitle: A\r\nkind: control\r\n---\r\nbody", "a.md").is_ok());
    }

    #[test]
    fn parses_the_glossary_in_file_order() {
        let g = parse_glossary(
            "zeta:\n  term: Z\n  definition: Last letter.\nalpha:\n  term: A\n  definition: First.\n",
        )
        .unwrap();
        assert_eq!(g.terms.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["zeta", "alpha"]);
        assert_eq!(g.get("alpha").unwrap().term, "A");
        assert!(parse_glossary("Bad:\n  term: x\n  definition: y\n").is_err());
        assert!(parse_glossary("a:\n  term: x\n").unwrap_err().contains("a.definition: Required"));
        assert!(parse_glossary("a: [").unwrap_err().contains("not valid YAML"));
    }
}
