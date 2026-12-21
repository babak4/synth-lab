//! Which tab is open (ports `src/state/tab-store.ts`, plan T2.7). UI state only: remembered per
//! user, never in a patch. The JS app kept it in `localStorage`; here the caller stores
//! [`TabStore::saved_value`] wherever it keeps settings and passes it back to [`TabStore::new`].

use synth_core::tabs::{DEFAULT_TAB, TabId};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabStore {
    tab: TabId,
    revision: u64,
}

impl TabStore {
    /// Starts on the saved tab, or on the default one when nothing (or something unknown) was saved.
    pub fn new(saved: Option<&str>) -> Self {
        TabStore { tab: saved.and_then(TabId::parse).unwrap_or(DEFAULT_TAB), revision: 0 }
    }

    pub fn tab(&self) -> TabId {
        self.tab
    }

    pub fn select(&mut self, tab: TabId) {
        if self.tab != tab {
            self.tab = tab;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// The value to remember for the next start.
    pub fn saved_value(&self) -> &'static str {
        self.tab.as_str()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_on_sound_remembers_a_selection_and_restores_it() {
        let mut s = TabStore::default();
        assert_eq!(s.tab(), TabId::Sound);
        s.select(TabId::Effects);
        assert_eq!(s.saved_value(), "effects");
        assert_eq!(s.revision(), 1);
        assert_eq!(TabStore::new(Some(s.saved_value())).tab(), TabId::Effects);
    }

    #[test]
    fn ignores_an_unknown_stored_value() {
        assert_eq!(TabStore::new(Some("bogus")).tab(), TabId::Sound);
    }

    #[test]
    fn works_with_nothing_saved_and_ignores_reselecting_the_same_tab() {
        let mut s = TabStore::new(None);
        assert_eq!(s.tab(), TabId::Sound);
        s.select(TabId::Sound);
        assert_eq!(s.revision(), 0);
    }
}
