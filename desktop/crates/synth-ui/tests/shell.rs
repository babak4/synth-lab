//! App shell tests (plan R4.2), the egui counterpart of the JS `tabs.spec.ts` layout checks: tabs,
//! pinned zones in view at every size, the help drawer reflow, menus and shortcuts.

use egui::accesskit::Role;
use egui::{Key, Modifiers, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use synth_core::tabs::{TABS, TabId};
use synth_ui::shell::{
    self, AudioStatus, DEFAULT_WINDOW_SIZE, HELP_BUTTON_LABEL, HELP_DRAWER_WIDTH, MIN_WINDOW_SIZE,
    MenuCommand, Placeholders, ShellAction, ShellModel,
};

#[derive(Default)]
struct State {
    model: ShellModel,
    actions: Vec<ShellAction>,
}

fn harness(model: ShellModel, size: Vec2) -> Harness<'static, State> {
    let mut harness = Harness::builder().with_size(size).build_ui_state(
        |ui, state: &mut State| {
            let actions = shell::show(ui, &state.model, &mut Placeholders);
            state.actions.extend(actions);
        },
        State { model, actions: Vec::new() },
    );
    harness.run();
    harness.state_mut().actions.clear();
    harness
}

fn take(harness: &mut Harness<'_, State>) -> Vec<ShellAction> {
    std::mem::take(&mut harness.state_mut().actions)
}

fn rect_of(harness: &Harness<'_, State>, label: &str) -> Rect {
    harness.get_by_label(label).rect()
}

fn assert_in_view(rect: Rect, size: Vec2, what: &str) {
    assert!(rect.min.x >= 0.0 && rect.min.y >= 0.0, "{what} starts off screen: {rect:?}");
    assert!(
        rect.max.x <= size.x + 0.5 && rect.max.y <= size.y + 0.5,
        "{what} ends off screen: {rect:?} in {size:?}"
    );
}

#[test]
fn every_tab_is_a_tab_and_only_the_selected_one_is_selected() {
    let harness = harness(ShellModel { tab: TabId::Shape, ..ShellModel::default() }, DEFAULT_WINDOW_SIZE);
    let tabs: Vec<_> = harness.get_all_by_role(Role::Tab).collect();
    assert_eq!(tabs.len(), TABS.len());
    for tab in TABS {
        let node = harness.get_by_role_and_label(Role::Tab, tab.label());
        let selected = node.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True);
        assert_eq!(selected, tab == TabId::Shape, "{}", tab.label());
    }
}

#[test]
fn clicking_a_tab_selects_it() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    harness.get_by_role_and_label(Role::Tab, "Effects").click();
    harness.run();
    assert_eq!(take(&mut harness), [ShellAction::SelectTab(TabId::Effects)]);
}

#[test]
fn the_selected_tab_shows_its_sections() {
    let harness = harness(ShellModel { tab: TabId::Shape, ..ShellModel::default() }, DEFAULT_WINDOW_SIZE);
    for title in ["Filter envelope", "Filter", "Amp envelope"] {
        harness.get_by_label(title);
    }
    assert!(harness.query_by_label("Oscillators").is_none(), "hidden tabs are not drawn");
}

#[test]
fn arrows_home_and_end_move_between_tabs_while_one_has_focus() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    harness.key_press(Key::ArrowRight);
    harness.run();
    assert_eq!(take(&mut harness), [], "arrows belong to the keyboard player unless a tab has focus");

    harness.get_by_role_and_label(Role::Tab, "Sound").focus();
    harness.run();
    for (key, expected) in [
        (Key::ArrowRight, TabId::Shape),
        (Key::ArrowLeft, TabId::Composition),
        (Key::End, TabId::Composition),
        (Key::Home, TabId::Sound),
    ] {
        harness.key_press(key);
        harness.run();
        assert_eq!(take(&mut harness), [ShellAction::SelectTab(expected)], "{key:?} from Sound");
    }
}

#[test]
fn pinned_zones_stay_in_view_on_every_tab_at_every_size() {
    for size in [DEFAULT_WINDOW_SIZE, vec2(1280.0, 720.0), MIN_WINDOW_SIZE] {
        for help_open in [false, true] {
            for tab in TABS {
                let harness = harness(ShellModel { tab, help_open, ..ShellModel::default() }, size);
                let what = format!("{} at {size:?}, help {help_open}", tab.label());
                for label in ["Keyboard", "Output", "Start audio"] {
                    assert_in_view(rect_of(&harness, label), size, &format!("{label} on {what}"));
                }
                for label in ["Sound", "Composition"] {
                    let rect = harness.get_by_role_and_label(Role::Tab, label).rect();
                    assert_in_view(rect, size, &format!("{label} tab on {what}"));
                }
            }
        }
    }
}

#[test]
fn the_help_drawer_narrows_the_tab_body_in_a_wide_window() {
    let size = DEFAULT_WINDOW_SIZE;
    let harness = harness(ShellModel { help_open: true, ..ShellModel::default() }, size);
    let drawer = rect_of(&harness, "Help arrives with phase R6.");
    assert!(drawer.min.x >= size.x - HELP_DRAWER_WIDTH - 1.0, "drawer at the right edge: {drawer:?}");
    let body = harness.get_by_label("Oscillators").rect();
    assert!(body.max.x < drawer.min.x, "the body sits left of the drawer");
    // The drawer stops above the pinned band, which keeps the full width.
    assert!(drawer.max.y <= rect_of(&harness, "Output").min.y);
}

