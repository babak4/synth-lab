//! The app shell and fixed-viewport tabbed layout (ports `App.tsx`, `Workspace.tsx`, `Zones.tsx`,
//! `TopBar.tsx` and `OutputStrip.tsx`; plan R4.2, JS T2.1 and T2.7).
//!
//! From the top: the menu bar (unless the platform has its own), the top bar, the tab bar, then
//! the tab body, which is the only part that scrolls. The output strip and the keyboard zone are
//! pinned at the bottom on every tab. The help drawer sits beside the tab body and above the
//! pinned band, so opening it narrows the body; in a window narrower than
//! [`DRAWER_OVERLAY_BELOW`] it floats over the body instead.
//!
//! The shell owns no app state. It draws from a [`ShellModel`], calls [`ShellSlots`] for the
//! content of each zone, and returns what the user asked for as [`ShellAction`]s, which the app
//! applies to its stores. That keeps it testable without audio or stores.

use egui::accesskit::Role;
use egui::{
    Align, Button, CentralPanel, Context, Frame, Id, Key, KeyboardShortcut, Layout, Modifiers, Panel, Pos2,
    Rect, ScrollArea, Sense, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use synth_core::params::SECTIONS;
use synth_core::tabs::{TABS, TabId};

/// The window opens at this size; nothing scrolls at it (JS `tabs.spec.ts` checks 1280 × 720 and × 800).
pub const DEFAULT_WINDOW_SIZE: Vec2 = vec2(1280.0, 800.0);
/// The window cannot be made smaller than this. Below 720 high, a tab body may scroll inside itself.
pub const MIN_WINDOW_SIZE: Vec2 = vec2(960.0, 600.0);
/// Width of the help drawer (`help.css`).
pub const HELP_DRAWER_WIDTH: f32 = 380.0;
/// Narrower than this, the open help drawer floats over the tab body rather than narrowing it.
pub const DRAWER_OVERLAY_BELOW: f32 = 900.0;
/// From this width the output strip sits to the right of the keyboard, below it directly above (`layout.css`).
pub const OUTPUT_BESIDE_KEYBOARD_FROM: f32 = 1240.0;
/// Width of the output strip when it sits beside the keyboard.
pub const OUTPUT_STRIP_WIDTH: f32 = 440.0;

/// The accessible name of the top bar's button for the help drawer, which reads "Help".
pub const HELP_BUTTON_LABEL: &str = "Help drawer";

/// The width the Help button needs at the end of the top bar.
const HELP_BUTTON_ROOM: f32 = 56.0;

/// The pinned band's height before it has been measured.
const PINNED_HEIGHT_GUESS: f32 = 160.0;

fn overflow_id() -> Id {
    Id::unique("synth-ui::shell::tab-overflow")
}

/// How much taller the tab body's content was than the room for it, last frame: above zero the tab
/// scrolls.
pub fn tab_body_overflow(ctx: &Context) -> f32 {
    ctx.data(|d| d.get_temp(overflow_id())).unwrap_or(0.0)
}

/// The audio state shown by the top bar's audio button (JS `AudioButton`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioStatus {
    #[default]
    Off,
    Starting,
    On,
}

impl AudioStatus {
    fn button_label(self) -> &'static str {
        match self {
            AudioStatus::Off => "Start audio",
            AudioStatus::Starting => "Starting…",
            AudioStatus::On => "Audio on",
        }
    }

    /// What a screen reader is told when the state changes; the button's label says what a press
    /// would do as much as how things are.
    fn announcement(self) -> &'static str {
        match self {
            AudioStatus::Off => "Audio is off",
            AudioStatus::Starting => "Audio is starting",
            AudioStatus::On => "Audio is on",
        }
    }
}

/// What the shell draws from. The app fills it from its stores each frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about the app")]
pub struct ShellModel {
    pub tab: TabId,
    pub audio: AudioStatus,
    pub help_open: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// The platform shows [`MENUS`] in its own menu bar and owns their shortcuts, so the shell
    /// draws no menu bar and takes none.
    pub native_menu: bool,
}

