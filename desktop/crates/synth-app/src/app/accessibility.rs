//! The accessibility audit (plan R8.3): walks the accessibility tree of the whole app on every
//! tab and with each drawer, menu, popup panel and dialog open, and checks what can be checked
//! without a screen reader. `desktop/ACCESSIBILITY.md` says what is left to a person.
//!
//! For each state: every control has a name, a role that fits and, where it has one, a value; no
//! two controls in one region share a name; Tab and Shift+Tab reach every control, in reading
//! order, and come round again; and the focused control has a visible ring.

use std::collections::{HashMap, HashSet};

use eframe::egui::accesskit::{Action, Live, Role};
use eframe::egui::{self, Key, Modifiers, Rect, Shape, pos2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::{Harness, Node};
use synth_core::tabs::TABS;
use synth_ui::theme;

use super::tests::{harness, temp_dir};
use super::*;

type App = Harness<'static, SynthLabApp>;

/// What a screen reader is given about one node.
#[derive(Debug, Clone)]
struct Seen {
    id: String,
    role: Role,
    name: String,
    value: Option<String>,
    number: Option<(f64, Option<f64>, Option<f64>)>,
    toggled: bool,
    /// Where a help link goes.
    target: Option<String>,
    focusable: bool,
    disabled: bool,
    /// The nearest named or grouping ancestors, outermost first.
    region: Vec<String>,
    bounds: Rect,
}

/// The name as macOS takes it: a label's is its text.
fn name_of(node: &Node<'_>) -> String {
    let n = node.accesskit_node();
    let name = if n.label_comes_from_value() { n.value() } else { n.label() };
    name.unwrap_or_default()
}

fn see(node: &Node<'_>, region: &[String]) -> Seen {
    let n = node.accesskit_node();
    let b = n.bounding_box().map_or(Rect::NOTHING, |b| {
        Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))
    });
    Seen {
        id: format!("{:?}", n.id()),
        role: n.role(),
        name: name_of(node),
        value: n.value(),
        number: n.numeric_value().map(|v| (v, n.min_numeric_value(), n.max_numeric_value())),
        toggled: n.toggled().is_some() || n.is_selected().is_some(),
        target: n.data().author_id().map(str::to_owned),
        focusable: n.data().supports_action(Action::Focus),
        disabled: n.is_disabled(),
        region: region.to_vec(),
        bounds: b,
    }
}

fn walk(node: &Node<'_>, region: &mut Vec<String>, out: &mut Vec<Seen>) {
    for child in node.children() {
        let seen = see(&child, region);
        let groups = matches!(
            seen.role,
            Role::Region
                | Role::Group
                | Role::RadioGroup
                | Role::Menu
                | Role::Window
                | Role::Complementary
                | Role::Article
        );
        // The piano roll grid and the on-screen keyboard are Groups that are controls too.
        out.push(seen.clone());
        if groups {
            region.push(format!("{:?} {} {}", seen.role, seen.name, seen.id));
        }
        walk(&child, region, out);
        if groups {
            region.pop();
        }
    }
}

fn nodes(h: &App) -> Vec<Seen> {
    let mut out = Vec::new();
    walk(&h.root(), &mut Vec::new(), &mut out);
    out
}

/// Whether the node is something to operate. Scroll bars are left out: egui does not let them be
/// named, and a screen reader calls them what they are. Plain text takes clicks in egui (to be
/// selected) without being a control.
fn is_control(n: &Seen) -> bool {
    n.focusable
        || matches!(
            n.role,
            Role::Button
                | Role::Slider
                | Role::TextInput
                | Role::ComboBox
                | Role::Switch
                | Role::CheckBox
                | Role::RadioButton
                | Role::Tab
                | Role::Link
        )
}

