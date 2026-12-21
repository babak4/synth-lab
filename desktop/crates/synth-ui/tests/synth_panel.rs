//! Synth panel tests (plan R5.1, ports `src/ui/synth/SynthPanel.test.tsx`): every patch control is
//! on its tab exactly once with a help button, controls report edits with the right id and value,
//! the conditional controls (pulse width, tempo sync swaps) behave as in the JS, and the panel
//! lays out in one row at the default window size.

use egui::accesskit::Role;
use egui::{Key, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::params::{ParamId, ParamKind, ParamValue, PatchParams, SECTIONS, SectionId};
use synth_core::tabs::{TABS, TabId};
use synth_ui::shell::{self, DEFAULT_WINDOW_SIZE, MIN_WINDOW_SIZE, ShellModel, ShellSlots};
use synth_ui::synth::{self, NoExtras, PanelOutput, Section, SectionExtras, connectors};

struct State {
    tab: TabId,
    params: PatchParams,
    /// Every edit the panel returned, in order (already applied to `params`, as the app does).
    edits: Vec<(ParamId, ParamValue)>,
    gestures_ended: usize,
}

impl State {
    fn new(tab: TabId, params: &PatchParams) -> Self {
        Self { tab, params: *params, edits: Vec::new(), gestures_ended: 0 }
    }

    fn apply(&mut self, out: PanelOutput) {
        for &(id, value) in &out.edits {
            self.params.set(id, value).expect("the panel only returns valid edits");
        }
        self.edits.extend(out.edits);
        self.gestures_ended += usize::from(out.gesture_ended);
    }
}

fn panel(tab: TabId, params: &PatchParams) -> Harness<'static, State> {
    let mut h = Harness::builder().with_size(vec2(1600.0, 900.0)).build_ui_state(
        |ui, s: &mut State| {
            let out = synth::tab_body(ui, s.tab, &s.params, &mut NoExtras);
            s.apply(out);
        },
        State::new(tab, params),
    );
    h.run();
    h
}

fn tab_of(section: SectionId) -> Option<TabId> {
    TABS.into_iter().find(|t| t.sections().contains(&section))
}

/// The role the panel draws a parameter with (the sync divisions are forced to a select).
fn role_of(id: ParamId) -> Role {
    match id.def().kind {
        ParamKind::Continuous(_) => Role::Slider,
        ParamKind::Bool { .. } => Role::Switch,
        ParamKind::Enum { .. } if matches!(id, ParamId::LfoDivision | ParamId::DelayDivision) => {
            Role::ComboBox
        }
        ParamKind::Enum { .. } => Role::RadioGroup,
    }
}

fn count(h: &Harness<'_, State>, id: ParamId) -> usize {
    h.query_all_by_role_and_label(role_of(id), id.def().label).count()
}

fn synced() -> PatchParams {
    PatchParams { lfo_sync: true, delay_sync: true, ..PatchParams::default() }
}

// ─── every registry control is on the panel exactly once, with a help button ──────────────

#[test]
fn every_patch_parameter_is_on_its_tab_across_the_two_sync_states() {
    let mut seen = Vec::new();
    for params in [PatchParams::default(), synced()] {
        for tab in TABS {
            let h = panel(tab, &params);
            for &id in ParamId::PATCH {
                let n = count(&h, id);
                assert!(n <= 1, "{id} drawn {n} times on {tab:?}");
                if n == 1 {
                    assert_eq!(tab_of(id.def().section), Some(tab), "{id} on the wrong tab");
                    seen.push(id);
                }
            }
        }
    }
    let missing: Vec<_> = ParamId::PATCH.iter().filter(|id| !seen.contains(id)).collect();
    assert!(missing.is_empty(), "never shown: {missing:?}");
}

#[test]
fn the_sync_swaps_never_show_both_controls() {
    for params in [PatchParams::default(), synced()] {
        let h = panel(TabId::Modulation, &params);
        assert_ne!(count(&h, ParamId::LfoRate), count(&h, ParamId::LfoDivision));
        let h = panel(TabId::Effects, &params);
        assert_ne!(count(&h, ParamId::DelayTime), count(&h, ParamId::DelayDivision));
    }
}

