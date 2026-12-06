use gpui::{App, Styled, px};
use gpui_component::ThemeStyled as _;

use crate::theme::MENU_RADIUS;

/// Shared geometry for menu surfaces, content and rows, so every menu in the app
/// (composer menus, command suggestions, the project switcher) lines up.
pub(crate) trait MenuStyle: Styled + Sized {
    /// The menu surface: the popover look rounded to the menu radius.
    fn menu_surface_style(self, cx: &App) -> Self {
        self.popover_style(cx).rounded(px(MENU_RADIUS))
    }

    /// Inset and row gap of the menu content.
    fn menu_content_style(self) -> Self {
        self.p(px(4.)).gap(px(2.))
    }

    /// Corner radius and horizontal inset of one menu row, concentric with the surface.
    fn menu_row_style(self) -> Self {
        self.rounded(px((MENU_RADIUS - 4.).max(0.))).px(px(8.))
    }
}

impl<T: Styled + Sized> MenuStyle for T {}