/// Whether the node is one of the on-screen piano's keys, which are named by their notes. They are
/// no Tab stops: the computer keyboard plays the notes.
fn is_screen_key(n: &Seen) -> bool {
    let mut chars = n.name.chars().peekable();
    n.role == Role::Button && chars.next().is_some_and(|c| ('A'..='G').contains(&c)) && {
        chars.next_if_eq(&'#');
        chars.next_if_eq(&'-');
        chars.next().is_some_and(|c| c.is_ascii_digit()) && chars.next().is_none()
    }
}

/// Whether the arrow keys get to the node from the one of its group that Tab stops at.
fn reached_by_arrows(n: &Seen, all: &[Seen]) -> bool {
    matches!(n.role, Role::RadioButton | Role::Tab)
        && all.iter().any(|other| other.focusable && other.role == n.role && other.region == n.region)
}

/// Names, roles and values of every control, no name twice in one region, and nothing that the
/// keyboard cannot get to.
fn check_tree(state: &str, h: &App, problems: &mut Vec<String>) {
    let mut names: HashMap<(Vec<String>, String), (Role, Option<String>)> = HashMap::new();
    let all = nodes(h);
    for n in all.iter().filter(|n| is_control(n)) {
        let mut wrong = |what: &str| {
            problems.push(format!(
                "{state}: {what}: {:?} {:?} to {:?} at {:?} in {:?}",
                n.role, n.name, n.target, n.bounds, n.region
            ));
        };
        if n.name.trim().is_empty() {
            wrong("no name");
        }
        if !n.focusable && !n.disabled && !is_screen_key(n) && !reached_by_arrows(n, &all) {
            wrong("cannot be reached from the keyboard");
        }
        match n.role {
            Role::Slider => {
                if !matches!(n.number, Some((v, Some(min), Some(max))) if min <= v && v <= max) {
                    wrong("slider without its value and range");
                }
                if n.value.as_deref().is_none_or(str::is_empty) {
                    wrong("slider without a value in words");
                }
            }
            Role::Switch | Role::CheckBox | Role::RadioButton | Role::Tab => {
                if !n.toggled {
                    wrong("no on or off state");
                }
            }
            Role::TextInput | Role::ComboBox => {
                if n.value.is_none() {
                    wrong("no value");
                }
            }
            Role::Button | Role::Link => {}
            // The piano roll grid, which takes the keys itself.
            Role::Group if n.name.starts_with("Piano roll grid") => {}
            _ => wrong("a control with a role that does not say what it is"),
        }
        if n.role == Role::Link && n.target.is_none() {
            wrong("a link that does not say where it goes");
        }
        // A link may be repeated in running text, as long as each goes to the same place.
        let this = (n.role, n.target.clone());
        if let Some(other) = names.insert((n.region.clone(), n.name.clone()), this.clone())
            && !(n.role == Role::Link && other == this)
        {
            wrong("two controls with one name in a region");
        }
    }
}

fn press_tab(h: &mut App, back: bool) -> Option<Seen> {
    let modifiers = if back { Modifiers::SHIFT } else { Modifiers::NONE };
    h.key_press_modifiers(modifiers, Key::Tab);
    h.run_steps(3);
    let focused = h.root().children_recursive().find(|n| n.accesskit_node().is_focused())?;
    // The root has the focus when nothing else does.
    (focused.accesskit_node().role() != Role::Window || focused.accesskit_node().parent().is_some())
        .then(|| see(&focused, &[]))
}

/// Whether `shape` holds a ring of the focus colour round `bounds`.
fn find(shape: &Shape, colour: egui::Color32, bounds: Rect, clip: Rect) -> bool {
    match shape {
        Shape::Vec(shapes) => shapes.iter().any(|s| find(s, colour, bounds, clip)),
        Shape::Rect(r) => {
            r.stroke.color == colour
                && r.stroke.width >= theme::FOCUS_RING_WIDTH
                && r.rect.expand(1.0).contains_rect(bounds)
                && bounds.expand(8.0).contains_rect(r.rect)
                && clip.intersects(bounds)
        }
        _ => false,
    }
}