#[test]
fn no_widget_is_missing_a_name() {
    for params in [PatchParams::default(), synced()] {
        for tab in TABS {
            let h = panel(tab, &params);
            assert_eq!(h.unnamed_widgets(), Vec::<String>::new(), "{tab:?}");
        }
    }
}

#[test]
fn each_control_has_a_help_button() {
    for tab in TABS {
        let h = panel(tab, &synced());
        for &id in ParamId::PATCH {
            if count(&h, id) == 1 {
                let name = format!("Help: {}", id.def().label);
                assert!(h.query_by_role_and_label(Role::Button, &name).is_some(), "{name}");
            }
        }
    }
}

#[test]
fn every_section_is_a_named_region_with_a_help_button() {
    let mut regions = 0;
    for tab in TABS {
        let h = panel(tab, &PatchParams::default());
        for &section in tab.sections() {
            let title = SECTIONS.iter().find(|s| s.id == section).unwrap().title;
            h.get_by_role_and_label(Role::Region, title);
            h.get_by_role_and_label(Role::Button, &format!("Help: {title}"));
        }
        regions += h.query_all_by_role(Role::Region).count();
    }
    // osc, mixer, filter, amp env, filter env, lfo, voicing, dist, delay, reverb
    assert_eq!(regions, 10);
}

#[test]
fn the_composition_tab_draws_nothing() {
    let h = panel(TabId::Composition, &PatchParams::default());
    assert_eq!(h.query_all_by_role(Role::Region).count(), 0);
    assert_eq!(h.query_all_by_role(Role::Slider).count(), 0);
}

#[test]
fn the_oscillators_are_named_groups() {
    let h = panel(TabId::Sound, &PatchParams::default());
    for name in ["Oscillator A", "Oscillator B", "Sub oscillator"] {
        h.get_by_role_and_label(Role::Group, name);
    }
}

// ─── controls return edits ───────────────────────────────────────────────────────────────

#[test]
fn a_segmented_waveform_button_sets_the_waveform() {
    let mut h = panel(TabId::Sound, &PatchParams::default());
    h.get_by_role_and_label(Role::RadioGroup, "Waveform A")
        .get_by_role_and_label(Role::RadioButton, "Square")
        .click();
    h.run();
    assert_eq!(h.state().edits, [(ParamId::OscAWaveform, ParamValue::Enum("square"))]);
}

#[test]
fn a_knob_responds_to_the_keyboard() {
    let mut h = panel(TabId::Shape, &PatchParams::default());
    h.get_by_role_and_label(Role::Slider, "Cutoff").focus();
    h.run();
    h.key_press(Key::Home);
    h.run();
    assert_eq!(h.state().edits, [(ParamId::FilterCutoff, ParamValue::Number(20.0))]);
}

#[test]
fn toggles_flip_booleans() {
    let mut h = panel(TabId::Effects, &PatchParams::default());
    h.get_by_role_and_label(Role::Switch, "Reverb on").click();
    h.run();
    assert_eq!(h.state().edits, [(ParamId::ReverbOn, ParamValue::Bool(true))]);
}

#[test]
fn mixer_levels_are_sliders() {
    let mut h = panel(TabId::Sound, &PatchParams::default());
    h.get_by_role_and_label(Role::Slider, "Noise level").focus();
    h.run();
    h.key_press(Key::End);
    h.run();
    assert_eq!(h.state().edits, [(ParamId::MixNoise, ParamValue::Number(1.0))]);
}

