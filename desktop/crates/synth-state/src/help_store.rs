//! Help drawer navigation (ports `src/state/help-store.ts`, plan T4.1): open or closed, back and
//! forward history, and the scroll position to restore for each entry. [`INDEX_ID`] is the special
//! id of the entry list.

use std::collections::HashMap;

/// The id of the help index (the list of every entry).
pub const INDEX_ID: &str = "index";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HelpStore {
    open: bool,
    history: Vec<String>,
    /// Position in `history` of the entry being shown.
    pos: usize,
    scroll: HashMap<String, f32>,
    revision: u64,
}

impl HelpStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The entry being shown, or `None` when the drawer is closed.
    pub fn current(&self) -> Option<&str> {
        if self.open { self.history.get(self.pos).map(String::as_str) } else { None }
    }

    pub fn can_back(&self) -> bool {
        self.pos > 0
    }

    pub fn can_forward(&self) -> bool {
        self.pos + 1 < self.history.len()
    }

    /// Opens `id`. Opening a new entry discards the "forward" history, like a browser.
    pub fn open(&mut self, id: &str) {
        if self.current() == Some(id) {
            return;
        }
        let keep = if self.history.is_empty() { 0 } else { self.pos + 1 };
        self.history.truncate(keep);
        self.history.push(id.to_owned());
        self.pos = self.history.len() - 1;
        self.open = true;
        self.bump();
    }

    pub fn back(&mut self) {
        if self.can_back() {
            self.pos -= 1;
            self.open = true;
            self.bump();
        }
    }

    pub fn forward(&mut self) {
        if self.can_forward() {
            self.pos += 1;
            self.open = true;
            self.bump();
        }
    }

    /// Closes the drawer, keeping the history for the next open.
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.bump();
        }
    }

    /// Opens the drawer on the last entry shown (or the index), or closes it.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else if self.history.is_empty() {
            self.open(INDEX_ID);
        } else {
            self.open = true;
            self.bump();
        }
    }

    pub fn save_scroll(&mut self, id: &str, y: f32) {
        self.scroll.insert(id.to_owned(), y);
    }

    /// Where to scroll to when `id` is shown again.
    pub fn scroll(&self, id: &str) -> f32 {
        self.scroll.get(id).copied().unwrap_or(0.0)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_navigates_back_and_forward_and_closes() {
        let mut h = HelpStore::new();
        assert!(!h.is_open());
        assert_eq!(h.current(), None);
        h.open("filter");
        h.open("filter-cutoff");
        assert_eq!(h.current(), Some("filter-cutoff"));
        assert!(h.can_back());
        assert!(!h.can_forward());
        h.back();
        assert_eq!(h.current(), Some("filter"));
        assert!(h.can_forward());
        h.forward();
        assert_eq!(h.current(), Some("filter-cutoff"));
        h.close();
        assert!(!h.is_open());
        assert_eq!(h.current(), None);
    }

    #[test]
    fn opening_a_new_entry_discards_forward_history() {
        let mut h = HelpStore::new();
        h.open("a");
        h.open("b");
        h.open("c");
        h.back();
        h.back();
        h.open("d");
        assert!(!h.can_forward());
        h.back();
        assert_eq!(h.current(), Some("a"));
    }

    #[test]
    fn reopening_the_shown_entry_does_not_duplicate_history() {
        let mut h = HelpStore::new();
        h.open("a");
        let rev = h.revision();
        h.open("a");
        assert!(!h.can_back());
        assert_eq!(h.revision(), rev);
    }

    #[test]
    fn remembers_scroll_per_entry() {
        let mut h = HelpStore::new();
        h.save_scroll("a", 120.0);
        assert_eq!(h.scroll("a"), 120.0);
        assert_eq!(h.scroll("b"), 0.0);
    }

    #[test]
    fn toggle_opens_the_index_first_and_then_the_last_entry() {
        let mut h = HelpStore::new();
        h.toggle();
        assert_eq!(h.current(), Some(INDEX_ID));
        h.open("lfo");
        h.toggle();
        assert!(!h.is_open());
        h.toggle();
        assert_eq!(h.current(), Some("lfo"));
    }
}
