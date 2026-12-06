//! The measured application content region, per window. Toasts, popups and dialogs
//! place themselves inside it, so the shell reports its bounds here.

use gpui::{App, Bounds, Context, IntoElement, Pixels, Render, Window};
use gpui_kit::base::{Root, RootPlugin};

#[derive(Default)]
pub(crate) struct ContentRegion {
    bounds: Option<Bounds<Pixels>>,
}

impl RootPlugin for ContentRegion {
    fn has_open_layers(&self, _: &App) -> bool {
        false
    }
}

impl Render for ContentRegion {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

impl ContentRegion {
    pub(crate) fn register(cx: &mut App) {
        Root::register_plugin(cx, |_, _| Self::default());
    }

    fn get(window: &Window, cx: &App) -> Option<gpui::Entity<Self>> {
        window.root::<Root>().flatten()?.read(cx).plugin::<Self>()
    }

    /// The application content region, excluding persistent navigation.
    pub(crate) fn bounds(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        Self::get(window, cx)?.read(cx).bounds
    }

    /// Record the content region during prepaint.
    pub(crate) fn set(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        if let Some(region) = Self::get(window, cx) {
            region.update(cx, |region, cx| {
                if region.bounds != Some(bounds) {
                    region.bounds = Some(bounds);
                    cx.notify();
                }
            });
        }
    }
}