/// A request from the shell to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    SelectTab(TabId),
    /// The audio button: start audio when off, stop it when on.
    ToggleAudio,
    Menu(MenuCommand),
}

/// A menu item. Each has the standard macOS shortcut where one exists (Cmd is Ctrl off macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    About,
    Settings,
    Quit,
    NewProject,
    OpenProject,
    SaveProject,
    SaveProjectAs,
    ImportPreset,
    ExportPreset,
    Undo,
    Redo,
    ShowTab(TabId),
    ToggleHelp,
    ToggleFullScreen,
    HelpIndex,
}

impl MenuCommand {
    pub fn label(self) -> &'static str {
        match self {
            MenuCommand::About => "About Synth Lab",
            MenuCommand::Settings => "Settings…",
            MenuCommand::Quit => "Quit Synth Lab",
            MenuCommand::NewProject => "New project",
            MenuCommand::OpenProject => "Open project…",
            MenuCommand::SaveProject => "Save project",
            MenuCommand::SaveProjectAs => "Save project as…",
            MenuCommand::ImportPreset => "Import preset…",
            MenuCommand::ExportPreset => "Export preset…",
            MenuCommand::Undo => "Undo",
            MenuCommand::Redo => "Redo",
            MenuCommand::ShowTab(tab) => tab.label(),
            MenuCommand::ToggleHelp => "Help drawer",
            MenuCommand::ToggleFullScreen => "Enter full screen",
            MenuCommand::HelpIndex => "Synth Lab help",
        }
    }

    /// The keyboard shortcut. Esc, `?` and the arrow keys are left alone: the keyboard player
    /// and the help drawer own them (`CLAUDE.md`).
    pub fn shortcut(self) -> Option<KeyboardShortcut> {
        let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let shift_cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
        Some(match self {
            MenuCommand::Settings => cmd(Key::Comma),
            MenuCommand::Quit => cmd(Key::Q),
            MenuCommand::NewProject => cmd(Key::N),
            MenuCommand::OpenProject => cmd(Key::O),
            MenuCommand::SaveProject => cmd(Key::S),
            MenuCommand::SaveProjectAs => shift_cmd(Key::S),
            MenuCommand::Undo => cmd(Key::Z),
            MenuCommand::Redo => shift_cmd(Key::Z),
            MenuCommand::ShowTab(tab) => cmd(match tab {
                TabId::Sound => Key::Num1,
                TabId::Shape => Key::Num2,
                TabId::Modulation => Key::Num3,
                TabId::Effects => Key::Num4,
                TabId::Composition => Key::Num5,
            }),
            MenuCommand::ToggleFullScreen => {
                KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::CTRL, Key::F)
            }
            MenuCommand::HelpIndex => shift_cmd(Key::Slash),
            MenuCommand::About
            | MenuCommand::ImportPreset
            | MenuCommand::ExportPreset
            | MenuCommand::ToggleHelp => return None,
        })
    }
}

/// The menus and their items, in order (app, File, Edit, View, Help).
pub const MENUS: &[(&str, &[MenuCommand])] = &[
    ("Synth Lab", &[MenuCommand::About, MenuCommand::Settings, MenuCommand::Quit]),
    (
        "File",
        &[
            MenuCommand::NewProject,
            MenuCommand::OpenProject,
            MenuCommand::SaveProject,
            MenuCommand::SaveProjectAs,
            MenuCommand::ImportPreset,
            MenuCommand::ExportPreset,
        ],
    ),
    ("Edit", &[MenuCommand::Undo, MenuCommand::Redo]),
    (
        "View",
        &[
            MenuCommand::ShowTab(TabId::Sound),
            MenuCommand::ShowTab(TabId::Shape),
            MenuCommand::ShowTab(TabId::Modulation),
            MenuCommand::ShowTab(TabId::Effects),
            MenuCommand::ShowTab(TabId::Composition),
            MenuCommand::ToggleHelp,
            MenuCommand::ToggleFullScreen,
        ],
    ),
    ("Help", &[MenuCommand::HelpIndex]),
];

