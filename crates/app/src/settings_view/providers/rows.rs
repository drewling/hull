//! Provider rows: one card per connection with its status line and actions.

use super::{
    ProfileAction, ProfileActionKind, ProfileFeedback, ProfileStatus, ProviderProfileRow,
    provider_action_context,
};
use crate::{
    settings_view::SettingsView,
    theme::{
        ActiveHullTheme as _, BODY_SIZE, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT,
        SETTINGS_ROW_TEXT_GAP, STATUS_DOT_SIZE, spacing,
    },
};

/// Provider-card geometry from the live Providers frame.
const ROW_PAD_X: f32 = 20.0;
const ROW_MIN_HEIGHT: f32 = 84.0;
const NAME_SIZE: f32 = 14.0;
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable, h_flex};
use gpui_kit::TestSupportExt;
use hull_runtime::auth::{
    AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
    OAuthCredentialObservationState,
};
use hull_runtime::{ProviderRouteCredentialMode, ProviderRouteSummary};

const OPENROUTER_LIGHT: u32 = 0x7624f4;
const OPENROUTER_DARK: u32 = 0xa27cff;

fn provider_tile(provider: &str, cx: &Context<SettingsView>) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let mark = match provider {
        "OpenAI" => Some((
            if theme.dark {
                "provider/openai-dark.svg"
            } else {
                "provider/openai-light.svg"
            },
            theme.text,
        )),
        "Anthropic" => Some((
            "provider/anthropic.svg",
            gpui::rgb(crate::assets::ANTHROPIC_MARK_COLOR),
        )),
        "OpenRouter" => Some((
            "provider/openrouter.svg",
            gpui::rgb(if theme.dark {
                OPENROUTER_DARK
            } else {
                OPENROUTER_LIGHT
            }),
        )),
        _ => None,
    };
    div()
        .size(px(spacing::LG + spacing::MD))
        .flex_shrink_0()
        .rounded(px(spacing::XS))
        .bg(theme.surface)
        .flex()
        .items_center()
        .justify_center()
        .child(match mark {
            Some((path, color)) => gpui::svg()
                .path(path)
                .size(px(crate::theme::ICON_SIZE))
                .text_color(color)
                .into_any_element(),
            None => gpui_component::Icon::new(gpui_kit::assets::IconName::Server)
                .size(px(crate::theme::ICON_SIZE))
                .text_color(theme.text_muted)
                .into_any_element(),
        })
        .into_any_element()
}

fn compact_header(row: gpui::Div) -> gpui::Div {
    row.min_h(px(spacing::XXXL - spacing::XXS))
        .pt(px(spacing::MD + spacing::XXXS))
        .pb(px(spacing::XXXS))
}

pub(super) fn render_profile_row(
    index: usize,
    row: &ProviderProfileRow,
    expanded: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let row_id = format!("settings-provider-profile-{index}");
    let action_focus = row.action_focus.clone();
    let is_saved = has_saved_session(row.status);
    let status_line = render_profile_status_line(row, is_saved, cx);
    let action = render_profile_action(index, &row_id, row, &action_focus, cx);
    let actions = h_flex()
        .items_center()
        .gap(px(spacing::XS))
        .child(action)
        .when_some(
            row.feedback
                .as_ref()
                .filter(|feedback| {
                    row.feedback_dismissed && feedback.retry_route_refresh && !row.busy
                })
                .map(|feedback| {
                    let route = row.option.route_id.clone();
                    let identity = row.feedback_id.clone();
                    let focus = row.route_retry_focus.clone();
                    let label = if feedback.retry_metadata.is_some() {
                        "Retry saving connection"
                    } else {
                        "Retry refreshing provider settings"
                    };
                    crate::components::action_button(
                        format!("{row_id}-retry-routes"),
                        crate::components::ActionVariant::Outline,
                        crate::components::ActionSize::Small,
                    )
                    .label("Retry")
                    .accessibility_label(label)
                    .track_focus(&focus)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !view.visible || view.page != super::super::SettingsPage::Providers {
                            return;
                        }
                        super::completion::retry_connection(
                            view,
                            &route,
                            &identity,
                            (ProfileAction::RetryRoutes, true),
                            cx,
                        );
                    }))
                }),
            gpui::ParentElement::child,
        );

    let content = div()
        .w_full()
        .min_h(px(ROW_MIN_HEIGHT))
        .pl(px(ROW_PAD_X))
        .pr(px(spacing::SM))
        .py(px(spacing::XS))
        .when(expanded, compact_header)
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .child(provider_tile(
            match row.option.provider {
                AuthProvider::OpenAi => "OpenAI",
                AuthProvider::Anthropic => "Anthropic",
            },
            cx,
        ))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_baseline()
                        .gap(px(spacing::XS))
                        .child(
                            div()
                                .text_size(px(NAME_SIZE))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(provider_label(row.option.provider)),
                        )
                        .children(row.label.clone().map(|label| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(BODY_SIZE))
                                .text_color(theme.text_muted)
                                .child(label)
                        })),
                )
                .child(status_line),
        )
        .child(actions)
        .when(is_saved, |content| {
            let route = row.option.route_id.clone();
            content.child(
                crate::components::action_button(
                    format!("{row_id}-models"),
                    crate::components::ActionVariant::IconSquare,
                    crate::components::ActionSize::Small,
                )
                .icon(if expanded {
                    gpui_component::IconName::ChevronDown
                } else {
                    gpui_component::IconName::ChevronRight
                })
                .accessibility_label(format!(
                    "Manage {} models",
                    provider_label(row.option.provider)
                ))
                .tooltip("Manage models")
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.provider_profiles
                        .open_models(route.clone(), window, cx)
                })),
            )
        });

    let content = div()
        .id(row_id.clone())
        .w_full()
        .flex()
        .flex_col()
        .child(content)
        .when_some(
            render_import_claude_code_action(index, &row_id, row, cx),
            |content, action| {
                content.child(
                    h_flex()
                        .justify_end()
                        .pr(px(spacing::SM))
                        .pb(px(spacing::SM))
                        .child(action),
                )
            },
        );
    content.rounded_none().into_any_element()
}

