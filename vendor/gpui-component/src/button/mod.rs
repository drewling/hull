mod button;
mod button_group;
mod button_icon;
mod dropdown_button;
mod toggle;

pub use button::*;
pub use button_group::*;
pub(crate) use button_icon::*;
pub use dropdown_button::*;
pub use toggle::*;

/// Supplies native material beneath a shared button, when supported.
pub struct ButtonGlass(
    pub fn(&gpui::Window, String, gpui::Pixels, gpui::Hsla) -> Option<gpui::AnyElement>,
);

impl gpui::Global for ButtonGlass {}