/// Whether a focus ring is painted round `bounds`, where it can be seen.
fn ringed(h: &App, bounds: Rect) -> bool {
    let colour = theme::palette(&h.ctx).focus;
    let screen = h.ctx.content_rect();
    screen.intersects(bounds) && h.output().shapes.iter().any(|s| find(&s.shape, colour, bounds, s.clip_rect))
}

/// Tabs round the whole window and back. Returns the stops in Tab order.
fn check_keyboard(state: &str, h: &mut App, problems: &mut Vec<String>) -> Vec<Seen> {
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(3);
    let mut stops: Vec<Seen> = Vec::new();
    let mut ids = HashSet::new();
    for _ in 0..400 {
        // Between the last widget and the first there is a frame with nothing focused.
        let Some(stop) = press_tab(h, false) else {
            if stops.is_empty() {
                continue;
            }
            break;
        };
        if !ids.insert(stop.id.clone()) {
            break;
        }
        if !ringed(h, stop.bounds) {
            problems.push(format!(
                "{state}: focus cannot be seen on {:?} {:?} at {:?}",
                stop.role, stop.name, stop.bounds
            ));
        }
        stops.push(stop);
    }
    for n in nodes(h).iter().filter(|n| n.focusable && !n.disabled) {
        if !ids.contains(&n.id) {
            problems.push(format!("{state}: Tab does not reach {:?} {:?}", n.role, n.name));
        }
    }
    // It comes round: the key after the last stop is the first again, within two presses.
    let again = press_tab(h, false).or_else(|| press_tab(h, false));
    if again.as_ref().map(|s| &s.id).is_none_or(|id| !ids.contains(id)) {
        problems.push(format!("{state}: Tab is trapped after the last control"));
    }
    // Shift+Tab goes the other way through the same stops.
    let mut back = Vec::new();
    for _ in 0..stops.len() + 2 {
        if let Some(stop) = press_tab(h, true) {
            back.push(stop.id);
        }
    }
    let forward: Vec<&String> = stops.iter().map(|s| &s.id).collect();
    let mut unique = HashSet::new();
    back.retain(|id| unique.insert(id.clone()));
    let missed = forward.iter().filter(|id| !unique.contains(**id)).count();
    if missed > 0 {
        problems.push(format!("{state}: Shift+Tab misses {missed} controls"));
    }
    if let Some(start) = back.iter().position(|id| Some(&id) == forward.last().map(|v| &**v).as_ref()) {
        let reversed: Vec<&String> = back[start..].iter().chain(&back[..start]).collect();
        if !reversed.iter().copied().eq(forward.iter().rev().copied()) {
            problems.push(format!("{state}: Shift+Tab is not the reverse of Tab"));
        }
    }
    stops
}

fn app(tag: &str) -> (App, PathBuf) {
    let dir = temp_dir(tag);
    let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
    h.run_steps(3);
    (h, dir)
}

fn show_tab(h: &mut App, tab: TabId) {
    h.state_mut().tabs.select(tab);
    h.run_steps(4);
}

fn press(h: &mut App, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click_accesskit();
    h.run_steps(4);
}

fn set_param(h: &mut App, id: ParamId, value: synth_core::params::ParamValue) {
    h.state_mut().editor.patch.set_param(id, value).unwrap();
    h.run_steps(4);
}

/// Audits the window as it is, after checking that it is in the state meant: `open` is a node
/// that is only there when it is.
fn audit(state: &str, open: (Role, &str), h: &mut App, problems: &mut Vec<String>) {
    let (role, name) = open;
    assert!(h.query_all_by_role_and_label(role, name).next().is_some(), "{state}: no {role:?} {name:?}");
    check_tree(state, h, problems);
    check_keyboard(state, h, problems);
}

