use gpui::App;

mod app_menu_bar;
mod context_menu;
mod dropdown_menu;
mod menu_item;
mod popup_menu;

pub use app_menu_bar::AppMenuBar;
pub use context_menu::{ContextMenu, ContextMenuExt, ContextMenuState};
pub use dropdown_menu::DropdownMenu;
pub(crate) use menu_item::MenuItemElement;
pub use popup_menu::{PopupMenu, PopupMenuItem};

/// The native glass layer for a menu-like surface, from the one host-supplied material.
pub fn menu_glass(window: &gpui::Window, id: String, cx: &App) -> Option<gpui::AnyElement> {
    use crate::ActiveTheme as _;
    crate::GlassSurface::layer(
        window,
        id,
        cx.theme().popup_menu_radius.unwrap_or(cx.theme().radius),
        cx.theme().popover,
        cx,
    )
}

pub(crate) fn init(cx: &mut App) {
    app_menu_bar::init(cx);
    popup_menu::init(cx);
}
