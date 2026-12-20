//! The real `content/help/` tree, shared with the JS app, passes the check with no errors.

use std::path::Path;

const FACTORY_PRESETS: &str = include_str!("../../../../src/presets/factory-presets.json");

#[test]
fn the_real_help_content_has_no_errors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../content/help");
    let outcome = synth_content::check_dir(&root, FACTORY_PRESETS).expect("content/help is readable");
    assert_eq!(outcome.errors, Vec::<String>::new());
    let sections =
        outcome.report.entries.iter().filter(|e| e.front.kind == synth_content::EntryKind::Section).count();
    assert_eq!(sections, synth_core::params::section_help_ids().len());
    assert_eq!(outcome.report.entries.len() - sections, synth_core::params::control_help_ids().count());
    assert!(outcome.report.glossary.len() > 1);
}

#[test]
fn the_real_help_content_loads_for_the_app() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../content/help");
    let help = synth_content::HelpContent::load(&root).unwrap();
    let filter = help.entry("filter").expect("the filter section");
    assert!(filter.blocks.len() > 7, "a section entry has its template headings");
    assert!(help.glossary.get("harmonic").is_some());
}
