//! The help index (ports `src/content/index-list.ts`; PRD 4.1): every entry in signal-flow order,
//! so the help also reads as a course outline.

use synth_core::params::{REGISTRY, SECTIONS, section_help_ids};

/// A control listed under its section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexControl {
    pub id: &'static str,
    pub label: &'static str,
}

/// One section entry and the controls it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexGroup {
    /// Section entry id.
    pub id: &'static str,
    pub controls: Vec<IndexControl>,
}

/// The index: section entries in signal-flow order, each with its controls in registry order.
pub fn build_index() -> Vec<IndexGroup> {
    section_help_ids()
        .into_iter()
        .map(|id| {
            let controls = REGISTRY
                .iter()
                .filter(|d| SECTIONS.iter().any(|s| s.help_id == id && s.id == d.section))
                .map(|d| IndexControl { id: d.help_id, label: d.label })
                .collect();
            IndexGroup { id, controls }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use synth_core::params::control_help_ids;

    use super::*;

    #[test]
    fn lists_the_sections_in_signal_flow_order() {
        let ids: Vec<&str> = build_index().iter().map(|g| g.id).collect();
        assert_eq!(ids, section_help_ids());
        assert_eq!(ids[..4], ["oscillators", "mixer", "filter", "envelopes"]);
    }

    #[test]
    fn lists_every_control_exactly_once_under_its_own_section() {
        let idx = build_index();
        let mut all: Vec<&str> = idx.iter().flat_map(|g| g.controls.iter().map(|c| c.id)).collect();
        let mut want: Vec<&str> = control_help_ids().collect();
        all.sort_unstable();
        want.sort_unstable();
        assert_eq!(all, want);
        let group = |id: &str| idx.iter().find(|g| g.id == id).unwrap();
        assert_eq!(group("envelopes").controls.len(), 10);
        assert_eq!(group("effects").controls.len(), 14);
        assert!(group("oscillators").controls.iter().any(|c| c.id == "sub-octave"));
    }
}