pub(super) fn render_saved_route_row(
    index: usize,
    route: &ProviderRouteSummary,
    expanded: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let row_id = format!("settings-provider-route-{index}");
    let mode = match route.credential_mode {
        ProviderRouteCredentialMode::ApiKey => "API key route",
        ProviderRouteCredentialMode::Keyless => "Keyless route",
        ProviderRouteCredentialMode::Subscription => "Subscription route",
    };
    let content = div()
        .w_full()
        .min_h(px(ROW_MIN_HEIGHT))
        .pl(px(ROW_PAD_X))
        .pr(px(spacing::SM))
        .py(px(spacing::XS))
        .when(expanded, compact_header)
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .child(provider_tile(route.provider_name, cx))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(SETTINGS_ROW_TEXT_GAP))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(NAME_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(crate::model_display::name(&route.model_id)),
                )
                .child(
                    h_flex()
                        .gap(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .child(route.display_name.clone())
                        .child("·")
                        .child(mode)
                        .when(route.is_default, |row| row.child("· Default")),
                ),
        )
        .child({
            let route_id = route.route_id.clone();
            crate::components::action_button(
                format!("{row_id}-models"),
                crate::components::ActionVariant::IconSquare,
                crate::components::ActionSize::Small,
            )
            .icon(if expanded {
                gpui_component::IconName::ChevronDown
            } else {
                gpui_component::IconName::ChevronRight
            })
            .accessibility_label(format!("Manage {} models", route.display_name))
            .tooltip("Manage models")
            .on_click(cx.listener(move |view, _, window, cx| {
                view.provider_profiles
                    .open_models(route_id.clone(), window, cx)
            }))
        });
    let label = if route.is_default {
        format!(
            "{}; {}; {}; default route",
            route.display_name,
            crate::model_display::name(&route.model_id),
            mode
        )
    } else {
        format!(
            "{}; {}; {}",
            route.display_name,
            crate::model_display::name(&route.model_id),
            mode
        )
    };
    theme
        .list_row(
            content
                .id(row_id)
                .role(gpui::Role::Label)
                .aria_label(label)
                .test_support(),
            false,
        )
        .into_any_element()
}