fn assert_clean(problems: &[String]) {
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

/// A control that only `tab` has.
fn only_on(tab: TabId) -> (Role, &'static str) {
    match tab {
        TabId::Sound => (Role::Button, "Help: Oscillators"),
        TabId::Shape => (Role::Button, "Help: Filter"),
        TabId::Modulation => (Role::Button, "Help: LFO"),
        TabId::Effects => (Role::Button, "Help: Distortion"),
        TabId::Composition => (Role::Button, "Add track"),
    }
}

#[test]
fn every_tab() {
    let (mut h, dir) = app("a11y-tabs");
    let mut problems = Vec::new();
    for tab in TABS {
        show_tab(&mut h, tab);
        audit(tab.label(), only_on(tab), &mut h, &mut problems);
    }
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_tabs_with_their_other_controls() {
    use synth_core::params::ParamValue::Bool;
    let (mut h, dir) = app("a11y-variants");
    let mut problems = Vec::new();
    set_param(&mut h, ParamId::LfoSync, Bool(true));
    show_tab(&mut h, TabId::Modulation);
    let division = ParamId::LfoDivision.def().label;
    audit("synced LFO", (Role::ComboBox, division), &mut h, &mut problems);
    h.get_by_role_and_label(Role::ComboBox, ParamId::LfoDivision.def().label).click_accesskit();
    h.run_steps(4);
    audit("LFO division list", (Role::Button, "1/16"), &mut h, &mut problems);
    h.key_press(Key::Escape);
    h.run_steps(3);
    set_param(&mut h, ParamId::DelaySync, Bool(true));
    show_tab(&mut h, TabId::Effects);
    let division = ParamId::DelayDivision.def().label;
    audit("synced delay", (Role::ComboBox, division), &mut h, &mut problems);

    show_tab(&mut h, TabId::Composition);
    // Two tracks with one name: their rows still tell them apart.
    h.state_mut().editor.project.add_track();
    let id = h.state().editor.project.selected_track_id().to_owned();
    h.state_mut().editor.project.rename_track(&id, "Track 1");
    h.run_steps(4);
    audit("two tracks", (Role::Group, "Track row 2: Track 1"), &mut h, &mut problems);
    h.get_by_role_and_label(Role::ComboBox, "Snap").click_accesskit();
    h.run_steps(4);
    audit("snap list", (Role::Button, "1/32 triplet"), &mut h, &mut problems);
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_menu() {
    let (mut h, dir) = app("a11y-menus");
    let mut problems = Vec::new();
    for (title, items) in shell::MENUS {
        // "Help" is the last menu's name and nothing else's.
        press(&mut h, title);
        let item = items.last().unwrap().label();
        let open = h.query_all_by_label_contains(item).next().is_some();
        assert!(open, "the {title} menu is not open: no {item:?}");
        check_tree(&format!("{title} menu"), &h, &mut problems);
        check_keyboard(&format!("{title} menu"), &mut h, &mut problems);
        h.key_press(Key::Escape);
        h.run_steps(3);
    }
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_preset_list_and_dialogs() {
    let (mut h, dir) = app("a11y-presets");
    let mut problems = Vec::new();
    press(&mut h, "Save as…");
    audit("save preset", (Role::Window, "Save preset as"), &mut h, &mut problems);
    press(&mut h, "Save");
    // A preset of the user's own adds Rename and Delete.
    audit("user preset", (Role::Button, "Delete"), &mut h, &mut problems);
    h.get_by_role_and_label(Role::ComboBox, synth_ui::presets::PRESET_SELECT_LABEL).click_accesskit();
    h.run_steps(4);
    audit("preset list", (Role::Button, "Acid Squelch"), &mut h, &mut problems);
    h.key_press(Key::Escape);
    h.run_steps(3);
    for (button, window) in
        [("Rename…", "Rename preset"), ("Import…", "Import preset"), ("Export…", "Export preset")]
    {
        press(&mut h, button);
        audit(window, (Role::Window, window), &mut h, &mut problems);
        press(&mut h, "Cancel");
    }
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_project_panel_and_dialogs() {
    let (mut h, dir) = app("a11y-project");
    let mut problems = Vec::new();
    press(&mut h, synth_ui::project_menu::PROJECT_BUTTON_LABEL);
    audit("project panel", (Role::Button, "Open file…"), &mut h, &mut problems);
    for (button, window) in [("Open file…", "Open project"), ("Save as…", "Save project as")] {
        // The preset bar has a "Save as…" too; the panel's is the one in its window.
        let n = h.get_all_by_role_and_label(Role::Button, button).last().unwrap();
        n.click_accesskit();
        h.run_steps(4);
        audit(window, (Role::Window, window), &mut h, &mut problems);
        press(&mut h, "Cancel");
    }
    h.state_mut().editor.project.set_tempo(97.0);
    press(&mut h, "New project");
    audit("discard question", (Role::Button, "Start new project"), &mut h, &mut problems);
    // The question about opening a file.
    let path = dir.join("song.synthlab.json");
    let project = synth_core::contracts::Project::default();
    std::fs::write(&path, synth_core::project_file::serialise_project(&project, "2026-05-05T10:00:00.000Z"))
        .unwrap();
    let app = h.state_mut();
    app.project_menu.open_requested(&path, &mut app.editor.project, &mut app.project_file);
    h.run_steps(4);
    let answer = (Role::Button, synth_ui::project_menu::DISCARD_AND_OPEN_LABEL);
    audit("open file question", answer, &mut h, &mut problems);
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_help_drawer() {
    let (mut h, dir) = app("a11y-help");
    let mut problems = Vec::new();
    press(&mut h, shell::HELP_BUTTON_LABEL);
    audit("help index", (Role::Link, "Filter cutoff"), &mut h, &mut problems);
    for (id, title) in [
        ("filter", "Filter"),
        ("filter-cutoff", "Filter cutoff"),
        ("oscillators", "Oscillators"),
        ("lfo", "LFO and modulation"),
        ("keyboard", "Keyboard"),
    ] {
        h.state_mut().open_help(id);
        h.run_steps(4);
        audit(&format!("help on {id}"), (Role::Heading, title), &mut h, &mut problems);
    }
    h.state_mut().open_help("filter");
    h.run_steps(4);
    h.get_all_by_label("Set it up").next().unwrap().click_accesskit();
    h.run_steps(4);
    let heard = (Role::Button, "A/B: now hearing the experiment (B)");
    audit("an experiment under way", heard, &mut h, &mut problems);
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every entry of the help, not only those audited above.
#[test]
fn help_links_with_one_name_go_to_one_place() {
    let (mut h, dir) = app("a11y-links");
    press(&mut h, shell::HELP_BUTTON_LABEL);
    let mut entries: Vec<String> = nodes(&h).into_iter().filter_map(|n| n.target).collect();
    entries.sort();
    entries.dedup();
    assert!(entries.len() > 50, "the index links to {} entries", entries.len());
    let mut problems = Vec::new();
    check_tree("help index", &h, &mut problems);
    let mut seen = HashSet::new();
    for id in &entries {
        h.state_mut().open_help(id);
        h.run_steps(3);
        check_tree(&format!("help on {id}"), &h, &mut problems);
        let links: Vec<(String, Option<String>)> =
            nodes(&h).into_iter().filter(|n| n.role == Role::Link).map(|n| (n.name, n.target)).collect();
        seen.insert(links);
    }
    // The drawer did move from entry to entry.
    assert!(seen.len() > 10, "{} different sets of links", seen.len());
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The top of the tab bar, which is the height of everything above the tabs.
fn tabs_top(h: &App) -> f32 {
    h.get_by_role_and_label(Role::Tab, TabId::Sound.label()).rect().top()
}

/// At base 0846980 the piano roll ran 14 px past the window at these sizes; the other tabs fitted.
const COMPOSITION_OVERFLOW_AT_BASE: f32 = 15.0;

/// At 1280 wide an edit, or a preset of the user's own, leaves the top bar one row, so nothing
/// below it moves, and the tabs do not scroll. (Messages are in the next test.)
#[test]
fn every_tab_fits_the_window_and_an_edit_moves_nothing() {
    use synth_core::params::ParamValue::Number;
    for height in [800.0, 720.0] {
        let (mut h, dir) = app("a11y-fit");
        h.set_size(egui::vec2(1280.0, height));
        h.run_steps(4);
        let top = tabs_top(&h);
        let mut problems = Vec::new();
        for state in ["unedited", "edited", "a user preset, edited and saved"] {
            match state {
                "unedited" => {}
                "edited" => set_param(&mut h, ParamId::FilterCutoff, Number(500.0)),
                _ => {
                    press(&mut h, "Save as…");
                    press(&mut h, "Save");
                    set_param(&mut h, ParamId::FilterCutoff, Number(700.0));
                    let app = h.state_mut();
                    app.persistence.flush(&app.editor.project, std::time::Instant::now());
                    h.run_steps(4);
                    h.get_by_role_and_label(Role::Button, "Delete");
                    assert_announced(&h, "Saved");
                }
            }
            if state != "unedited" {
                h.get_by_label("edited");
            }
            for tab in TABS {
                show_tab(&mut h, tab);
                let over = shell::tab_body_overflow(&h.ctx);
                let allowed = if tab == TabId::Composition { COMPOSITION_OVERFLOW_AT_BASE } else { 0.0 };
                if over > allowed {
                    problems.push(format!("{height} {state}: {} scrolls by {over}", tab.label()));
                }
                if (tabs_top(&h) - top).abs() > 0.5 {
                    problems.push(format!("{height} {state}: the top bar is {} taller", tabs_top(&h) - top));
                }
            }
            let audio = h.get_by_role_and_label(Role::Button, "Audio on").rect();
            let help = h.get_by_role_and_label(Role::Button, shell::HELP_BUTTON_LABEL).rect();
            if (audio.top() - help.top()).abs() > 0.5 || help.right() > 1280.0 {
                problems.push(format!("{height} {state}: Help is not at the end of the first row: {help:?}"));
            }
        }
        assert_clean(&problems);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A project notice, a saved user preset, a preset message and an audio error at once: at 1280 the
/// top bar stays one row, and at any width nothing is pushed off the window.
#[test]
fn a_long_message_is_cut_short_and_pushes_nothing_off_the_window() {
    let short = "Audio could not start: no output device".to_owned();
    let long = format!("no audio output device {}", "and more besides ".repeat(30));
    for width in [1280.0, shell::MIN_WINDOW_SIZE.x] {
        let (mut plain, plain_dir) = app("a11y-long-plain");
        plain.set_size(egui::vec2(width, 800.0));
        plain.run_steps(4);
        let one_row = tabs_top(&plain);
        let dir = temp_dir("a11y-long");
        std::fs::create_dir_all(&dir).unwrap();
        // An autosave that cannot be read leaves a notice beside the Project button.
        std::fs::write(dir.join("project.json"), "{ not json").unwrap();
        let mut h = harness(SynthLabApp::with_data_dir(Some(dir.clone())));
        h.set_size(egui::vec2(width, 800.0));
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Dismiss project notice");
        let check = |h: &mut App, state: &str| {
            h.run_steps(4);
            let screen = h.ctx.content_rect();
            let top = tabs_top(h);
            for n in nodes(h).iter().filter(|n| is_control(n) && n.bounds.top() < top) {
                assert!(screen.contains_rect(n.bounds), "{width} {state}: {:?} is at {:?}", n.name, n.bounds);
            }
            if width >= 1280.0 {
                assert!((top - one_row).abs() < 0.5, "{state}: the tabs moved from {one_row} to {top}");
            }
        };
        check(&mut h, "a project notice");
        press(&mut h, "Save as…");
        press(&mut h, "Save");
        h.get_by_role_and_label(Role::Button, "Delete");
        check(&mut h, "and a user preset");
        // Audio that has failed to start is off.
        h.state_mut().app.set_audio(AudioState::Off);
        for error in [&short, &long] {
            h.state_mut().audio_error = Some(error.clone());
            check(&mut h, "and an audio error");
            // In full for a screen reader, however it is cut on screen.
            assert_announced(&h, error);
        }
        let missing = dir.join(format!("{}.json", "long-name-".repeat(20)));
        let app = h.state_mut();
        app.preset_menu.import_file(&missing, &mut app.presets, &mut app.editor.patch);
        check(&mut h, "and a long preset message");
        assert_announced(&h, &"long-name-".repeat(20));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&plain_dir);
    }
}

/// The smallest window, and one narrow enough for the help drawer to float over the tab.
#[test]
fn small_windows() {
    let (mut h, dir) = app("a11y-small");
    let mut problems = Vec::new();
    h.set_size(shell::MIN_WINDOW_SIZE);
    h.run_steps(4);
    for tab in TABS {
        show_tab(&mut h, tab);
        audit(&format!("{} at the smallest size", tab.label()), only_on(tab), &mut h, &mut problems);
    }
    h.set_size(egui::vec2(880.0, 700.0));
    show_tab(&mut h, TabId::Shape);
    press(&mut h, shell::HELP_BUTTON_LABEL);
    audit("help over the tab", (Role::Button, "Close help"), &mut h, &mut problems);
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_on_screen_keyboard_has_the_width_beside_the_output() {
    let (h, dir) = app("a11y-keyboard-width");
    let left = h.get_by_label("Scroll keyboard left").rect();
    let right = h.get_by_label("Scroll keyboard right").rect();
    assert!(right.left() - left.right() > 600.0, "{left:?} {right:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where a stop is on the screen, numbered in the order the window is read.
fn zone(n: &Seen, all: &[Seen]) -> u8 {
    let top_of = |name: &str| all.iter().find(|a| a.name == name).map(|a| a.bounds.top());
    let tabs = all.iter().find(|a| a.role == Role::Tab).unwrap().bounds;
    // The note readout is the second line of the keyboard's controls.
    let pinned = top_of("Notes playing").unwrap() - 30.0;
    let drawer = all.iter().find(|a| a.role == Role::Complementary).map(|a| a.bounds);
    match n.role {
        Role::Tab => 2,
        _ if n.bounds.top() < tabs.top() => u8::from(n.bounds.top() > 30.0),
        _ if n.bounds.top() >= pinned => 5,
        _ if drawer.is_some_and(|d| d.contains(n.bounds.center())) => 4,
        _ => 3,
    }
}

#[test]
fn tab_follows_the_order_the_window_is_read_in() {
    let (mut h, dir) = app("a11y-order");
    let mut problems = Vec::new();
    for help in [false, true] {
        if help {
            press(&mut h, shell::HELP_BUTTON_LABEL);
        }
        for tab in TABS {
            show_tab(&mut h, tab);
            let state = format!("{} (help {help})", tab.label());
            let stops = check_keyboard(&state, &mut h, &mut problems);
            let all = nodes(&h);
            let zones: Vec<u8> = stops.iter().map(|s| zone(s, &all)).collect();
            if !zones.is_sorted() {
                problems.push(format!("{state}: out of order, zones {zones:?}"));
            }
            // Menu bar, top bar, tabs, tab body, the drawer when open, keyboard and output.
            for z in [0, 1, 2, 3, 5].into_iter().chain(help.then_some(4)) {
                assert!(zones.contains(&z), "{state}: nothing in zone {z}");
            }
            // In the body, sections are taken from left to right.
            let sections: Vec<f32> = stops
                .iter()
                .filter(|s| zone(s, &all) == 3)
                .filter_map(|s| {
                    all.iter()
                        .find(|a| a.role == Role::Region && a.bounds.contains(s.bounds.center()))
                        .map(|a| a.bounds.left())
                })
                .collect();
            if !help && !sections.is_sorted() {
                problems.push(format!("{state}: sections out of order {sections:?}"));
            }
        }
    }
    assert_clean(&problems);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The text of every polite live region.
fn announced(h: &App) -> Vec<String> {
    h.root()
        .children_recursive()
        .filter(|n| n.accesskit_node().live() == Live::Polite)
        .map(|n| name_of(&n))
        .filter(|name| !name.is_empty())
        .collect()
}

#[track_caller]
fn assert_announced(h: &App, part: &str) {
    let all = announced(h);
    assert!(all.iter().any(|t| t.contains(part)), "{part:?} is not announced: {all:?}");
}

#[test]
fn status_text_is_in_polite_live_regions() {
    let (mut h, dir) = app("a11y-live");
    assert_announced(&h, "Audio is on");
    h.state_mut().app.set_audio(AudioState::Off);
    h.state_mut().audio_error = Some("no audio output device".into());
    h.step();
    assert_announced(&h, "Audio is off");
    assert_announced(&h, "no audio output device");
    // Keys and clicks would try the device while audio is off.
    h.state_mut().app.set_audio(AudioState::On);

    h.state_mut().editor.project.set_tempo(97.0);
    h.run_steps(2);
    assert_announced(&h, "Saving\u{2026}");

    let bad = dir.join("bad.synthlab.json");
    std::fs::write(&bad, "{ not json").unwrap();
    let app = h.state_mut();
    app.project_menu.open_requested(&bad, &mut app.editor.project, &mut app.project_file);
    h.run_steps(3);
    press(&mut h, synth_ui::project_menu::DISCARD_AND_OPEN_LABEL);
    assert_announced(&h, "Could not open this file");
    press(&mut h, "Close");

    let app = h.state_mut();
    app.preset_menu.import_file(&dir.join("gone.json"), &mut app.presets, &mut app.editor.patch);
    h.run_steps(3);
    assert_announced(&h, "nothing was imported");

    show_tab(&mut h, TabId::Composition);
    let grid = h.get_by_label_contains("Piano roll grid");
    grid.focus();
    h.run_steps(3);
    // Keyboard entry: a cursor, then a note at it.
    h.key_press(Key::Enter);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    let status = h.get_by_role_and_label(Role::Status, piano_roll::STATUS_LABEL).accesskit_node().value();
    let status = status.unwrap().trim_end_matches('\u{200b}').to_owned();
    assert_ne!(status, "");
    assert_announced(&h, &status);

    show_tab(&mut h, TabId::Shape);
    h.get_by_label("Cutoff").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    h.get_by_label("Cutoff value").type_text("lots");
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    let alert = h.get_by_role(Role::Alert);
    assert_ne!(name_of(&alert), "");
    assert_eq!(alert.accesskit_node().live(), Live::Polite);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_screen_reader_can_press_an_on_screen_key() {
    let (mut h, dir) = app("a11y-keys");
    h.get_by_role_and_label(Role::Button, "C4").click_accesskit();
    // One frame: the harness steps a quarter of a second at a time.
    h.run_steps(1);
    assert_eq!(h.state().notes.borrow().held().collect::<Vec<_>>(), vec![60]);
    // Let go after a moment.
    h.run_steps(4);
    assert_eq!(h.state().notes.borrow().held_count(), 0);
    assert_eq!(h.state().notes.borrow().last(), Some(60));
    let _ = std::fs::remove_dir_all(&dir);
}
