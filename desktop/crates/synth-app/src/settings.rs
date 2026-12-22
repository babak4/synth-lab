//! Where the app keeps its files, and the small settings file (the JS app's `localStorage`).
//!
//! The data folder is `~/Library/Application Support/Synth Lab` on macOS and
//! `$XDG_DATA_HOME/synth-lab` (or `~/.local/share/synth-lab`) elsewhere; `SYNTH_LAB_DATA_DIR`
//! overrides it. User presets live in its `presets/` folder; `settings.json` remembers UI state
//! between runs (the open tab, plan R4.3, and whether the autosaved project has changes not saved to
//! a file).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The app's data folder. `None` when there is no home folder to put it in.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SYNTH_LAB_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/Synth Lab"));
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")))
        .map(|d| d.join("synth-lab"))
}

/// UI state remembered between runs. Unknown or missing fields fall back to the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The open tab, as `TabStore::saved_value`.
    pub tab: Option<String>,
    /// Whether the autosaved project has changes not saved to a file.
    pub unsaved_changes: Option<bool>,
}

impl Settings {
    fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    /// Reads `settings.json` in `dir`. A missing or unreadable file gives the defaults.
    pub fn load(dir: &Path) -> Settings {
        fs::read_to_string(Self::path(dir))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(Self::path(dir), json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("synth-app-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn remembers_the_tab_between_runs() {
        let dir = temp_dir("settings");
        assert_eq!(Settings::load(&dir), Settings::default());
        Settings { tab: Some("effects".into()), ..Settings::default() }.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir).tab.as_deref(), Some("effects"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults() {
        let dir = temp_dir("settings-corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), "{not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        fs::remove_dir_all(&dir).unwrap();
    }
}