#[test]
fn closed_help_draws_no_drawer() {
    let harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    assert!(harness.query_by_label("Help arrives with phase R6.").is_none());
}

#[test]
fn the_output_strip_sits_beside_the_keyboard_when_wide_and_above_it_when_narrow() {
    let wide = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    assert!(rect_of(&wide, "Output").min.x > rect_of(&wide, "Keyboard").max.x);

    let narrow = harness(ShellModel::default(), MIN_WINDOW_SIZE);
    assert!(rect_of(&narrow, "Output").max.y < rect_of(&narrow, "Keyboard").min.y);
}

#[test]
fn the_audio_button_shows_the_audio_state() {
    for (audio, label, pressed) in [
        (AudioStatus::Off, "Start audio", false),
        (AudioStatus::Starting, "Starting…", false),
        (AudioStatus::On, "Audio on", true),
    ] {
        let mut harness = harness(ShellModel { audio, ..ShellModel::default() }, DEFAULT_WINDOW_SIZE);
        let node = harness.get_by_role_and_label(Role::Button, label);
        assert_eq!(
            node.accesskit_node().toggled().is_some_and(|t| t == egui::accesskit::Toggled::True),
            pressed
        );
        node.click();
        harness.run();
        let expected: &[ShellAction] =
            if audio == AudioStatus::Starting { &[] } else { &[ShellAction::ToggleAudio] };
        assert_eq!(take(&mut harness), expected, "{label}");
    }
}

#[test]
fn shortcuts_send_menu_commands() {
    let mut harness =
        harness(ShellModel { can_undo: true, can_redo: true, ..ShellModel::default() }, DEFAULT_WINDOW_SIZE);
    for (modifiers, key, command) in [
        (Modifiers::COMMAND, Key::Num2, MenuCommand::ShowTab(TabId::Shape)),
        (Modifiers::COMMAND, Key::S, MenuCommand::SaveProject),
        (Modifiers::COMMAND | Modifiers::SHIFT, Key::S, MenuCommand::SaveProjectAs),
        (Modifiers::COMMAND, Key::Z, MenuCommand::Undo),
        (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, MenuCommand::Redo),
    ] {
        harness.key_press_modifiers(modifiers, key);
        harness.run();
        assert_eq!(take(&mut harness), [ShellAction::Menu(command)], "{modifiers:?} {key:?}");
    }
}

#[test]
fn undo_and_redo_do_nothing_when_there_is_nothing_to_undo() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    harness.run();
    assert_eq!(take(&mut harness), []);
}

#[test]
fn menus_list_their_commands() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    for title in ["File", "Edit", "View"] {
        harness.get_by_role_and_label(Role::Button, title);
    }
    // The last menu; the top bar's button has a name of its own.
    harness.get_by_role_and_label(Role::Button, "Help");
    harness.get_by_role_and_label(Role::Button, HELP_BUTTON_LABEL);
    harness.get_by_role_and_label(Role::Button, "File").click();
    harness.run();
    harness.get_by_label_contains("Open project…").click();
    harness.run();
    assert_eq!(take(&mut harness), [ShellAction::Menu(MenuCommand::OpenProject)]);
}

#[test]
fn settings_has_nothing_to_show_so_it_cannot_be_chosen() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    harness.run();
    assert_eq!(take(&mut harness), []);
    harness.get_by_role_and_label(Role::Button, "Synth Lab").click();
    harness.run();
    let settings = harness.get_by_label_contains("Settings…");
    assert!(settings.accesskit_node().is_disabled());
    settings.click();
    harness.run();
    assert_eq!(take(&mut harness), []);
}

#[test]
fn the_help_button_toggles_the_drawer() {
    let mut harness = harness(ShellModel::default(), DEFAULT_WINDOW_SIZE);
    harness.get_by_role_and_label(Role::Button, HELP_BUTTON_LABEL).click();
    harness.run();
    assert_eq!(take(&mut harness), [ShellAction::Menu(MenuCommand::ToggleHelp)]);
}

#[test]
fn with_a_native_menu_the_window_has_no_menu_bar_and_takes_no_shortcuts() {
    let model = ShellModel { native_menu: true, can_undo: true, can_redo: true, ..ShellModel::default() };
    let mut harness = harness(model, DEFAULT_WINDOW_SIZE);
    for title in ["File", "Edit", "View"] {
        assert!(harness.query_by_role_and_label(Role::Button, title).is_none(), "{title}");
    }
    // Only the top bar's button for the help drawer is left.
    assert!(harness.query_by_role_and_label(Role::Button, "Help").is_none());
    harness.get_by_role_and_label(Role::Button, HELP_BUTTON_LABEL);
    for (modifiers, key) in [
        (Modifiers::COMMAND, Key::Num2),
        (Modifiers::COMMAND, Key::S),
        (Modifiers::COMMAND, Key::Z),
        (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
        (Modifiers::COMMAND, Key::Q),
    ] {
        harness.key_press_modifiers(modifiers, key);
    }
    harness.run();
    assert_eq!(take(&mut harness), []);
}