fn render_import_claude_code_action(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    cx: &mut Context<SettingsView>,
) -> Option<Button> {
    let signed_out = matches!(
        profile_action_kind(
            row.status,
            row.busy,
            row.feedback.as_ref(),
            row.feedback_dismissed
        ),
        ProfileActionKind::SignIn | ProfileActionKind::TryAgain
    );
    if row.option.provider != AuthProvider::Anthropic || !signed_out {
        return None;
    }
    let restore_focus = row.action_focus.clone();
    Some(
        crate::components::action_button(
            format!("{row_id}-import-claude-code"),
            crate::components::ActionVariant::Outline,
            crate::components::ActionSize::Small,
        )
        .label("Use my Claude Code login")
        .glass()
        .tooltip("Copies the Claude Code login on this Mac into Hull's Keychain")
        .on_click(cx.listener(move |this, _, _, cx| {
            let parent_focus = this.focus.clone();
            let context = provider_action_context(this, restore_focus.clone(), parent_focus);
            this.provider_profiles.start_action(
                index,
                ProfileAction::ImportClaudeCode,
                context,
                cx,
            );
        })),
    )
}

fn render_profile_action(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    action_focus: &FocusHandle,
    cx: &mut Context<SettingsView>,
) -> Button {
    let action_kind = profile_action_kind(
        row.status,
        row.busy,
        row.feedback.as_ref(),
        row.feedback_dismissed,
    );
    let is_saved = has_saved_session(row.status);
    // Every action names its provider, so two Connect buttons are not the same name to assistive technology.
    let provider_id = row.option.provider;
    let route_id = row.option.route_id.clone();
    let feedback = row.feedback.clone();
    let provider = provider_label(provider_id);
    let phase = match (row.busy, is_saved) {
        (true, true) => LoadingPhase::Updating,
        (true, false) => LoadingPhase::Waiting,
        (false, _) => LoadingPhase::Checking,
    };
    let (loading_label, loading_accessible) = loading_names(phase, provider);
    let button = crate::components::action_button(
        format!("{row_id}-action"),
        crate::components::ActionVariant::Outline,
        crate::components::ActionSize::Small,
    );
    match action_kind {
        ProfileActionKind::Loading => button
            .label(loading_label)
            .accessibility_label(loading_accessible)
            .role(gpui::Role::Status)
            .disabled(true)
            .track_focus(action_focus),
        ProfileActionKind::SignOut => {
            let restore_focus = action_focus.clone();
            button
                .label("Disconnect")
                .accessibility_label(format!("Disconnect {provider}"))
                .tooltip("Removes saved credentials for this provider from this Mac")
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let parent_focus = this.focus.clone();
                    let context =
                        provider_action_context(this, restore_focus.clone(), parent_focus);
                    this.provider_profiles
                        .start_action(index, ProfileAction::SignOut, context, cx);
                }))
        }
        ProfileActionKind::RetryStatus => button
            .label("Retry")
            .accessibility_label(format!("Retry checking {provider}"))
            .track_focus(action_focus)
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(row) = this.provider_profiles.rows.get_mut(index) else {
                    return;
                };
                if row.option.provider != provider_id
                    || row.option.route_id != route_id
                    || row.feedback != feedback
                    || profile_action_kind(
                        row.status,
                        row.busy,
                        row.feedback.as_ref(),
                        row.feedback_dismissed,
                    ) != ProfileActionKind::RetryStatus
                {
                    return;
                }
                row.feedback = None;
                this.provider_profiles.observe_row(index, cx);
                cx.notify();
            })),
        kind @ (ProfileActionKind::TryAgain | ProfileActionKind::SignIn) => {
            let restore_focus = action_focus.clone();
            let retry_id = row.feedback_id.clone();
            let retry_action = row.retry_sign_in_action;
            let retry_import = matches!(retry_action, ProfileAction::ImportClaudeCode);
            button
                .glass()
                .label(if kind == ProfileActionKind::TryAgain {
                    "Try again"
                } else {
                    "Connect"
                })
                .accessibility_label(if kind == ProfileActionKind::TryAgain && retry_import {
                    "Try importing Claude Code login again".to_owned()
                } else if kind == ProfileActionKind::TryAgain {
                    format!("Try connecting {provider} again")
                } else {
                    format!("Connect {provider}")
                })
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if kind == ProfileActionKind::TryAgain {
                        super::completion::retry_connection(
                            this,
                            &route_id,
                            &retry_id,
                            (retry_action, true),
                            cx,
                        );
                    } else {
                        let parent_focus = this.focus.clone();
                        let context =
                            provider_action_context(this, restore_focus.clone(), parent_focus);
                        this.provider_profiles.start_action(
                            index,
                            ProfileAction::SignIn,
                            context,
                            cx,
                        );
                    }
                }))
        }
        ProfileActionKind::Disabled => button
            .glass()
            .label("Connect")
            .accessibility_label(format!("Connect {provider}"))
            .disabled(true)
            .track_focus(action_focus),
    }
}

