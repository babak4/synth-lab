//! App state for Synth Lab (ports `src/state/`, plan R4.3): plain structs with methods, owned by the
//! app and passed to UI functions as `&mut`. No GUI and no egui.
//!
//! Zustand stores became structs with a change counter, `revision()`, that moves whenever what the
//! UI shows changes. TS subscriptions between stores became small binding structs with a `sync`
//! method that reconciles one store with another; [`Editor`] owns the patch, project and history
//! stores and runs their bindings in the right order. Bus events a store would have emitted are
//! queued and handed out by `take_events()`, so the caller emits them on its `EventBus`. Anything
//! timed (autosave, undo coalescing) takes the time as an argument, so tests drive the clock.
//!
//! The piano-roll view and editing state are in [`piano_roll`] (R7.3, R7.4); its edits go through
//! the same [`Editor`] history as sound edits.

pub mod app_store;
pub mod editor;
pub mod help_store;
pub mod history_store;
pub mod notes_store;
pub mod patch_store;
pub mod persistence;
pub mod piano_roll;
pub mod preset_store;
pub mod project_file_store;
pub mod project_store;
pub mod tab_store;
pub mod transport_store;
pub mod try_this;

pub use app_store::{AppStore, AudioState};
pub use editor::Editor;
pub use help_store::{HelpStore, INDEX_ID};
pub use history_store::HistoryStore;
pub use notes_store::NotesStore;
pub use patch_store::{EngineBinding, PatchStore};
pub use persistence::{Persistence, SaveStatus};
pub use piano_roll::{PianoRollEdit, PianoRollView};
pub use preset_store::{PresetStore, factory_presets};
pub use project_file_store::ProjectFileStore;
pub use project_store::{PatchProjectBinding, ProjectStore};
pub use tab_store::TabStore;
pub use transport_store::TransportStore;
pub use try_this::{AbSide, DEMO_NOTE_SECONDS, TryThisStore};

/// Whether a [`Message`] reports success or a problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageKind {
    Info,
    Error,
}

/// A line of feedback for the user (a save confirmation, why an import failed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    pub text: String,
}

impl Message {
    pub fn info(text: impl Into<String>) -> Self {
        Message { kind: MessageKind::Info, text: text.into() }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Message { kind: MessageKind::Error, text: text.into() }
    }
}

/// The longest prefix of `s` that fits in `max` UTF-16 code units (JavaScript's `slice(0, max)`,
/// never splitting a character).
pub(crate) fn truncate_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    s.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}

/// Writes `bytes` to `path` through a temporary file and a rename, so a crash mid-write never
/// leaves half a file behind.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        // It may not exist, and the first error is the one to report.
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::test_util::TempDir;
    use super::write_atomic;

    #[test]
    fn a_write_that_fails_leaves_no_temporary_file() {
        let dir = TempDir::new("atomic");
        // A folder cannot be replaced by a file, so the rename fails.
        let path = dir.path().join("taken");
        std::fs::create_dir(&path).unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A fresh directory under the system temp dir, removed when dropped.
    #[derive(Debug)]
    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let dir =
                std::env::temp_dir().join(format!("synth-state-{tag}-{}-{n}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
