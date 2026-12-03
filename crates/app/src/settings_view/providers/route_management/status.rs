use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};

use crate::{
    components::{error_state, loading_status},
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
    toast_stack::ToastWindowExt as _,
};

use super::{ProviderAddError, RouteOperation};
use crate::settings_view::providers::ProviderProfiles;

pub(in crate::settings_view::providers) fn render_status(
    profiles: &ProviderProfiles,
    window: &Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let route_management = &profiles.route_management;
    let theme = cx.hull_theme();
    let mut status = div().w_full().flex().flex_col().gap(px(spacing::XS));
    if route_management.is_loading() {
        status = status.child(loading_status(
            "configured-providers-loading",
            "Loading configured providers…",
            cx,
        ));
    }
    if let Some(failure) = profiles.load_error.clone() {
        if profiles.load_error_dismissed {
            let host = profiles.data.clone();
            status = status.child(error_state(
                "settings-provider-profiles-content-retry",
                "Couldn’t load provider profiles.",
                false,
                cx.listener(move |view, _, _, cx| {
                    let profiles = &mut view.provider_profiles;
                    if profiles.load_error_dismissed
                        && profiles
                            .load_error
                            .as_ref()
                            .is_some_and(|current| std::rc::Rc::ptr_eq(current, &failure))
                        && let (Some(data), Some(host)) = (&profiles.data, &host)
                        && data.same_host(host)
                    {
                        profiles.set_data(Some(data.clone()), cx);
                    }
                }),
                cx,
            ));
        }
    } else if route_management.has_load_error() {
        let host = route_management.data.clone();
        status = status.child(error_state(
            "settings-provider-routes-retry",
            "Configured providers could not be loaded.",
            false,
            cx.listener(move |view, _, _, cx| {
                let routes = &mut view.provider_profiles.route_management;
                if routes.has_load_error()
                    && let (Some(data), Some(host)) = (&routes.data, &host)
                    && data.same_host(host)
                {
                    routes.load_snapshot(data.clone(), cx);
                    cx.notify();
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
