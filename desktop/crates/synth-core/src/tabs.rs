//! Tab grouping for the fixed-viewport layout (ports `src/core/tabs.ts`, plan T2.7). Pure data and
//! lookups: each tab is a list of registry sections, so changing the grouping is a one-line edit here.

use crate::params::{REGISTRY, SECTIONS, SectionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TabId {
    #[default]
    Sound,
    Shape,
    Modulation,
    Effects,
    Composition,
}

/// Every tab, in display order.
pub const TABS: [TabId; 5] =
    [TabId::Sound, TabId::Shape, TabId::Modulation, TabId::Effects, TabId::Composition];

pub const DEFAULT_TAB: TabId = TabId::Sound;

impl TabId {
    /// The id the JS app stores (`"sound"` and so on).
    pub fn as_str(self) -> &'static str {
        match self {
            TabId::Sound => "sound",
            TabId::Shape => "shape",
            TabId::Modulation => "modulation",
            TabId::Effects => "effects",
            TabId::Composition => "composition",
        }
    }

    /// The tab with this id; `None` for anything else (the TS `isTabId`).
    pub fn parse(s: &str) -> Option<TabId> {
        TABS.into_iter().find(|t| t.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            TabId::Sound => "Sound",
            TabId::Shape => "Shape",
            TabId::Modulation => "Modulation",
            TabId::Effects => "Effects",
            TabId::Composition => "Composition",
        }
    }

    /// The registry sections the tab shows, in panel order.
    pub fn sections(self) -> &'static [SectionId] {
        use SectionId::{
            AmpEnv, Delay, Distortion, Filter, FilterEnv, Lfo, Mixer, Oscillators, Reverb, Voicing,
        };
        match self {
            TabId::Sound => &[Oscillators, Mixer],
            TabId::Shape => &[FilterEnv, Filter, AmpEnv],
            TabId::Modulation => &[Voicing, Lfo],
            TabId::Effects => &[Distortion, Delay, Reverb],
            TabId::Composition => &[],
        }
    }
}

/// The tab that shows the control or section a help entry describes; `None` for pinned or unknown ones.
pub fn tab_for_help_id(help_id: &str) -> Option<TabId> {
    if help_id == "composition" {
        return Some(TabId::Composition);
    }
    let section = REGISTRY
        .iter()
        .find(|d| d.help_id == help_id)
        .map(|d| d.section)
        .or_else(|| SECTIONS.iter().find(|s| s.help_id == help_id).map(|s| s.id))?;
    TABS.into_iter().find(|t| t.sections().contains(&section))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_synth_section_is_on_exactly_one_tab_and_master_and_keyboard_on_none() {
        let placed: Vec<SectionId> = TABS.iter().flat_map(|t| t.sections().iter().copied()).collect();
        let mut unique = placed.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), placed.len());
        let mut unplaced: Vec<&str> =
            SECTIONS.iter().map(|s| s.id).filter(|id| !placed.contains(id)).map(SectionId::id).collect();
        unplaced.sort_unstable();
        assert_eq!(unplaced, ["keyboard", "master"]);
    }

    #[test]
    fn finds_the_tab_for_section_and_control_help_ids() {
        assert_eq!(tab_for_help_id("filter"), Some(TabId::Shape));
        assert_eq!(tab_for_help_id("filter-cutoff"), Some(TabId::Shape));
        assert_eq!(tab_for_help_id("envelopes"), Some(TabId::Shape));
        assert_eq!(tab_for_help_id("lfo-rate"), Some(TabId::Modulation));
        assert_eq!(tab_for_help_id("effects"), Some(TabId::Effects));
        assert_eq!(tab_for_help_id("composition"), Some(TabId::Composition));
        assert_eq!(tab_for_help_id("oscillators"), Some(TabId::Sound));
    }

    #[test]
    fn has_no_tab_for_pinned_or_unknown_entries() {
        for id in ["master", "keyboard", "index", "nonsense"] {
            assert_eq!(tab_for_help_id(id), None, "{id}");
        }
    }

    #[test]
    fn ids_round_trip_and_the_default_is_sound() {
        for t in TABS {
            assert_eq!(TabId::parse(t.as_str()), Some(t));
        }
        assert_eq!(TabId::parse("bogus"), None);
        assert_eq!(TabId::default(), DEFAULT_TAB);
        assert_eq!(DEFAULT_TAB, TabId::Sound);
    }
}
