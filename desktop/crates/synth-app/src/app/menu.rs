//! The native menu bar (plan R4.2, built in R8). On macOS the menus of [`shell::MENUS`] are shown
//! in the system menu bar (`menu/macos.rs`) instead of in the window. A click or a key equivalent
//! there reaches the app as an item id, which is routed here: most ids are a [`MenuCommand`] and
//! take the same path as [`ShellAction::Menu`]; the editing commands become the input events that
//! the focused text field or the piano roll already understand, because the menu takes their key
//! equivalents before the window sees them.
//!
//! Everything but the menu itself is plain code, tested with a fake [`NativeMenu`].

use eframe::egui::{self, Event, Key, Modifiers};
use synth_core::tabs::TabId;
use synth_ui::shell::{self, MenuCommand, ShellAction};

use super::SynthLabApp;

#[cfg(target_os = "macos")]
mod macos;

/// The system's menu bar.
pub trait NativeMenu {
    /// The ids of the items chosen since the last call, oldest first.
    fn clicked(&mut self) -> Vec<String>;
    /// Brings the check marks and enabled items up to date. Called every frame.
    fn show(&mut self, view: MenuView);
}

/// What the menu shows of the app's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one independent flag per item state")]
pub struct MenuView {
    pub tab: TabId,
    pub help_open: bool,
    pub undo_enabled: bool,
    pub redo_enabled: bool,
    /// A file panel is on screen, and its text field needs the system's own editing items.
    pub panel_open: bool,
}

/// An Edit item that acts on whatever has the keyboard, so it is not a [`MenuCommand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditItem {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The editing items, in menu order.
pub const EDIT_ITEMS: [EditItem; 4] = [EditItem::Cut, EditItem::Copy, EditItem::Paste, EditItem::SelectAll];

/// A menu item that reports to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItemKind {
    Command(MenuCommand),
    Edit(EditItem),
}

impl MenuItemKind {
    /// The id the native item carries.
    pub fn id(self) -> &'static str {
        match self {
            MenuItemKind::Command(command) => match command {
                MenuCommand::About => "about",
                MenuCommand::Settings => "settings",
                MenuCommand::Quit => "quit",
                MenuCommand::NewProject => "file.new",
                MenuCommand::OpenProject => "file.open",
                MenuCommand::SaveProject => "file.save",
                MenuCommand::SaveProjectAs => "file.save-as",
                MenuCommand::ImportPreset => "file.import-preset",
                MenuCommand::ExportPreset => "file.export-preset",
                MenuCommand::Undo => "edit.undo",
                MenuCommand::Redo => "edit.redo",
                MenuCommand::ShowTab(TabId::Sound) => "view.sound",
                MenuCommand::ShowTab(TabId::Shape) => "view.shape",
                MenuCommand::ShowTab(TabId::Modulation) => "view.modulation",
                MenuCommand::ShowTab(TabId::Effects) => "view.effects",
                MenuCommand::ShowTab(TabId::Composition) => "view.composition",
                MenuCommand::ToggleHelp => "view.help-drawer",
                MenuCommand::ToggleFullScreen => "view.full-screen",
                MenuCommand::HelpIndex => "help.index",
            },
            MenuItemKind::Edit(EditItem::Cut) => "edit.cut",
            MenuItemKind::Edit(EditItem::Copy) => "edit.copy",
            MenuItemKind::Edit(EditItem::Paste) => "edit.paste",
            MenuItemKind::Edit(EditItem::SelectAll) => "edit.select-all",
        }
    }

    /// The item with this id.
    pub fn from_id(id: &str) -> Option<Self> {
        let commands = shell::MENUS.iter().flat_map(|(_, items)| items.iter()).copied();
        commands
            .map(MenuItemKind::Command)
            .chain(EDIT_ITEMS.map(MenuItemKind::Edit))
            .find(|item| item.id() == id)
    }
}

