//! The native menu bar. Items reuse existing actions; shortcuts shown beside them follow the
//! current keymap through bindings in a context that is never active, so keys still go through
//! the shell's own handlers.

use crate::keymap::{self, ActionId, KeymapState};
use crate::{CheckForUpdates, Quit, ShowAbout, shell::OpenFolder};
use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Menu, MenuItem,
    OsAction, SystemMenuType,
};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

const INERT_CONTEXT: &str = "HullMenuShortcut";
const MENU_SHORTCUT: KeyBindingMetaIndex = KeyBindingMetaIndex(u32::MAX);

/// Builds the menu bar and binds the display-only shortcuts for the current keymap. Call again
/// after the keymap changes.
pub(crate) fn install(cx: &mut App) {
    let shortcuts = [
        (ActionId::OpenSettings, keymap::OpenSettings.boxed_clone()),
        (ActionId::OpenProjectFolder, OpenFolder.boxed_clone()),
        (
            ActionId::OpenCommandPalette,
            keymap::OpenCommandPalette.boxed_clone(),
        ),
    ];
    let mut bindings: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| binding.meta() != Some(MENU_SHORTCUT))
        .cloned()
        .collect();
    if let Some(state) = cx.try_global::<KeymapState>()
        && let Ok(context) = KeyBindingContextPredicate::parse(INERT_CONTEXT)
    {
        let context = std::rc::Rc::new(context);
        let menu_bindings: Vec<KeyBinding> = shortcuts
            .into_iter()
            .filter_map(|(id, action)| {
                KeyBinding::load(
                    state.chord(id)?,
                    action,
                    Some(context.clone()),
                    false,
                    None,
                    cx,
                )
                .ok()
            })
            .map(|binding| binding.with_meta(MENU_SHORTCUT))
            .collect();
        bindings.extend(menu_bindings);
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    cx.set_menus(menus());
}

fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Hull".into(),
            items: vec![
                MenuItem::action("About Hull", ShowAbout),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", keymap::OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit Hull", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![MenuItem::action("Open Folder…", OpenFolder)],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![MenuItem::action(
                "Command Palette",
                keymap::OpenCommandPalette,
            )],
            disabled: false,
        },
    ]
}

#[cfg(test)]
mod tests;