#[test]
fn a_drag_reports_its_end_once() {
    let mut h = panel(TabId::Shape, &PatchParams::default());
    let c = h.get_by_role_and_label(Role::Slider, "Resonance").rect().center();
    h.drag_at(c);
    h.run();
    h.hover_at(c - vec2(0.0, 20.0));
    h.run();
    assert_eq!(h.state().gestures_ended, 0, "still dragging");
    assert!(h.state().edits.iter().all(|(id, _)| *id == ParamId::FilterResonance));
    assert!(h.state().edits.last().is_some(), "the drag edits the resonance");
    h.drop_at(c - vec2(0.0, 20.0));
    h.run();
    assert_eq!(h.state().gestures_ended, 1);
}

// ─── conditional controls ────────────────────────────────────────────────────────────────

#[test]
fn pulse_width_is_inert_until_the_waveform_is_pulse() {
    let mut h = panel(TabId::Sound, &PatchParams::default());
    for which in ["A", "B"] {
        let pw = format!("Pulse width {which}");
        assert!(h.get_by_role_and_label(Role::Slider, &pw).accesskit_node().is_disabled());
        h.get_by_role_and_label(Role::Slider, &pw).focus();
        h.run();
        h.key_press(Key::End);
        h.run();
        assert!(h.state().edits.is_empty(), "ignored while disabled");

        h.get_by_role_and_label(Role::RadioGroup, &format!("Waveform {which}"))
            .get_by_role_and_label(Role::RadioButton, "Pulse")
            .click();
        h.run();
        assert!(!h.get_by_role_and_label(Role::Slider, &pw).accesskit_node().is_disabled());
        h.get_by_role_and_label(Role::Slider, &pw).focus();
        h.run();
        h.key_press(Key::End);
        h.run();
        let id = if which == "A" { ParamId::OscAPulseWidth } else { ParamId::OscBPulseWidth };
        assert_eq!(h.state().edits.last(), Some(&(id, ParamValue::Number(0.95))));
        h.state_mut().edits.clear();
    }
}

#[test]
fn tempo_sync_swaps_the_lfo_rate_for_a_division_select_and_the_delay_time_likewise() {
    let mut h = panel(TabId::Modulation, &PatchParams::default());
    assert!(h.query_by_role_and_label(Role::Slider, "Rate").is_some());
    assert!(h.query_by_label("LFO division").is_none());
    h.get_by_role_and_label(Role::Switch, "LFO tempo sync").click();
    h.run();
    assert!(h.query_by_role_and_label(Role::Slider, "Rate").is_none());
    h.get_by_role_and_label(Role::ComboBox, "LFO division");

    h.state_mut().tab = TabId::Effects;
    h.run();
    assert!(h.query_by_role_and_label(Role::Slider, "Time").is_some());
    h.get_by_role_and_label(Role::Switch, "Delay tempo sync").click();
    h.run();
    assert!(h.query_by_role_and_label(Role::Slider, "Time").is_none());
    h.get_by_role_and_label(Role::ComboBox, "Delay division");
    assert_eq!(
        h.state().edits,
        [(ParamId::LfoSync, ParamValue::Bool(true)), (ParamId::DelaySync, ParamValue::Bool(true))]
    );
}

// ─── extras and the "More" area ──────────────────────────────────────────────────────────

#[derive(Default)]
struct Recorder(Vec<SectionId>);

impl SectionExtras for Recorder {
    fn after_controls(&mut self, ui: &mut egui::Ui, section: SectionId, _params: &PatchParams) {
        self.0.push(section);
        ui.label(format!("plot for {}", section.id()));
    }
}

#[test]
fn extras_are_drawn_inside_each_section() {
    let mut h = Harness::builder().with_size(vec2(1600.0, 900.0)).build_ui_state(
        |ui, r: &mut Recorder| {
            r.0.clear();
            let _ = synth::tab_body(ui, TabId::Shape, &PatchParams::default(), r);
        },
        Recorder::default(),
    );
    h.run();
    assert_eq!(h.state().0, [SectionId::FilterEnv, SectionId::Filter, SectionId::AmpEnv]);
    let region = h.get_by_role_and_label(Role::Region, "Filter").rect();
    assert!(region.contains_rect(h.get_by_label("plot for filter").rect()));
}