/// The content of each zone. Later phases fill these in (R5 the synth panel, visualisers and
/// keyboard, R6 the help drawer, R7 the composer); every method has a placeholder.
pub trait ShellSlots {
    /// Controls after the brand and the audio button: presets, master volume, transport, tempo.
    fn top_bar(&mut self, _ui: &mut Ui) {}

    /// Why audio is not running, under the brand and the audio button. The `ui` is as wide as
    /// they are, so that nothing said there moves the rest of the top bar.
    fn audio_problem(&mut self, _ui: &mut Ui) {}

    /// The selected tab's body. It scrolls inside itself when taller than the space left.
    fn tab_body(&mut self, ui: &mut Ui, tab: TabId) {
        placeholder_tab(ui, tab);
    }

    fn help_drawer(&mut self, ui: &mut Ui) {
        zone(ui, "Help", |ui| {
            ui.label("Help arrives with phase R6.");
        });
    }

    /// Scope, spectrum and level meter.
    fn output_strip(&mut self, ui: &mut Ui) {
        zone(ui, "Output", |ui| {
            ui.label("Scope, spectrum and level meter arrive with phase R5.");
        });
    }

    fn keyboard(&mut self, ui: &mut Ui) {
        zone(ui, "Keyboard", |ui| {
            ui.label("The keyboard arrives with phase R5.");
        });
    }
}

/// Placeholders for every zone.
#[derive(Debug, Default)]
pub struct Placeholders;

impl ShellSlots for Placeholders {}

/// Draws the whole window and returns what the user asked for this frame.
pub fn show(ui: &mut Ui, model: &ShellModel, slots: &mut dyn ShellSlots) -> Vec<ShellAction> {
    let mut actions = Vec::new();
    if !model.native_menu {
        actions = shortcut_actions(ui.ctx(), *model);
        Panel::top("menu-bar").show(ui, |ui| menu_bar(ui, *model, &mut actions));
    }
    Panel::top("top-bar").show(ui, |ui| {
        // Groups of different heights share the row, so they are aligned at the top: centring
        // each on the row as it grows would stack their offsets and make the bar taller.
        let row = Layout::left_to_right(Align::Min).with_main_wrap(true);
        let width = ui.available_width();
        ui.allocate_ui_with_layout(vec2(width, ui.spacing().interact_size.y), row, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::space::XS;
                let brand = ui.horizontal(|ui| brand_and_audio(ui, model.audio, &mut actions));
                ui.scope(|ui| {
                    ui.set_max_width(brand.response.rect.width());
                    slots.audio_problem(ui);
                });
            });
            slots.top_bar(ui);
            if ui.available_size_before_wrap().x < HELP_BUTTON_ROOM {
                ui.end_row();
            }
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let help = ui.button("Help");
                help.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, model.help_open, HELP_BUTTON_LABEL)
                });
                if help.clicked() {
                    actions.push(ShellAction::Menu(MenuCommand::ToggleHelp));
                }
            });
        });
    });
    Panel::top("tab-bar").show(ui, |ui| tab_bar(ui, model.tab, &mut actions));

    body_and_pinned(ui, *model, slots);
    crate::kit::ring_focused(ui.ctx());
    actions
}

fn brand_and_audio(ui: &mut Ui, audio: AudioStatus, actions: &mut Vec<ShellAction>) {
    ui.heading("Synth Lab");
    let label = audio.button_label();
    let button = Button::selectable(audio == AudioStatus::On, label);
    let response = ui.add_enabled(audio != AudioStatus::Starting, button);
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, audio != AudioStatus::Starting, audio == AudioStatus::On, label)
    });
    if response.clicked() {
        actions.push(ShellAction::ToggleAudio);
    }
    audio_announcement(ui, audio, response.rect.min);
}

