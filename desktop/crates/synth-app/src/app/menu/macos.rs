//! The menu bar itself, through `muda`. It cannot be tested headlessly: what each item does is
//! decided by the parent module, and only the accelerators are converted here.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Key, KeyboardShortcut};
use muda::accelerator::{Accelerator, Code, Key as Character, KeyAccelerator, Modifiers};
use muda::{
    AboutMetadata, CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use synth_ui::shell::{self, MenuCommand};

use super::{EDIT_ITEMS, EditItem, MenuItemKind, MenuView, NativeMenu};

const APP_NAME: &str = "Synth Lab";

pub struct MacMenu {
    /// The menu bar, kept alive as long as the app.
    _menu: Menu,
    clicks: Receiver<String>,
    undo: MenuItem,
    redo: MenuItem,
    /// The View items with a check mark: the tabs and the help drawer.
    checks: Vec<(MenuCommand, CheckMenuItem)>,
    edit: Submenu,
    /// The Edit menu as the app's own items, which report here.
    own_edit: Vec<Box<dyn IsMenuItem>>,
    /// The Edit menu as `AppKit`'s standard items, which act on the text field of a file panel.
    panel_edit: Vec<Box<dyn IsMenuItem>>,
    /// The Edit menu holds `panel_edit`.
    panel_edit_shown: bool,
    /// What was last shown; `None` when the items may no longer match it.
    shown: Option<MenuView>,
}

impl MacMenu {
    /// Builds the menus from [`shell::MENUS`] and makes them the application's. Choosing an item
    /// asks `ctx` for a frame, so an idle app acts at once.
    pub fn install(ctx: &egui::Context) -> muda::Result<Self> {
        let menu = Menu::new();
        let mut checks = Vec::new();
        let mut undo = None;
        let mut redo = None;
        let mut edit = None;
        let mut own_edit: Vec<Box<dyn IsMenuItem>> = Vec::new();
        let mut windows = None;
        let mut help = None;

        for &(title, commands) in shell::MENUS {
            // The Window menu goes before Help.
            if title == "Help" {
                let window = Submenu::new("Window", true);
                window.append(&PredefinedMenuItem::minimize(Some("Minimise")))?;
                window.append(&PredefinedMenuItem::maximize(Some("Zoom")))?;
                menu.append(&window)?;
                windows = Some(window);
            }
            let submenu = Submenu::new(title, true);
            if title == APP_NAME {
                app_menu(&submenu, commands)?;
            } else if title == "Edit" {
                for &command in commands {
                    let item = item(command);
                    match command {
                        MenuCommand::Undo => undo = Some(item.clone()),
                        MenuCommand::Redo => redo = Some(item.clone()),
                        _ => {}
                    }
                    own_edit.push(Box::new(item));
                }
                own_edit.push(Box::new(PredefinedMenuItem::separator()));
                for entry in EDIT_ITEMS {
                    own_edit.push(Box::new(edit_item(entry)));
                }
                for entry in &own_edit {
                    submenu.append(entry.as_ref())?;
                }
                edit = Some(submenu.clone());
            } else {
                for &command in commands {
                    if matches!(command, MenuCommand::ShowTab(_) | MenuCommand::ToggleHelp) {
                        if command == MenuCommand::ToggleHelp {
                            submenu.append(&PredefinedMenuItem::separator())?;
                        }
                        let check = CheckMenuItem::with_id(
                            MenuItemKind::Command(command).id(),
                            command.label(),
                            true,
                            false,
                            command.shortcut().and_then(accelerator),
                        );
                        submenu.append(&check)?;
                        checks.push((command, check));
                    } else {
                        if command == MenuCommand::ToggleFullScreen {
                            submenu.append(&PredefinedMenuItem::separator())?;
                        }
                        submenu.append(&item(command))?;
                    }
                }
                if title == "Help" {
                    help = Some(submenu.clone());
                }
            }
            menu.append(&submenu)?;
        }

        menu.init_for_nsapp();
        if let Some(window) = windows {
            window.set_as_windows_menu_for_nsapp();
        }
        if let Some(help) = help {
            help.set_as_help_menu_for_nsapp();
        }

        let (send, clicks) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            // The receiver only goes when the app does.
            let _ = send.send(event.id.0);
            ctx.request_repaint();
        })));

        Ok(MacMenu {
            _menu: menu,
            clicks,
            undo: undo.expect("MENUS has Undo in Edit"),
            redo: redo.expect("MENUS has Redo in Edit"),
            checks,
            edit: edit.expect("MENUS has an Edit menu"),
            own_edit,
            panel_edit: panel_edit_items(),
            panel_edit_shown: false,
            shown: None,
        })
    }

    /// Swaps the Edit menu between the app's items and `AppKit`'s.
    fn use_panel_edit(&mut self, panel: bool) {
        self.panel_edit_shown = panel;
        let (from, to) =
            if panel { (&self.own_edit, &self.panel_edit) } else { (&self.panel_edit, &self.own_edit) };
        for entry in from {
            if let Err(e) = self.edit.remove(entry.as_ref()) {
                eprintln!("synth-lab: could not change the Edit menu: {e}");
            }
        }
        // At the top: `AppKit` has added its own items (dictation, emoji) below.
        for (position, entry) in to.iter().enumerate() {
            if let Err(e) = self.edit.insert(entry.as_ref(), position) {
                eprintln!("synth-lab: could not change the Edit menu: {e}");
            }
        }
    }
}