#[test]
fn more_opens_and_closes_the_advanced_area() {
    let mut h = Harness::new_ui_state(
        |ui, opened: &mut bool| {
            *opened = false;
            let _ = Section::new(SectionId::Filter).show_with_more(
                ui,
                opened,
                |ui, _| _ = ui.label("simple"),
                |ui, opened| {
                    *opened = true;
                    ui.label("advanced");
                },
            );
        },
        false,
    );
    h.run();
    assert!(!*h.state());
    let more = h.get_by_role_and_label(Role::Button, "More");
    assert_eq!(more.accesskit_node().data().is_expanded(), Some(false));
    more.click();
    h.run();
    assert!(*h.state());
    h.get_by_label("advanced");
    let less = h.get_by_role_and_label(Role::Button, "Less");
    assert_eq!(less.accesskit_node().data().is_expanded(), Some(true));
    less.click();
    h.run();
    assert!(h.query_by_label("advanced").is_none());
}

// ─── layout inside the shell ─────────────────────────────────────────────────────────────

struct Slots {
    params: PatchParams,
}

impl ShellSlots for Slots {
    fn tab_body(&mut self, ui: &mut egui::Ui, tab: TabId) {
        let _ = synth::tab_body(ui, tab, &self.params, &mut NoExtras);
    }
}

fn shell(tab: TabId, help_open: bool, size: Vec2) -> Harness<'static, Slots> {
    let model = ShellModel { tab, help_open, ..ShellModel::default() };
    let mut h = Harness::builder().with_size(size).build_ui_state(
        move |ui, slots: &mut Slots| _ = shell::show(ui, &model, slots),
        Slots { params: synced() },
    );
    h.run();
    h
}

fn section_rects(h: &Harness<'_, Slots>, tab: TabId) -> Vec<Rect> {
    tab.sections()
        .iter()
        .map(|&s| {
            let title = SECTIONS.iter().find(|d| d.id == s).unwrap().title;
            h.get_by_role_and_label(Role::Region, title).rect()
        })
        .collect()
}

#[test]
fn at_the_default_size_each_tab_is_one_row_above_the_pinned_band() {
    for tab in TABS.into_iter().filter(|t| *t != TabId::Composition) {
        let h = shell(tab, false, DEFAULT_WINDOW_SIZE);
        let rects = section_rects(&h, tab);
        let pinned_top = h.get_by_label("Keyboard").rect().top().min(h.get_by_label("Output").rect().top());
        for (r, next) in rects.iter().zip(rects.iter().skip(1)) {
            assert!((r.top() - next.top()).abs() < 0.5, "{tab:?}: one row");
            assert!(next.left() - r.right() >= synth::CONNECTOR_WIDTH - 0.5, "{tab:?}: room for a connector");
        }
        assert_eq!(connectors(tab).len() + 1, rects.len());
        for r in &rects {
            assert!(r.right() <= DEFAULT_WINDOW_SIZE.x, "{tab:?}: {r:?} off the right edge");
            assert!(r.bottom() < pinned_top, "{tab:?}: {r:?} runs under the pinned band at {pinned_top}");
            // Sections in a row stretch to the same height.
            assert!(
                (r.height() - rects[0].height()).abs() < 0.5,
                "{tab:?}: heights differ {rects:?} pinned {pinned_top}"
            );
        }
    }
}

#[test]
fn narrow_windows_wrap_the_sections_instead_of_overflowing() {
    for (size, help) in [(MIN_WINDOW_SIZE, false), (DEFAULT_WINDOW_SIZE, true)] {
        for tab in TABS.into_iter().filter(|t| *t != TabId::Composition) {
            let h = shell(tab, help, size);
            let right = if help { size.x - shell::HELP_DRAWER_WIDTH } else { size.x };
            for r in section_rects(&h, tab) {
                assert!(r.right() <= right + 0.5, "{tab:?} at {size:?}, help {help}: {r:?}");
            }
        }
    }
}
