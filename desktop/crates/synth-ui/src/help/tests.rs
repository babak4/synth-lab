//! Help drawer tests through the accessibility tree (ports the drawer half of `help.spec.ts` and
//! `TryThisCards`): the drawer is found by role and name and driven with clicks.

use egui::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_content::HelpContent;
use synth_state::{HelpStore, INDEX_ID, TryThisStore, factory_presets};

use super::{DrawerModel, HelpAction, drawer};

struct State {
    content: HelpContent,
    help: HelpStore,
    try_this: TryThisStore,
    presets: Vec<synth_core::contracts::Preset>,
    actions: Vec<HelpAction>,
}

fn harness(open: &str) -> Harness<'static, State> {
    let mut help = HelpStore::new();
    help.open(open);
    let state = State {
        content: HelpContent::embedded(),
        help,
        try_this: TryThisStore::new(),
        presets: factory_presets(),
        actions: Vec::new(),
    };
    let mut h = Harness::builder().with_size(egui::vec2(380.0, 2400.0)).build_ui_state(
        |ui, s: &mut State| {
            let model = DrawerModel {
                content: &s.content,
                help: &s.help,
                try_this: &s.try_this,
                presets: &s.presets,
            };
            let actions = drawer(ui, &model);
            s.actions.extend(actions.into_iter().filter(|a| !matches!(a, HelpAction::SaveScroll(..))));
        },
        state,
    );
    h.run();
    h
}

#[test]
fn the_index_lists_sections_and_controls_and_opens_them() {
    let mut h = harness(INDEX_ID);
    h.get_by_role_and_label(Role::Heading, "Help index");
    h.get_by_label("Filter").click();
    h.get_by_label("Filter cutoff").click();
    h.run();
    assert_eq!(
        h.state().actions,
        [HelpAction::Open("filter".into()), HelpAction::Open("filter-cutoff".into())]
    );
}

#[test]
fn the_header_has_back_forward_index_and_close() {
    let mut h = harness("filter");
    assert!(h.get_by_label("Back").accesskit_node().is_disabled());
    assert!(h.get_by_label("Forward").accesskit_node().is_disabled());
    h.get_by_label("Index").click();
    h.get_by_label("Close help").click();
    h.run();
    assert_eq!(h.state().actions, [HelpAction::Open(INDEX_ID.into()), HelpAction::Close]);
}

#[test]
fn a_section_entry_shows_its_text_diagram_presets_and_try_this_cards() {
    let mut h = harness("filter");
    h.get_by_role_and_label(Role::Heading, "Filter");
    h.get_by_role_and_label(Role::Heading, "What it is");
    h.get_by_role(Role::Image);
    h.get_by_label("Experiment: Close the filter");
    assert!(h.query_by_label("Undo").is_none(), "A/B and Undo appear once an experiment is set up");
    h.get_all_by_label("Set it up").next().unwrap().click();
    h.run();
    assert_eq!(h.state().actions, [HelpAction::TrySetUp { entry_id: "filter".into(), index: 0 }]);
}

#[test]
fn an_active_experiment_offers_ab_play_and_undo() {
    let mut h = harness("filter");
    {
        let s = h.state_mut();
        let mut patch = synth_state::PatchStore::default();
        let changes = s.content.entry("filter").unwrap().front.try_this[0].changes();
        s.try_this.set_up(
            ("filter", 0),
            &changes,
            Some(45),
            &mut patch,
            "t1",
            synth_core::contracts::Seconds(0.0),
        );
    }
    h.run();
    h.get_by_label("A/B: now hearing the experiment (B)").click();
    h.get_by_label("Play note").click();
    h.get_by_label("Undo").click();
    h.run();
    assert_eq!(h.state().actions, [HelpAction::TryToggle, HelpAction::TryPlay, HelpAction::TryUndo]);
}

#[test]
fn glossary_terms_carry_their_definition_and_help_links_open_entries() {
    let mut h = harness("filter");
    let term = h.get_by_role_and_label(Role::Button, "cutoff, definition");
    assert!(term.value().is_some_and(|v| v.starts_with("Cutoff.")), "{:?}", term.value());

    h.get_by_label("Plucked Bass").click();
    h.run();
    assert_eq!(h.state().actions, [HelpAction::SelectPreset("plucked-bass".into())]);
}

#[test]
fn a_control_entry_lists_related_entries() {
    let mut h = harness("filter-cutoff");
    h.get_by_label("Related");
    h.get_by_label("Filter resonance").click();
    h.run();
    assert!(
        h.state().actions.contains(&HelpAction::Open("filter-resonance".into())),
        "{:?}",
        h.state().actions
    );
}

#[test]
fn an_unknown_entry_says_so() {
    let h = harness("no-such-entry");
    h.get_by_label("There is no help entry called “no-such-entry”.");
}

#[test]
fn every_entry_draws_without_panicking() {
    let content = HelpContent::embedded();
    for entry in &content.entries {
        let _ = harness(&entry.front.id);
    }
}