/// The state that decides where a menu item goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MenuContext {
    /// A text field has the keyboard.
    pub text_field: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// What to do about a chosen item.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// As if chosen in the in-window menu.
    Command(MenuCommand),
    /// Give these events to the window, as if typed.
    Input(Vec<Event>),
    /// Ask the window to paste the system clipboard into the focused text field.
    SystemPaste,
    Nothing,
}

/// Whether the command's item can be chosen. While a text field has the keyboard, Undo and Redo
/// are its own, and it keeps its own history.
pub fn enabled(command: MenuCommand, context: MenuContext) -> bool {
    match command {
        MenuCommand::Undo => context.text_field || context.can_undo,
        MenuCommand::Redo => context.text_field || context.can_redo,
        _ => shell::available(command),
    }
}

/// Where a chosen item goes.
pub fn route(item: MenuItemKind, context: MenuContext) -> Route {
    match item {
        MenuItemKind::Command(command) if !enabled(command, context) => Route::Nothing,
        MenuItemKind::Command(MenuCommand::Undo) if context.text_field => {
            Route::Input(key_press(Key::Z, command_key()))
        }
        MenuItemKind::Command(MenuCommand::Redo) if context.text_field => {
            Route::Input(key_press(Key::Z, command_key() | Modifiers::SHIFT))
        }
        MenuItemKind::Command(command) => Route::Command(command),
        MenuItemKind::Edit(EditItem::Cut) => Route::Input(vec![Event::Cut]),
        MenuItemKind::Edit(EditItem::Copy) => Route::Input(vec![Event::Copy]),
        MenuItemKind::Edit(EditItem::Paste) if context.text_field => Route::SystemPaste,
        // The piano roll pastes its own notes, whatever the system clipboard holds.
        MenuItemKind::Edit(EditItem::Paste) => Route::Input(vec![Event::Paste(String::new())]),
        MenuItemKind::Edit(EditItem::SelectAll) => Route::Input(key_press(Key::A, command_key())),
    }
}

/// The Cmd key as the window reports it on macOS.
fn command_key() -> Modifiers {
    Modifiers::MAC_CMD | Modifiers::COMMAND
}

fn key_press(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers })
        .into()
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
impl SynthLabApp {
    /// Has `menu` stand in for the in-window menu bar.
    pub fn use_native_menu(&mut self, menu: Box<dyn NativeMenu>) {
        self.menu = Some(menu);
    }

    /// Puts the menus in the macOS menu bar; its clicks wake the app. Keeps the in-window menu
    /// if that fails.
    #[cfg(target_os = "macos")]
    pub fn install_native_menu(&mut self, ctx: &egui::Context) {
        match macos::MacMenu::install(ctx) {
            Ok(menu) => self.use_native_menu(Box::new(menu)),
            Err(e) => eprintln!("synth-lab: could not build the menu bar: {e}"),
        }
    }
}

impl SynthLabApp {
    /// Routes the items chosen since the last frame. Editing events join this frame's input, and
    /// commands wait for [`apply_menu`](Self::apply_menu).
    pub(super) fn take_menu_clicks(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(menu) = &mut self.menu else { return };
        for id in menu.clicked() {
            let Some(item) = MenuItemKind::from_id(&id) else { continue };
            match route(item, self.menu_context(ctx)) {
                Route::Command(command) => self.menu_commands.push(command),
                Route::Input(events) => input.events.extend(events),
                Route::SystemPaste => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                Route::Nothing => {}
            }
        }
    }

    /// Applies the chosen commands. Runs without a frame too, so the menu works while the window
    /// is minimised.
    pub(super) fn apply_menu(&mut self, ctx: &egui::Context) {
        for command in std::mem::take(&mut self.menu_commands) {
            let help_was_open = self.help.is_open();
            let focused = ctx.memory(egui::Memory::focused);
            self.apply(ctx, ShellAction::Menu(command));
            self.return_help_focus(ctx, help_was_open, focused);
            if self.shows_something(command) {
                // Nothing is drawn while minimised, so it could be neither seen nor answered.
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.request_repaint();
            }
        }
    }