impl NativeMenu for MacMenu {
    fn clicked(&mut self) -> Vec<String> {
        let clicked: Vec<String> = self.clicks.try_iter().collect();
        if !clicked.is_empty() {
            // Choosing a check item flips its mark.
            self.shown = None;
        }
        clicked
    }

    fn show(&mut self, view: MenuView) {
        if self.shown == Some(view) {
            return;
        }
        if view.panel_open != self.panel_edit_shown {
            self.use_panel_edit(view.panel_open);
        }
        self.undo.set_enabled(view.undo_enabled);
        self.redo.set_enabled(view.redo_enabled);
        for (command, check) in &self.checks {
            check.set_checked(match command {
                MenuCommand::ShowTab(tab) => *tab == view.tab,
                _ => view.help_open,
            });
        }
        self.shown = Some(view);
    }
}

/// About, Settings and Quit from [`shell::MENUS`] among the standard macOS items.
fn app_menu(submenu: &Submenu, commands: &[MenuCommand]) -> muda::Result<()> {
    for &command in commands {
        match command {
            MenuCommand::About => {
                let about = AboutMetadata {
                    name: Some(APP_NAME.to_owned()),
                    version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                    ..AboutMetadata::default()
                };
                submenu.append(&PredefinedMenuItem::about(Some(command.label()), Some(about)))?;
                submenu.append(&PredefinedMenuItem::separator())?;
            }
            // Quit is the app's own item, not AppKit's `terminate:`, so it closes through the window.
            MenuCommand::Quit => {
                submenu.append_items(&[
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::services(None),
                    &PredefinedMenuItem::separator(),
                    &PredefinedMenuItem::hide(Some("Hide Synth Lab")),
                    &PredefinedMenuItem::hide_others(Some("Hide others")),
                    &PredefinedMenuItem::show_all(Some("Show all")),
                    &PredefinedMenuItem::separator(),
                    &item(command),
                ])?;
            }
            _ => submenu.append(&item(command))?,
        }
    }
    Ok(())
}

fn item(command: MenuCommand) -> MenuItem {
    let id = MenuItemKind::Command(command).id();
    let shortcut = command.shortcut();
    let enabled = shell::available(command);
    let item = MenuItem::with_id(id, command.label(), enabled, shortcut.and_then(accelerator));
    if let Some(symbol) = shortcut.and_then(shifted_symbol)
        && let Err(e) = item.set_key_accelerator(Some(symbol))
    {
        eprintln!("synth-lab: no shortcut for {}: {e}", command.label());
    }
    item
}

/// `AppKit` matches Shift with a punctuation key by the character it types, so Shift+Cmd+/ has to
/// be given as Cmd+?.
fn shifted_symbol(shortcut: KeyboardShortcut) -> Option<KeyAccelerator> {
    let held = shortcut.modifiers;
    (held.shift && shortcut.logical_key == Key::Slash)
        .then(|| KeyAccelerator::new(Modifiers::META, Character::Character("?".to_owned())))
}

