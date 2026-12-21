//! Reads `content/help/` from disk (ports `src/content/load.ts` and the file reading in
//! `scripts/check-content.ts`). The web app bundles the files; the desktop app reads them at start-up.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use synth_core::contracts::Preset;
use thiserror::Error;

use crate::schema::{Glossary, HelpEntry, parse_entry, parse_glossary};
use crate::validate::{ContentFile, ContentInput, Report, validate_content};

/// Why the help content or the presets could not be read.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("could not read {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("factory presets: {0}")]
    Presets(String),
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> LoadError + '_ {
    move |source| LoadError::Io { path: path.to_owned(), source }
}

/// The files under a `content/help/` folder.
#[derive(Debug, Clone, Default)]
pub struct ContentDir {
    /// Markdown files in `sections/` and `controls/`, sorted by name within each folder.
    pub files: Vec<ContentFile>,
    /// Other files in those folders (dot files aside), as paths relative to the root.
    pub strays: Vec<String>,
    /// `glossary.yml`, if present.
    pub glossary: Option<String>,
}

/// Reads the help folder at `root`. Missing sub-folders and a missing glossary are not I/O errors;
/// the validator reports them.
pub fn read_content_dir(root: &Path) -> Result<ContentDir, LoadError> {
    let mut out = ContentDir::default();
    for dir in ["sections", "controls"] {
        let full = root.join(dir);
        if !full.is_dir() {
            continue;
        }
        let mut names: Vec<String> = fs::read_dir(&full)
            .map_err(io_err(&full))?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()
            .map_err(io_err(&full))?;
        names.sort();
        for name in names {
            let path = format!("{dir}/{name}");
            if Path::new(&name).extension().is_some_and(|e| e == "md") {
                let file = full.join(&name);
                let raw = fs::read_to_string(&file).map_err(io_err(&file))?;
                out.files.push(ContentFile { path, raw });
            } else if !name.starts_with('.') {
                out.strays.push(path);
            }
        }
    }
    let glossary = root.join("glossary.yml");
    if glossary.is_file() {
        out.glossary = Some(fs::read_to_string(&glossary).map_err(io_err(&glossary))?);
    }
    Ok(out)
}

/// The ids of the presets in a factory presets JSON file (`src/presets/factory-presets.json`).
pub fn factory_preset_ids(json: &str) -> Result<Vec<String>, LoadError> {
    let presets: Vec<Preset> = serde_json::from_str(json).map_err(|e| LoadError::Presets(e.to_string()))?;
    presets
        .into_iter()
        .map(|p| p.validate().map(|()| p.id).map_err(|e| LoadError::Presets(e.to_string())))
        .collect()
}

/// The result of `cargo xtask check-content`: the validator's report plus stray files.
#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub report: Report,
    /// The report's errors followed by one per stray file.
    pub errors: Vec<String>,
}

/// Validates the help folder at `help_root` against the registry and the presets in `presets_json`.
pub fn check_dir(help_root: &Path, presets_json: &str) -> Result<CheckOutcome, LoadError> {
    let dir = read_content_dir(help_root)?;
    let input = ContentInput::new(dir.files, dir.glossary, factory_preset_ids(presets_json)?);
    let report = validate_content(&input);
    let errors = report
        .errors
        .iter()
        .cloned()
        .chain(dir.strays.iter().map(|p| format!("{p}: only .md files belong here")))
        .collect();
    Ok(CheckOutcome { report, errors })
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}

/// The help content the app shows: every entry that parses, and the glossary.
#[derive(Debug, Clone, Default)]
pub struct HelpContent {
    pub entries: Vec<HelpEntry>,
    pub glossary: Glossary,
}

impl HelpContent {
    /// Loads the help folder at `root`. Entries that do not parse are skipped (`check-content`
    /// fails the build on them), as the web loader does.
    pub fn load(root: &Path) -> Result<HelpContent, LoadError> {
        let dir = read_content_dir(root)?;
        let entries = dir.files.iter().filter_map(|f| parse_entry(&f.raw, &f.path).ok()).collect();
        let glossary = dir.glossary.as_deref().and_then(|g| parse_glossary(g).ok()).unwrap_or_default();
        Ok(HelpContent { entries, glossary })
    }

    /// The help content built into the binary from `content/help/` (plan R6: the bundle is
    /// self-contained).
    pub fn embedded() -> HelpContent {
        let entries = embedded::FILES.iter().filter_map(|(path, raw)| parse_entry(raw, path).ok()).collect();
        let glossary = embedded::GLOSSARY.and_then(|g| parse_glossary(g).ok()).unwrap_or_default();
        HelpContent { entries, glossary }
    }

    pub fn entry(&self, id: &str) -> Option<&HelpEntry> {
        self.entries.iter().find(|e| e.front.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_content_matches_the_files_on_disk() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../content/help");
        let disk = HelpContent::load(&root).unwrap();
        let built = HelpContent::embedded();
        assert!(built.entries.len() > 50, "only {} entries embedded", built.entries.len());
        assert_eq!(built.entries, disk.entries);
        assert_eq!(built.glossary, disk.glossary);
    }

    #[test]
    fn try_this_changes_are_registry_values() {
        let built = HelpContent::embedded();
        for entry in &built.entries {
            for t in &entry.front.try_this {
                assert_eq!(t.changes().len(), t.patch.len(), "{}: {}", entry.front.id, t.title);
            }
        }
    }
}
