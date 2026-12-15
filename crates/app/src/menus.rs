//! The native menu bar. Items reuse existing actions; shortcuts shown beside them follow the
//! current keymap through bindings in a context that is never active. The one focused-input
//! binding uses the same source of truth, because text inputs own raw key events.

use crate::keymap::{self, ActionId, KeymapState};
use crate::{
    CheckForUpdates, HideApp, HideOtherApps, InstallCli, MinimizeWindow, Quit, ShowAbout,
    ShowAllApps, ToggleFullScreen, ZoomWindow, decisions_view::ShowInbox, shell::OpenFolder,
};
use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Menu, MenuItem,
    OsAction, SystemMenuType,
};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

const INERT_CONTEXT: &str = "HullMenuShortcut";
const MENU_SHORTCUT: KeyBindingMetaIndex = KeyBindingMetaIndex(u32::MAX);
const FOCUSED_INPUT_SHORTCUT: KeyBindingMetaIndex = KeyBindingMetaIndex(u32::MAX - 1);

/// Builds the menu bar and shared keymap bindings. Call again after the keymap changes.
pub(crate) fn install(cx: &mut App) {
    let shortcuts = [
        (ActionId::OpenSettings, keymap::OpenSettings.boxed_clone()),
        (ActionId::OpenProjectFolder, OpenFolder.boxed_clone()),
        (ActionId::ZoomIn, keymap::ZoomIn.boxed_clone()),
        (ActionId::ZoomOut, keymap::ZoomOut.boxed_clone()),
        (ActionId::ResetZoom, keymap::ResetZoom.boxed_clone()),
        (
            ActionId::OpenCommandPalette,
            keymap::OpenCommandPalette.boxed_clone(),
        ),
        (ActionId::ToggleSidebar, keymap::ToggleSidebar.boxed_clone()),
        (ActionId::SwitchProject, keymap::SwitchProject.boxed_clone()),
        (ActionId::NewWork, keymap::NewWork.boxed_clone()),
        (ActionId::StopTeam, keymap::StopTeam.boxed_clone()),
        (ActionId::OpenInbox, ShowInbox.boxed_clone()),
        (ActionId::FindInChat, keymap::FindInChat.boxed_clone()),
        (
            ActionId::ToggleTeamChats,
            keymap::ToggleTeamChats.boxed_clone(),
        ),
    ];
    let mut bindings: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|binding| !matches!(binding.meta(), Some(MENU_SHORTCUT | FOCUSED_INPUT_SHORTCUT)))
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
        if let Ok(input_context) = KeyBindingContextPredicate::parse("Input")
            && let Some(chord) = state.chord(ActionId::ToggleSidebar)
            && let Ok(binding) = KeyBinding::load(
                chord,
                keymap::ToggleSidebar.boxed_clone(),
                Some(std::rc::Rc::new(input_context)),
                false,
                None,
                cx,
            )
        {
            bindings.push(binding.with_meta(FOCUSED_INPUT_SHORTCUT));
        }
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
                MenuItem::action("Install Command Line Tool…", InstallCli),
                MenuItem::separator(),
                MenuItem::action("Settings…", keymap::OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Hull", HideApp),
                MenuItem::action("Hide Others", HideOtherApps),
                MenuItem::action("Show All", ShowAllApps),
                MenuItem::separator(),
                MenuItem::action("Quit Hull", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Chat", keymap::NewWork),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::separator(),
                MenuItem::action("Switch Project…", keymap::SwitchProject),
                MenuItem::action("Stop Team", keymap::StopTeam),
            ],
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
                MenuItem::separator(),
                MenuItem::action("Find in Chat…", keymap::FindInChat),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Command Palette", keymap::OpenCommandPalette),
                MenuItem::separator(),
                MenuItem::action("Inbox", ShowInbox),
                MenuItem::action("Toggle Sidebar", keymap::ToggleSidebar),
                MenuItem::action("Toggle Tiled Chats", keymap::ToggleTeamChats),
                MenuItem::separator(),
                MenuItem::action("Actual Size", keymap::ResetZoom),
                MenuItem::action("Zoom In", keymap::ZoomIn),
                MenuItem::action("Zoom Out", keymap::ZoomOut),
                MenuItem::separator(),
                MenuItem::action("Enter Full Screen", ToggleFullScreen),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
            ],
            disabled: false,
        },
    ]
}

#[cfg(test)]
mod tests;