    /// Whether `command`, just applied, has something for the user to see and answer.
    fn shows_something(&self, command: MenuCommand) -> bool {
        match command {
            MenuCommand::OpenProject
            | MenuCommand::SaveProjectAs
            | MenuCommand::ImportPreset
            | MenuCommand::ExportPreset => true,
            MenuCommand::NewProject => self.project_menu.is_asking(),
            // Without a file it is Save as; a failed write opens the Project panel to say why.
            MenuCommand::SaveProject => self.project_menu.file().is_none() || self.project_menu.is_open(),
            _ => false,
        }
    }

    pub(super) fn sync_menu(&mut self, ctx: &egui::Context) {
        if self.menu.is_none() {
            return;
        }
        let context = self.menu_context(ctx);
        let view = MenuView {
            tab: self.tabs.tab(),
            help_open: self.help.is_open(),
            undo_enabled: enabled(MenuCommand::Undo, context),
            redo_enabled: enabled(MenuCommand::Redo, context),
            panel_open: self.panel.is_some(),
        };
        if let Some(menu) = &mut self.menu {
            menu.show(view);
        }
    }

    fn menu_context(&self, ctx: &egui::Context) -> MenuContext {
        MenuContext {
            text_field: ctx.text_edit_focused(),
            can_undo: self.editor.history.can_undo(),
            can_redo: self.editor.history.can_redo(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use synth_core::params::{ParamId, ParamValue};
    use synth_state::AudioState;
    use synth_ui::project_menu::OPEN_FIELD_LABEL;

    use super::*;
    use crate::app::tests::temp_dir;

    #[derive(Default)]
    struct Bar {
        clicked: Vec<String>,
        shown: Option<MenuView>,
    }

    struct FakeMenu(Rc<RefCell<Bar>>);

    impl NativeMenu for FakeMenu {
        fn clicked(&mut self) -> Vec<String> {
            std::mem::take(&mut self.0.borrow_mut().clicked)
        }

        fn show(&mut self, view: MenuView) {
            self.0.borrow_mut().shown = Some(view);
        }
    }

    struct Fixture {
        h: Harness<'static, SynthLabApp>,
        bar: Rc<RefCell<Bar>>,
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let dir = temp_dir(tag);
            let bar = Rc::new(RefCell::new(Bar::default()));
            let mut app = SynthLabApp::with_data_dir(Some(dir.clone()));
            app.use_native_menu(Box::new(FakeMenu(Rc::clone(&bar))));
            // No test may open an audio device.
            app.app.set_audio(AudioState::On);
            // As eframe runs a visible window: `logic`, then the ui.
            let mut h = Harness::builder().with_size(shell::DEFAULT_WINDOW_SIZE).build_ui_state(
                |ui, app: &mut SynthLabApp| {
                    let mut frame = eframe::Frame::_new_kittest();
                    eframe::App::logic(app, &ui.ctx().clone(), &mut frame);
                    eframe::App::ui(app, ui, &mut frame);
                },
                app,
            );
            h.run_steps(2);
            Fixture { h, bar, dir }
        }

        /// Chooses the item and runs the next frame, returning the window commands it sent.
        fn click(&mut self, item: MenuItemKind) -> Vec<egui::ViewportCommand> {
            self.bar.borrow_mut().clicked.push(item.id().to_owned());
            let ctx = self.h.ctx.clone();
            let mut input = egui::RawInput::default();
            eframe::App::raw_input_hook(self.h.state_mut(), &ctx, &mut input);
            for event in input.events {
                self.h.event(event);
            }
            self.h.step();
            let commands = self.h.output().viewport_output[&egui::ViewportId::ROOT].commands.clone();
            self.h.run_steps(2);
            commands
        }

        fn command(&mut self, command: MenuCommand) -> Vec<egui::ViewportCommand> {
            self.click(MenuItemKind::Command(command))
        }

        fn edit(&mut self, item: EditItem) -> Vec<egui::ViewportCommand> {
            self.click(MenuItemKind::Edit(item))
        }

        fn shown(&self) -> MenuView {
            self.bar.borrow().shown.expect("the menu was brought up to date")
        }

        fn cutoff(&self) -> f64 {
            self.h.state().editor.patch.patch().params.filter_cutoff
        }

        /// Chooses the items and runs one pass as for a minimised window: `logic` only, no
        /// frame. Returns the window commands it sent.
        fn click_minimised(&mut self, commands: &[MenuCommand]) -> Vec<egui::ViewportCommand> {
            for &command in commands {
                self.bar.borrow_mut().clicked.push(MenuItemKind::Command(command).id().to_owned());
            }
            let ctx = self.h.ctx.clone();
            let mut input = egui::RawInput { focused: false, ..egui::RawInput::default() };
            let viewport = input.viewports.entry(input.viewport_id).or_default();
            viewport.minimized = Some(true);
            eframe::App::raw_input_hook(self.h.state_mut(), &ctx, &mut input);
            let mut frame = eframe::Frame::_new_kittest();
            let mut output =
                ctx.run_logic(&input, |ctx| eframe::App::logic(self.h.state_mut(), ctx, &mut frame));
            output.viewport_commands.remove(&egui::ViewportId::ROOT).unwrap_or_default()
        }

        /// An undoable edit: the filter cutoff at 500 Hz.
        fn turn_cutoff(&mut self) {
            let app = self.h.state_mut();
            app.editor.patch.set_param(ParamId::FilterCutoff, ParamValue::Number(500.0)).unwrap();
            self.h.run_steps(2);
        }

        /// Opens the typed-path field of File, Open and focuses it.
        fn text_field(&mut self) {
            self.command(MenuCommand::OpenProject);
            self.h.get_by_role_and_label(Role::TextInput, OPEN_FIELD_LABEL).focus();
            self.h.run_steps(2);
        }

        fn type_text(&mut self, text: &str) {
            self.h.get_by_role_and_label(Role::TextInput, OPEN_FIELD_LABEL).type_text(text);
            self.h.run_steps(8);
        }

        fn text(&self) -> String {
            let field = self.h.get_by_role_and_label(Role::TextInput, OPEN_FIELD_LABEL);
            field.accesskit_node().value().unwrap_or_default()
        }
    }

    #[test]
    fn every_menu_command_and_editing_item_has_its_own_id() {
        let items: Vec<MenuItemKind> = shell::MENUS
            .iter()
            .flat_map(|(_, items)| items.iter().map(|&c| MenuItemKind::Command(c)))
            .chain(EDIT_ITEMS.map(MenuItemKind::Edit))
            .collect();
        for &item in &items {
            assert_eq!(MenuItemKind::from_id(item.id()), Some(item), "{item:?}");
        }
        assert_eq!(MenuItemKind::from_id("no-such-item"), None);
    }

    #[test]
    fn undo_and_redo_are_enabled_by_history_or_by_a_text_field() {
        let none = MenuContext::default();
        for (command, with_history) in [
            (MenuCommand::Undo, MenuContext { can_undo: true, ..none }),
            (MenuCommand::Redo, MenuContext { can_redo: true, ..none }),
        ] {
            assert!(!enabled(command, none));
            assert!(enabled(command, with_history));
            assert!(enabled(command, MenuContext { text_field: true, ..none }));
            assert_eq!(route(MenuItemKind::Command(command), none), Route::Nothing);
            assert_eq!(route(MenuItemKind::Command(command), with_history), Route::Command(command));
        }
        assert!(enabled(MenuCommand::SaveProject, none));
    }

    #[test]
    fn a_text_field_takes_the_editing_items() {
        let field = MenuContext { text_field: true, can_undo: true, can_redo: true };
        let typed = |item| match route(item, field) {
            Route::Input(events) => events
                .into_iter()
                .filter_map(|e| match e {
                    Event::Key { key, pressed: true, modifiers, .. } => Some((key, modifiers)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            other => panic!("{item:?} went to {other:?}"),
        };
        let cmd = command_key();
        assert_eq!(typed(MenuItemKind::Command(MenuCommand::Undo)), [(Key::Z, cmd)]);
        assert_eq!(typed(MenuItemKind::Command(MenuCommand::Redo)), [(Key::Z, cmd | Modifiers::SHIFT)]);
        assert_eq!(typed(MenuItemKind::Edit(EditItem::SelectAll)), [(Key::A, cmd)]);
        assert_eq!(route(MenuItemKind::Edit(EditItem::Paste), field), Route::SystemPaste);
        assert_eq!(route(MenuItemKind::Edit(EditItem::Cut), field), Route::Input(vec![Event::Cut]));
        assert_eq!(route(MenuItemKind::Edit(EditItem::Copy), field), Route::Input(vec![Event::Copy]));
        // Other commands are the app's even while typing.
        let save = MenuItemKind::Command(MenuCommand::SaveProject);
        assert_eq!(route(save, field), Route::Command(MenuCommand::SaveProject));
    }

    #[test]
    fn the_window_has_no_menu_bar_and_the_menu_follows_the_app() {
        let mut f = Fixture::new("menu-follows");
        assert!(f.h.query_by_role_and_label(Role::Button, "File").is_none());
        assert_eq!(
            f.shown(),
            MenuView {
                tab: TabId::Sound,
                help_open: false,
                undo_enabled: false,
                redo_enabled: false,
                panel_open: false,
            }
        );
        f.command(MenuCommand::ShowTab(TabId::Effects));
        assert_eq!(f.h.state().tabs.tab(), TabId::Effects);
        assert_eq!(f.shown().tab, TabId::Effects);
        f.command(MenuCommand::ToggleHelp);
        assert!(f.h.state().help.is_open());
        assert!(f.shown().help_open);
        f.command(MenuCommand::ToggleHelp);
        f.turn_cutoff();
        assert!(f.shown().undo_enabled);
    }

    #[test]
    fn undo_and_redo_change_the_project() {
        let mut f = Fixture::new("menu-undo");
        let before = f.cutoff();
        f.turn_cutoff();
        f.command(MenuCommand::Undo);
        assert_eq!(f.cutoff(), before);
        assert!(f.shown().redo_enabled);
        f.command(MenuCommand::Redo);
        assert_eq!(f.cutoff(), 500.0);
    }

    #[test]
    fn in_a_text_field_the_editing_items_edit_the_text_not_the_project() {
        let mut f = Fixture::new("menu-text");
        f.turn_cutoff();
        f.text_field();
        assert!(f.shown().undo_enabled && f.shown().redo_enabled);
        // The field starts with a folder.
        let before = f.text();
        f.type_text("song");
        assert_eq!(f.text(), format!("{before}song"));
        f.command(MenuCommand::Undo);
        assert_eq!(f.text(), before);
        f.command(MenuCommand::Redo);
        assert_eq!(f.text(), format!("{before}song"));
        assert_eq!(f.cutoff(), 500.0, "the project was left alone");
        f.edit(EditItem::SelectAll);
        f.edit(EditItem::Cut);
        assert_eq!(f.text(), "");
        let commands = f.edit(EditItem::Paste);
        assert!(commands.contains(&egui::ViewportCommand::RequestPaste), "{commands:?}");
    }

    #[test]
    fn cut_copy_paste_and_select_all_work_in_the_piano_roll() {
        let mut f = Fixture::new("menu-roll");
        f.command(MenuCommand::ShowTab(TabId::Composition));
        f.h.get_by(|node| {
            node.role() == Role::Group && node.label().is_some_and(|l| l.starts_with("Piano roll grid"))
        })
        .focus();
        f.h.run_steps(1);
        // Keyboard entry: place one note.
        for key in [Key::Enter, Key::ArrowUp, Key::Enter] {
            f.h.key_press(key);
            f.h.run_steps(2);
        }
        let notes = |f: &Fixture| f.h.state().editor.project.selected_track().notes.len();
        assert_eq!(notes(&f), 1);
        f.edit(EditItem::SelectAll);
        f.edit(EditItem::Copy);
        f.edit(EditItem::Cut);
        assert_eq!(notes(&f), 0);
        f.edit(EditItem::Paste);
        assert_eq!(notes(&f), 1);
    }

    #[test]
    fn quit_closes_the_window_and_full_screen_toggles_it() {
        let mut f = Fixture::new("menu-quit");
        let commands = f.command(MenuCommand::ToggleFullScreen);
        assert!(commands.contains(&egui::ViewportCommand::Fullscreen(true)), "{commands:?}");
        let commands = f.command(MenuCommand::Quit);
        assert!(commands.contains(&egui::ViewportCommand::Close), "{commands:?}");
    }

    #[test]
    fn a_command_chosen_while_the_window_is_minimised_is_applied() {
        let mut f = Fixture::new("menu-hidden");
        f.click_minimised(&[MenuCommand::ShowTab(TabId::Shape)]);
        assert_eq!(f.h.state().tabs.tab(), TabId::Shape);
        assert_eq!(f.shown().tab, TabId::Shape);
    }

    #[test]
    fn two_new_commands_with_no_frame_between_discard_nothing() {
        let mut f = Fixture::new("menu-new-twice");
        f.turn_cutoff();
        f.click_minimised(&[MenuCommand::NewProject, MenuCommand::NewProject]);
        f.click_minimised(&[MenuCommand::NewProject]);
        assert_eq!(f.cutoff(), 500.0);
        f.h.run_steps(2);
        f.h.get_by_label("Start new project");
    }

    #[test]
    fn a_command_that_shows_something_restores_a_minimised_window() {
        let restore = egui::ViewportCommand::Minimized(false);
        for command in [
            MenuCommand::OpenProject,
            MenuCommand::SaveProject, // no file yet, so it is Save as
            MenuCommand::SaveProjectAs,
            MenuCommand::ImportPreset,
            MenuCommand::ExportPreset,
        ] {
            let mut f = Fixture::new("menu-restore");
            let sent = f.click_minimised(&[command]);
            assert!(sent.contains(&restore), "{command:?}: {sent:?}");
        }
        let mut f = Fixture::new("menu-restore-new");
        // Nothing to lose: New starts at once, with nothing to answer.
        let sent = f.click_minimised(&[MenuCommand::NewProject]);
        assert!(!sent.contains(&restore), "{sent:?}");
        f.turn_cutoff();
        let sent = f.click_minimised(&[MenuCommand::NewProject]);
        assert!(sent.contains(&restore), "{sent:?}");
        let sent = f.click_minimised(&[MenuCommand::ShowTab(TabId::Shape)]);
        assert!(!sent.contains(&restore), "{sent:?}");
    }

    #[test]
    fn saving_to_the_known_file_leaves_the_window_minimised_unless_it_fails() {
        let restore = egui::ViewportCommand::Minimized(false);
        let mut f = Fixture::new("menu-save-hidden");
        std::fs::create_dir_all(&f.dir).unwrap();
        let path = f.dir.join("song.synthlab.json");
        let app = f.h.state_mut();
        assert!(app.project_menu.save_file(&path, &app.editor.project, &mut app.project_file));
        f.turn_cutoff();
        let sent = f.click_minimised(&[MenuCommand::SaveProject]);
        assert!(!sent.contains(&restore), "{sent:?}");
        // A folder where the file was: the panel says it could not be written.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        f.turn_cutoff();
        let sent = f.click_minimised(&[MenuCommand::SaveProject]);
        assert!(sent.contains(&restore), "{sent:?}");
    }

    #[test]
    fn settings_has_nothing_to_show_so_it_cannot_be_chosen() {
        let none = MenuContext::default();
        assert!(!enabled(MenuCommand::Settings, none));
        assert_eq!(route(MenuItemKind::Command(MenuCommand::Settings), none), Route::Nothing);
    }
}
