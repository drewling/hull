use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement, Styled, div, prelude::*,
    px,
};
use gpui_component::{
    Icon, IconName,
    button::{Button, ButtonVariants},
    dialog::Confirm,
    h_flex,
};
use hull_runtime::ProviderRouteSetupKind;

use crate::{
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing},
};

const PROVIDER_CHOICE_ROW_VERTICAL_PADDING: f32 = spacing::SM - spacing::XXXS / 2.0;

pub(super) fn render_provider_choices(
    weak: &gpui::WeakEntity<SettingsView>,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.hull_theme();
    let choices = [
        (
            ProviderRouteSetupKind::OpenAiApiKey,
            "OpenAI",
            "Connect with an API key",
        ),
        (
            ProviderRouteSetupKind::AnthropicApiKey,
            "Anthropic",
            "Connect with an API key",
        ),
        (
            ProviderRouteSetupKind::OpenRouterApiKey,
            "OpenRouter",
            "Access models through OpenRouter",
        ),
        (
            ProviderRouteSetupKind::OpenAiCompatible,
            "OpenAI-compatible",
            "Local servers and compatible APIs",
        ),
    ];
    let rows = choices
        .into_iter()
        .enumerate()
        .map(|(index, (provider, title, description))| {
            render_provider_choice(index, provider, title, description, weak.clone(), theme)
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(crate::theme::CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border)
        .children(rows)
        .into_any_element()
}

fn render_provider_choice(
    index: usize,
    provider: ProviderRouteSetupKind,
    title: &'static str,
    description: &'static str,
    weak: gpui::WeakEntity<SettingsView>,
    theme: crate::theme::Theme,
) -> AnyElement {
    let keyboard_weak = weak.clone();
    let button = Button::new(format!("provider-choice-{}", provider_key(provider)))
        .w_full()
        .h_auto()
        .px(px(spacing::SM))
        .py(px(PROVIDER_CHOICE_ROW_VERTICAL_PADDING))
        .when(index > 0, |button| {
            button.border_t_1().border_color(theme.border)
        })
        .ghost()
        .accessibility_label(format!("{title}. {description}"))
        .child(provider_choice_content(title, description, theme))
        .on_click(move |_, window, app| {
            weak.update(app, |view, cx| {
                view.provider_profiles
                    .route_management
                    .choose_provider(provider, window, cx);
            })
            .ok();
        });
    // The dialog's Confirm action consumes Enter, so route it to the focused choice first.
    div()
        .w_full()
        .on_action(move |_: &Confirm, window, app| {
            keyboard_weak
                .update(app, |view, cx| {
                    view.provider_profiles
                        .route_management
                        .choose_provider(provider, window, cx);
                })
                .ok();
            app.stop_propagation();
        })
        .child(button)
        .into_any_element()
}

fn provider_choice_content(
    title: &'static str,
    description: &'static str,
    theme: crate::theme::Theme,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(description),
                ),
        )
        .child(Icon::new(IconName::ChevronRight).size(px(META_SIZE)))
        .into_any_element()
}

fn provider_key(provider: ProviderRouteSetupKind) -> &'static str {
    match provider {
        ProviderRouteSetupKind::OpenAiApiKey => "openai",
        ProviderRouteSetupKind::AnthropicApiKey => "anthropic",
        ProviderRouteSetupKind::OpenRouterApiKey => "openrouter",
        ProviderRouteSetupKind::OpenAiCompatible => "compatible",
    }
}
