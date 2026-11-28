use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use crate::{
    components::{error_state, loading_state},
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};

use super::RouteManagement;

pub(in crate::settings_view::providers) fn render_status(
    route_management: &RouteManagement,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    let mut status = div().w_full().flex().flex_col().gap(px(spacing::XS));
    if route_management.is_loading() {
        status = status.child(loading_state("Loading configured providers…", cx));
    }
    if route_management.has_load_error() {
        status = status.child(error_state(
            "settings-provider-routes-retry",
            "Configured providers could not be loaded.",
            false,
            cx.listener(|view, _, _, cx| {
                view.provider_profiles.route_management.retry_load(cx);
            }),
            cx,
        ));
    }
    if let Some(notice) = route_management.notice {
        status = status.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(notice),
        );
    }
    status.into_any_element()
}
