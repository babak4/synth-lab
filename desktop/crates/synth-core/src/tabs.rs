//! Tab grouping for the fixed-viewport layout (ports `src/core/tabs.ts`, plan T2.7). Each tab is a
//! list of registry sections, so changing the grouping is a one-line edit here.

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
    pub fn as_str(self) -> &'static str {
        match self {
            TabId::Sound => "sound",
            TabId::Shape => "shape",
            TabId::Modulation => "modulation",
            TabId::Effects => "effects",
            TabId::Composition => "composition",
        }
    }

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