/// A zero-sized live region carrying the audio state.
fn audio_announcement(ui: &mut Ui, audio: AudioStatus, at: Pos2) {
    let id = Id::unique("synth-ui::shell::audio-state");
    let response = ui.interact(Rect::from_min_size(at, Vec2::ZERO), id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, audio.announcement()));
    crate::kit::live_polite(ui, &response);
}

/// Everything below the tab bar. It is drawn in reading order (tab body, help drawer, then the
/// pinned band), because that is the order Tab follows; so the room for the band is the height it
/// had last frame, and a frame on which that changes is drawn again.
fn body_and_pinned(ui: &mut Ui, model: ShellModel, slots: &mut dyn ShellSlots) {
    let area = ui.available_rect_before_wrap();
    let width = ui.max_rect().width();
    let height_id = Id::unique("synth-ui::shell::pinned-height");
    let pinned_height = ui.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(PINNED_HEIGHT_GUESS);
    let split_y = (area.max.y - pinned_height).max(area.min.y);
    let overlay = width < DRAWER_OVERLAY_BELOW;
    let beside = model.help_open && !overlay;
    let split_x = if beside { area.max.x - HELP_DRAWER_WIDTH } else { area.max.x };

    let body = Rect::from_min_max(area.min, pos2(split_x, split_y));
    let mut child = ui.new_child(UiBuilder::new().id_salt("shell-body").max_rect(body));
    CentralPanel::default().show(&mut child, |ui| {
        let tabs = ScrollArea::vertical().id_salt("tab-body").auto_shrink([false, false]);
        let out = tabs.show(ui, |ui| {
            slots.tab_body(ui, model.tab);
            crate::kit::reveal_focused(ui);
        });
        let overflow = out.content_size.y - out.inner_rect.height();
        ui.ctx().data_mut(|d| d.insert_temp(overflow_id(), overflow));
    });
    if beside {
        let drawer = Rect::from_min_max(pos2(split_x, area.min.y), pos2(area.max.x, split_y));
        let mut child = ui.new_child(UiBuilder::new().id_salt("shell-drawer").max_rect(drawer));
        Panel::right("help-drawer")
            .exact_size(HELP_DRAWER_WIDTH)
            .resizable(false)
            .show(&mut child, |ui| slots.help_drawer(ui));
    }
    if model.help_open && overlay {
        egui::Window::new("Help")
            .id(Id::unique("help-drawer-overlay"))
            .title_bar(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_TOP, vec2(0.0, 0.0))
            .default_width(HELP_DRAWER_WIDTH.min(width))
            .show(ui.ctx(), |ui| slots.help_drawer(ui));
    }

    let mut child = ui.new_child(UiBuilder::new().id_salt("shell-pinned").max_rect(area));
    let pinned = Panel::bottom("pinned").show(&mut child, |ui| {
        if width >= OUTPUT_BESIDE_KEYBOARD_FROM {
            ui.horizontal_top(|ui| {
                let keyboard_width = ui.available_width() - OUTPUT_STRIP_WIDTH - ui.spacing().item_spacing.x;
                // Top down: the zone's rows go under each other, not along this row.
                let column = Layout::top_down(Align::Min);
                ui.allocate_ui_with_layout(vec2(keyboard_width, 0.0), column, |ui| slots.keyboard(ui));
                ui.allocate_ui(vec2(OUTPUT_STRIP_WIDTH, 0.0), |ui| slots.output_strip(ui));
            });
        } else {
            slots.output_strip(ui);
            slots.keyboard(ui);
        }
    });
    let height = pinned.response.rect.height();
    if (height - pinned_height).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(height_id, height));
        ui.ctx().request_discard("the pinned band changed height");
    }
}