fn has_saved_session(status: ProfileStatus) -> bool {
    matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. })
    )
}

fn render_profile_status_line(
    row: &ProviderProfileRow,
    is_saved: bool,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    if matches!(row.status, ProfileStatus::Checking) && !row.busy {
        return div()
            .h(px(META_SIZE))
            .w(px(112.0))
            .bg(theme.hover)
            .into_any_element();
    }

    let status_label = if row.busy {
        if is_saved {
            "Updating…".to_owned()
        } else {
            "Waiting for browser…".to_owned()
        }
    } else {
        status_presentation(row.status)
    };
    let label = div()
        .min_w_0()
        .flex_1()
        .whitespace_normal()
        .text_size(px(BODY_SIZE))
        .text_color(if is_saved && !row.busy {
            theme.text
        } else {
            theme.text_muted
        })
        .child(status_label);
    let mut line = div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(spacing::XS));
    if is_saved && !row.busy {
        line = line.child(
            div()
                .size(px(STATUS_DOT_SIZE))
                .rounded_full()
                .bg(theme.status_running),
        );
    }
    if row.busy {
        line = line.child(crate::hull_spinner::hull_spinner(
            crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
            false,
            cx,
        ));
    }
    line.child(label).into_any_element()
}

fn profile_action_kind(
    status: ProfileStatus,
    busy: bool,
    feedback: Option<&ProfileFeedback>,
    dismissed: bool,
) -> ProfileActionKind {
    if busy || matches!(status, ProfileStatus::Checking) {
        ProfileActionKind::Loading
    } else if matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. })
    ) {
        ProfileActionKind::SignOut
    } else if matches!(
        status,
        ProfileStatus::Unavailable
            | ProfileStatus::Observed(
                OAuthCredentialObservationState::LookupUnavailable { .. }
                    | OAuthCredentialObservationState::Uninspectable { .. }
            )
    ) {
        ProfileActionKind::RetryStatus
    } else if matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession)
    ) {
        if feedback.is_some_and(|feedback| feedback.retry_sign_in) {
            if dismissed {
                ProfileActionKind::TryAgain
            } else {
                ProfileActionKind::Disabled
            }
        } else {
            ProfileActionKind::SignIn
        }
    } else {
        ProfileActionKind::Disabled
    }
}

#[derive(Clone, Copy)]
enum LoadingPhase {
    Updating,
    Waiting,
    Checking,
}

/// Visible text and the spoken name of the disabled in-progress action, so they never disagree.
fn loading_names(phase: LoadingPhase, provider: &str) -> (&'static str, String) {
    match phase {
        LoadingPhase::Updating => ("Updating…", format!("Updating {provider}")),
        LoadingPhase::Waiting => ("Waiting…", format!("Waiting for {provider} sign-in")),
        LoadingPhase::Checking => ("Checking…", format!("Checking {provider}")),
    }
}

pub(super) fn provider_label(provider: AuthProvider) -> &'static str {
    match provider {
        AuthProvider::OpenAi => "OpenAI / ChatGPT",
        AuthProvider::Anthropic => "Anthropic",
    }
}

/// A saved session reads as connected. The provider adapters renew access tokens on use,
/// so their expiry is not something the user acts on.
fn status_presentation(status: ProfileStatus) -> String {
    match status {
        ProfileStatus::Checking => "Checking saved credentials…",
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            "Not connected."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. }) => {
            "Connected. Access is checked when a request runs."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        }) => "Keychain access was denied. Allow Hull in Keychain Access, then Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }) => "Keychain couldn't read the saved connection. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::InvalidRouteMetadata,
        }) => "Provider settings are invalid. Check this provider's settings.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::LocalMetadataUnavailable,
        }) => "Local connection details are unavailable. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::ProviderLookupUnavailable,
        }) => "Provider connection could not be inspected. Retry.",
        ProfileStatus::Unavailable => "Couldn't check connection status. Retry.",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::{LoadingPhase, loading_names};

    #[test]
    fn busy_actions_are_named_for_what_is_happening() {
        assert_eq!(
            loading_names(LoadingPhase::Waiting, "Anthropic").1,
            "Waiting for Anthropic sign-in"
        );
        assert_eq!(
            loading_names(LoadingPhase::Updating, "Anthropic").1,
            "Updating Anthropic"
        );
        assert_eq!(
            loading_names(LoadingPhase::Checking, "Anthropic").1,
            "Checking Anthropic"
        );
    }
}
