use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    components::{error_state, loading_state},
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
    toast_stack::ToastWindowExt as _,
};

use super::{ProviderAddError, RouteManagement, RouteOperation};

pub(in crate::settings_view::providers) fn render_status(
    route_management: &RouteManagement,
    window: &Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    let mut status = div().w_full().flex().flex_col().gap(px(spacing::XS));
    if route_management.is_loading() {
        status = status.child(
            loading_state("Loading configured providers…", cx)
                .id("configured-providers-loading")
                .role(gpui::Role::Status)
                .aria_label("Loading configured providers…"),
        );
    }
    if route_management.has_load_error() {
        let host = route_management.data.clone();
        status = status.child(error_state(
            "settings-provider-routes-retry",
            "Configured providers could not be loaded.",
            false,
            cx.listener(move |view, _, _, cx| {
                let routes = &mut view.provider_profiles.route_management;
                if routes.has_load_error()
                    && host.as_ref().is_some_and(|host| {
                        routes
                            .data
                            .as_ref()
                            .is_some_and(|data| data.same_host(host))
                    })
                {
                    routes.retry_load(cx);
                }
            }),
            cx,
        ));
    }
    if route_management.operation == RouteOperation::Idle
        && let Some((_, _, _, identity)) = &route_management.retry_add
        && !window.has_toast::<ProviderAddError>(cx)
    {
        let identity = identity.clone();
        status = status.child(error_state(
            "settings-provider-add-content-retry",
            "Couldn’t save provider.",
            false,
            cx.listener(move |view, _, window, cx| {
                view.provider_profiles
                    .route_management
                    .retry_add(&identity, window, cx);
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
