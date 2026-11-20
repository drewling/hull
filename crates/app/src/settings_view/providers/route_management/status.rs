use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{Sizable, button::Button, h_flex};

use crate::{
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, META_SIZE, spacing},
};

use super::RouteManagement;

pub(super) fn render_status(
    route_management: &RouteManagement,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let theme = cx.hull_theme();
    let mut status = div().w_full().flex().flex_col().gap(px(spacing::XS));
    if route_management.is_loading() {
        status = status.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Loading configured providers…"),
        );
    }
    if route_management.has_load_error() {
        status = status.child(render_load_error(cx));
    }
    if let Some(notice) = route_management.recovery_notice {
        status = status.child(render_notice(route_management, notice, true, cx));
    }
    if let Some(notice) = route_management.notice {
        status = status.child(render_notice(route_management, notice, false, cx));
    }
    status.into_any_element()
}

fn render_load_error(cx: &mut Context<SettingsView>) -> impl gpui::IntoElement {
    let theme = cx.hull_theme();
    h_flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.status_error)
                .child("Configured providers could not be loaded."),
        )
        .child(
            Button::new("settings-provider-routes-retry")
                .label("Retry")
                .small()
                .outline()
                .on_click(cx.listener(|view, _, _, cx| {
                    view.provider_profiles.route_management.retry_load(cx);
                })),
        )
}

fn render_notice(
    route_management: &RouteManagement,
    notice: super::RouteNotice,
    can_refresh_runtime: bool,
    cx: &mut Context<SettingsView>,
) -> impl gpui::IntoElement {
    let theme = cx.hull_theme();
    h_flex()
        .items_center()
        .gap(px(spacing::SM))
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(if notice.is_error {
                    theme.status_error
                } else {
                    theme.text_muted
                })
                .child(notice.message),
        )
        .when(
            can_refresh_runtime
                && route_management.data.is_some()
                && !route_management.is_adding()
                && !route_management.is_refreshing_runtime()
                && !route_management.is_loading(),
            |row| {
                row.child(
                    Button::new("settings-provider-routes-refresh-runtime")
                        .label("Refresh routes")
                        .small()
                        .outline()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.provider_profiles
                                .route_management
                                .refresh_runtime_routes(cx);
                        })),
                )
            },
        )
}