/// Menu shortcuts pressed this frame. Undo and redo only fire when there is something to undo or redo.
fn shortcut_actions(ctx: &Context, model: ShellModel) -> Vec<ShellAction> {
    let mut actions = Vec::new();
    ctx.input_mut(|input| {
        // Longer shortcuts first, so Shift+Cmd+Z is not taken as Cmd+Z.
        let mut commands: Vec<(MenuCommand, KeyboardShortcut)> = MENUS
            .iter()
            .flat_map(|(_, items)| items.iter())
            .filter_map(|&c| c.shortcut().map(|s| (c, s)))
            .collect();
        commands.sort_by_key(|(_, s)| {
            std::cmp::Reverse(u8::from(s.modifiers.shift) + u8::from(s.modifiers.ctrl))
        });
        for (command, shortcut) in commands {
            if input.consume_shortcut(&shortcut) && enabled(command, model) {
                actions.push(ShellAction::Menu(command));
            }
        }
    });
    actions
}

/// Whether the command has anything to do yet. There is no settings window (plan R8), so
/// Settings is shown greyed out, here and in the native menu.
pub fn available(command: MenuCommand) -> bool {
    command != MenuCommand::Settings
}

fn enabled(command: MenuCommand, model: ShellModel) -> bool {
    match command {
        MenuCommand::Undo => model.can_undo,
        MenuCommand::Redo => model.can_redo,
        _ => available(command),
    }
}

fn menu_bar(ui: &mut Ui, model: ShellModel, actions: &mut Vec<ShellAction>) {
    egui::MenuBar::new().ui(ui, |ui| {
        for &(title, items) in MENUS {
            ui.menu_button(title, |ui| {
                for &command in items {
                    let mut button = Button::new(command.label());
                    if let Some(shortcut) = command.shortcut() {
                        button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
                    }
                    if command == MenuCommand::ToggleHelp {
                        button = button.selected(model.help_open);
                    }
                    if let MenuCommand::ShowTab(tab) = command {
                        button = button.selected(model.tab == tab);
                    }
                    if ui.add_enabled(enabled(command, model), button).clicked() {
                        actions.push(ShellAction::Menu(command));
                    }
                }
            });
        }
    });
}

/// WAI-ARIA-style tabs: arrows move and select while a tab has focus, Home and End jump.
fn tab_bar(ui: &mut Ui, selected: TabId, actions: &mut Vec<ShellAction>) {
    let index = TABS.iter().position(|&t| t == selected).unwrap_or(0);
    let mut focused = false;
    let mut ids = Vec::with_capacity(TABS.len());
    ui.horizontal(|ui| {
        for tab in TABS {
            let is_selected = tab == selected;
            let response = ui.add(Button::selectable(is_selected, tab.label()));
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, is_selected, tab.label()));
            focused |= response.has_focus();
            ids.push(response.id);
            if response.clicked() && !is_selected {
                actions.push(ShellAction::SelectTab(tab));
            }
        }
    });
    if !focused {
        return;
    }
    let last = TABS.len() - 1;
    let next = ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            Some(if index == last { 0 } else { index + 1 })
        } else if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            Some(if index == 0 { last } else { index - 1 })
        } else if i.consume_key(Modifiers::NONE, Key::Home) {
            Some(0)
        } else if i.consume_key(Modifiers::NONE, Key::End) {
            Some(last)
        } else {
            None
        }
    });
    if let Some(next) = next {
        ui.memory_mut(|m| m.request_focus(ids[next]));
        actions.push(ShellAction::SelectTab(TABS[next]));
    }
}

/// A titled, framed zone (JS `Zone`).
pub fn zone<R>(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::group(ui.style())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(title);
            add_contents(ui)
        })
        .inner
}

/// The tab's registry sections as empty zones, until R5 builds the synth panel.
pub fn placeholder_tab(ui: &mut Ui, tab: TabId) {
    if tab == TabId::Composition {
        zone(ui, "Composition", |ui| {
            ui.label("The composer arrives with phase R7.");
        });
        return;
    }
    for &section in tab.sections() {
        let title = SECTIONS.iter().find(|s| s.id == section).map_or(section.id(), |s| s.title);
        zone(ui, title, |ui| {
            ui.label("Controls arrive with phase R5.");
        });
    }
}
