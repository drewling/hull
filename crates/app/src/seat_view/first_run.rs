use gpui::{
    App, Context, FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px, svg,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit::TestSupportExt;

use crate::theme::{
    ActiveHullTheme as _, BODY_SIZE, CONTROL_HEIGHT_SM, META_SIZE, PAGE_TITLE_SIZE, SURFACE_RADIUS,
    spacing,
};

use super::SeatView;

const GUIDE_WIDTH: f32 = 720.0;
const MARK_SIZE: f32 = 64.0;

fn guide_row(
    number: &'static str,
    title: &'static str,
    description: &'static str,
    action: Option<gpui::AnyElement>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(spacing::SM))
        .child(
            div()
                .size(px(CONTROL_HEIGHT_SM))
                .flex_shrink_0()
                .rounded_full()
                .bg(theme.raised)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(crate::theme::LABEL_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(number),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .id(number)
                        .role(gpui::Role::Label)
                        .aria_label(format!("{number}: {title}"))
                        .text_size(px(BODY_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title)
                        .test_support(),
                )
                .child(
                    div()
                        .id(description)
                        .role(gpui::Role::Label)
                        .aria_label(description)
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(description)
                        .test_support(),
                ),
        )
        .children(action)
}

fn guide_heading(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(spacing::LG))
        .child(
            div()
                .size(px(MARK_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .data(include_bytes!(
                            "../../../../assets/icon/Hull.icon/Assets/icon.svg"
                        ))
                        .size(px(MARK_SIZE))
                        .text_color(theme.text),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(spacing::XXS))
                .child(
                    div()
                        .id("first-run-title")
                        .role(gpui::Role::Heading)
                        .aria_label("Welcome to Hull")
                        .text_size(px(PAGE_TITLE_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Welcome to Hull")
                        .test_support(),
                )
                .child(
                    div()
                        .id("first-run-subtitle")
                        .role(gpui::Role::Label)
                        .aria_label("Your AI team, led through one conversation.")
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Your AI team, led through one conversation.")
                        .test_support(),
                ),
        )
}

fn guide_panel_header(cx: &App) -> impl IntoElement + use<> {
    div()
        .pr(px(MARK_SIZE))
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(
            div()
                .id("first-run-panel-title")
                .role(gpui::Role::Heading)
                .aria_label("Getting started")
                .text_size(px(crate::theme::TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Getting started")
                .test_support(),
        )
        .child(
            div()
                .id("first-run-introduction")
                .role(gpui::Role::Label)
                .aria_label("A quick guide — you can explore without a project.")
                .text_size(px(META_SIZE))
                .text_color(cx.hull_theme().text_muted)
                .child("A quick guide — you can explore without a project.")
                .test_support(),
        )
}

impl SeatView {
    pub(super) fn showing_first_run(&self, cx: &App) -> bool {
        self.showing_open_folder(cx) && !self.first_run_dismissed
    }

    pub(super) fn first_run_owns_connect(&self, cx: &App) -> bool {
        self.showing_first_run(cx)
            && self
                .model_picker
                .as_ref()
                .is_none_or(|picker| !picker.read(cx).selected_route_ready())
            && matches!(
                self.data.provider_recovery_status(),
                hull_runtime::ProviderRecoveryStatus::NoRoute
            )
            && (self.provider_recovery_busy
                || self.provider_recovery.as_ref().is_some_and(|recovery| {
                    recovery.actions == [super::provider_recovery::Action::OpenSettings]
                }))
    }

    fn guide_provider_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let configured = self
            .model_picker
            .as_ref()
            .is_some_and(|picker| picker.read(cx).selected_route_ready());
        let connect = self
            .first_run_owns_connect(cx)
            .then(|| self.guide_connect_button(cx));
        let (title, description) = if configured {
            (
                "Provider configured",
                "Send a message to check the connection.",
            )
        } else {
            (
                "Connect a provider",
                "Configure a provider to power conversations.",
            )
        };
        guide_row("01", title, description, connect, cx)
    }

    fn guide_connect_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        gpui_kit::base::Button::new("first-run-connect")
            .accessibility_label(if self.provider_recovery_busy {
                "Refreshing provider settings"
            } else {
                "Connect a provider"
            })
            .disabled(self.provider_recovery_busy)
            .when(self.provider_recovery_busy, |button| button.opacity(0.6))
            .h(px(CONTROL_HEIGHT_SM))
            .px(px(spacing::SM))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .bg(theme.accent)
            .text_color(theme.on_accent)
            .text_size(px(META_SIZE))
            .hover(|style| style.bg(theme.accent.opacity(0.9)))
            .active(|style| style.bg(theme.accent.opacity(0.8)))
            .focus_visible(|style| {
                style.shadow(vec![
                    gpui::BoxShadow::new(
                        gpui::Pixels::ZERO,
                        gpui::Pixels::ZERO,
                        theme.focus.opacity(0.5).into(),
                    )
                    .spread_radius(px(spacing::XXXS)),
                ])
            })
            .on_click(cx.listener(|_, _, window, cx| {
                window.dispatch_action(Box::new(crate::keymap::OpenSettings), cx)
            }))
            .child(if self.provider_recovery_busy {
                "Refreshing…"
            } else {
                "Connect"
            })
            .into_any_element()
    }

    fn guide_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.hull_theme();
        div()
            .id("first-run-panel")
            .role(gpui::Role::Group)
            .aria_label("Getting started guide")
            .relative()
            .w_full()
            .max_w(px(GUIDE_WIDTH))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .p(px(spacing::MD))
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(guide_panel_header(cx))
            .child(self.guide_provider_row(cx))
            .child(guide_row(
                "02",
                "Talk to Hull",
                "Tell your lead what you need; Hull coordinates the team.",
                None,
                cx,
            ))
            .child(guide_row(
                "03",
                "Open a project when you need one",
                "Add a folder when your work needs one.",
                None,
                cx,
            ))
            .child(
                div()
                    .absolute()
                    .top(px(spacing::SM))
                    .right(px(spacing::SM))
                    .child(
                        Button::new("first-run-dismiss")
                            .label("Not now")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.first_run_dismissed = true;
                                this.focus_composer(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .test_support()
    }

    pub(super) fn first_run_guide(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.showing_first_run(cx) {
            return None;
        }
        Some(
            div()
                .id("first-run-guide")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(spacing::LG))
                .p(px(spacing::MD))
                .child(guide_heading(cx))
                .child(self.guide_panel(cx))
                .into_any_element(),
        )
    }
}