fn edit_item(entry: EditItem) -> MenuItem {
    let (label, key) = match entry {
        EditItem::Cut => ("Cut", Code::KeyX),
        EditItem::Copy => ("Copy", Code::KeyC),
        EditItem::Paste => ("Paste", Code::KeyV),
        EditItem::SelectAll => ("Select all", Code::KeyA),
    };
    let id = MenuItemKind::Edit(entry).id();
    MenuItem::with_id(id, label, true, Some(Accelerator::new(Modifiers::META, key)))
}

fn panel_edit_items() -> Vec<Box<dyn IsMenuItem>> {
    vec![
        Box::new(PredefinedMenuItem::undo(Some("Undo"))),
        Box::new(PredefinedMenuItem::redo(Some("Redo"))),
        Box::new(PredefinedMenuItem::separator()),
        Box::new(PredefinedMenuItem::cut(Some("Cut"))),
        Box::new(PredefinedMenuItem::copy(Some("Copy"))),
        Box::new(PredefinedMenuItem::paste(Some("Paste"))),
        Box::new(PredefinedMenuItem::select_all(Some("Select all"))),
    ]
}

/// The key equivalent of an in-window menu shortcut.
fn accelerator(shortcut: KeyboardShortcut) -> Option<Accelerator> {
    let code = match shortcut.logical_key {
        Key::Comma => Code::Comma,
        Key::Slash => Code::Slash,
        Key::F => Code::KeyF,
        Key::N => Code::KeyN,
        Key::O => Code::KeyO,
        Key::Q => Code::KeyQ,
        Key::S => Code::KeyS,
        Key::Z => Code::KeyZ,
        Key::Num1 => Code::Digit1,
        Key::Num2 => Code::Digit2,
        Key::Num3 => Code::Digit3,
        Key::Num4 => Code::Digit4,
        Key::Num5 => Code::Digit5,
        _ => return None,
    };
    let mut modifiers = Modifiers::empty();
    for (held, modifier) in [
        (shortcut.modifiers.command || shortcut.modifiers.mac_cmd, Modifiers::META),
        (shortcut.modifiers.ctrl, Modifiers::CONTROL),
        (shortcut.modifiers.shift, Modifiers::SHIFT),
        (shortcut.modifiers.alt, Modifiers::ALT),
    ] {
        if held {
            modifiers |= modifier;
        }
    }
    Some(Accelerator::new(modifiers, code))
}

#[cfg(test)]
mod tests {
    use synth_core::tabs::TabId;

    use super::*;

    #[test]
    fn shift_with_slash_is_given_as_the_question_mark_it_types() {
        let help = MenuCommand::HelpIndex.shortcut().and_then(shifted_symbol);
        let wanted = KeyAccelerator::new(Modifiers::META, Character::Character("?".to_owned()));
        assert_eq!(help, Some(wanted));
        // Shifted letters are matched as they are.
        assert_eq!(MenuCommand::Redo.shortcut().and_then(shifted_symbol), None);
    }

    #[test]
    fn every_menu_shortcut_has_a_key_equivalent() {
        for command in shell::MENUS.iter().flat_map(|(_, items)| items.iter()) {
            if let Some(shortcut) = command.shortcut() {
                assert!(accelerator(shortcut).is_some(), "{command:?}");
            }
        }
        let redo = MenuCommand::Redo.shortcut().and_then(accelerator);
        assert_eq!(redo, Some(Accelerator::new(Modifiers::META | Modifiers::SHIFT, Code::KeyZ)));
        let full = MenuCommand::ToggleFullScreen.shortcut().and_then(accelerator);
        assert_eq!(full, Some(Accelerator::new(Modifiers::META | Modifiers::CONTROL, Code::KeyF)));
        let tab = MenuCommand::ShowTab(TabId::Shape).shortcut().and_then(accelerator);
        assert_eq!(tab, Some(Accelerator::new(Modifiers::META, Code::Digit2)));
    }
}
