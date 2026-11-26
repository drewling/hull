//! Provider rows: one card per connection with its status line and actions.

use super::{
    ProfileAction, ProfileActionKind, ProfileFeedback, ProfileStatus, ProviderProfileRow,
    provider_action_context,
};
use crate::{
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, SURFACE_RADIUS, spacing},
};

/// Row geometry from the approved Providers frame: 20px inset, 94px tall, provider name 14px semibold.
const ROW_PAD_X: f32 = 20.0;
const ROW_MIN_HEIGHT: f32 = 94.0;
const NAME_SIZE: f32 = 14.0;
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex};
use gpui_kit::TestSupportExt;
use hull_runtime::auth::{
    AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
    OAuthCredentialObservationState,
};
use hull_runtime::{ProviderRouteCredentialMode, ProviderRouteSummary};

/// One rounded group, OpenAI then Anthropic; every connection is its own row, so a provider with several
/// profiles keeps one row each. The note under it says when access is actually checked.
pub(super) fn render_connection_list(
    profiles: &[ProviderProfileRow],
    routes: &[ProviderRouteSummary],
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let rows = [AuthProvider::OpenAi, AuthProvider::Anthropic]
        .into_iter()
        .flat_map(|provider| {
            profiles
                .iter()
                .enumerate()
                .filter(move |(_, row)| row.option.provider == provider)
        })
        .enumerate()
        .map(|(position, (index, row))| {
            div()
                .w_full()
                .when(position > 0, |wrapper| {
                    wrapper.border_t_1().border_color(theme.border)
                })
                .child(render_profile_row(index, row, cx))
        })
        .collect::<Vec<_>>();
    let rows = rows
        .into_iter()
        .chain(
            routes
                .iter()
                .filter(|route| route.credential_mode != ProviderRouteCredentialMode::Subscription)
                .enumerate()
                .map(|(index, route)| {
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(render_saved_route_row(index, route, cx))
                }),
        )
        .collect::<Vec<_>>();
    div()
        .w_full()
        .mt(px(spacing::XL))
        .flex()
        .flex_col()
        .gap(px(spacing::XL))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(rows),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("A saved connection is checked when a request runs."),
        )
        .into_any_element()
}

pub(super) fn render_profile_row(
    index: usize,
    row: &ProviderProfileRow,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let row_id = format!("settings-provider-profile-{index}");
    let action_focus = row.action_focus.clone();
    let route_retry_focus = row.route_retry_focus.clone();
    let is_saved = has_saved_session(row.status);
    let status_line = render_profile_status_line(row, is_saved, cx);
    let action = render_profile_action(index, &row_id, row, &action_focus, cx);
    let actions = h_flex()
        .items_center()
        .gap(px(spacing::XS))
        .child(action)
        .when_some(
            render_import_claude_code_action(index, &row_id, row, cx),
            gpui::ParentElement::child,
        )
        .when_some(
            row.feedback
                .filter(|feedback| feedback.retry_route_refresh && !row.busy)
                .map(|_| {
                    render_route_retry_action(
                        index,
                        &row_id,
                        provider_label(row.option.provider),
                        &route_retry_focus,
                        cx,
                    )
                }),
            gpui::ParentElement::child,
        );

    let content = div()
        .w_full()
        .min_h(px(ROW_MIN_HEIGHT))
        .px(px(ROW_PAD_X))
        .py(px(spacing::XS))
        .flex()
        .items_center()
        .gap(px(spacing::MD))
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
                .child(status_line)
                .children(row.feedback.map(|feedback| {
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(if feedback.is_error {
                            theme.status_error
                        } else {
                            theme.status_running
                        })
                        .child(feedback.message)
                })),
        )
        .child(actions)
        .when(is_saved, |content| {
            let route = row.option.route_id.clone();
            content.child(
                Button::new(format!("{row_id}-models"))
                    .icon(gpui_component::IconName::ChevronRight)
                    .ghost()
                    .small()
                    .accessibility_label(format!(
                        "Manage {} models",
                        provider_label(row.option.provider)
                    ))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.provider_profiles
                            .open_models(route.clone(), window, cx)
                    })),
            )
        });

    theme.list_row(content.id(row_id), false).into_any_element()
}

fn render_saved_route_row(
    index: usize,
    route: &ProviderRouteSummary,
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
        .px(px(ROW_PAD_X))
        .py(px(spacing::XS))
        .flex()
        .items_center()
        .gap(px(spacing::MD))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(spacing::XXXS))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(NAME_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(route.display_name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child(crate::model_display::name(&route.model_id)),
                )
                .child(
                    h_flex()
                        .gap(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Route saved")
                        .child("·")
                        .child(mode)
                        .when(route.is_default, |row| row.child("· Default")),
                ),
        )
        .child({
            let route_id = route.route_id.clone();
            Button::new(format!("{row_id}-models"))
                .icon(gpui_component::IconName::ChevronRight)
                .ghost()
                .small()
                .accessibility_label(format!("Manage {} models", route.display_name))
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

fn render_route_retry_action(
    index: usize,
    row_id: &str,
    provider: &str,
    focus: &FocusHandle,
    cx: &mut Context<SettingsView>,
) -> Button {
    let restore_focus = focus.clone();
    Button::new(format!("{row_id}-retry-routes"))
        .label("Refresh models")
        .accessibility_label(format!("Refresh models for {provider}"))
        .small()
        .outline()
        .track_focus(focus)
        .on_click(cx.listener(move |this, _, _, cx| {
            let parent_focus = this.focus.clone();
            let context = provider_action_context(this, restore_focus.clone(), parent_focus);
            this.provider_profiles
                .start_action(index, ProfileAction::RetryRoutes, context, cx);
        }))
}

fn render_import_claude_code_action(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    cx: &mut Context<SettingsView>,
) -> Option<Button> {
    let signed_out = matches!(
        profile_action_kind(row.status, row.busy, row.feedback),
        ProfileActionKind::SignIn | ProfileActionKind::TryAgain
    );
    if row.option.provider != AuthProvider::Anthropic || !signed_out {
        return None;
    }
    let restore_focus = row.action_focus.clone();
    Some(
        Button::new(format!("{row_id}-import-claude-code"))
            .label("Use my Claude Code login")
            .small()
            .outline()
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
    let action_kind = profile_action_kind(row.status, row.busy, row.feedback);
    let is_saved = has_saved_session(row.status);
    // Every action names its provider, so two Connect buttons are not the same name to assistive technology.
    let provider = provider_label(row.option.provider);
    let phase = match (row.busy, is_saved) {
        (true, true) => LoadingPhase::Updating,
        (true, false) => LoadingPhase::Waiting,
        (false, _) => LoadingPhase::Checking,
    };
    let (loading_label, loading_accessible) = loading_names(phase, provider);
    match action_kind {
        ProfileActionKind::Loading => Button::new(format!("{row_id}-action"))
            .label(loading_label)
            .accessibility_label(loading_accessible)
            .small()
            .outline()
            .disabled(true)
            .track_focus(action_focus),
        ProfileActionKind::SignOut => {
            let restore_focus = action_focus.clone();
            Button::new(format!("{row_id}-action"))
                .label("Disconnect")
                .accessibility_label(format!("Disconnect {provider}"))
                .small()
                .outline()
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
        ProfileActionKind::RetryStatus => Button::new(format!("{row_id}-action"))
            .label("Retry")
            .accessibility_label(format!("Retry checking {provider}"))
            .small()
            .outline()
            .track_focus(action_focus)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(row) = this.provider_profiles.rows.get_mut(index) {
                    row.feedback = None;
                }
                this.provider_profiles.observe_row(index, cx);
                cx.notify();
            })),
        kind @ (ProfileActionKind::TryAgain | ProfileActionKind::SignIn) => {
            let restore_focus = action_focus.clone();
            Button::new(format!("{row_id}-action"))
                .label(if kind == ProfileActionKind::TryAgain {
                    "Try again"
                } else {
                    "Connect"
                })
                .accessibility_label(if kind == ProfileActionKind::TryAgain {
                    format!("Try connecting {provider} again")
                } else {
                    format!("Connect {provider}")
                })
                .small()
                .outline()
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let parent_focus = this.focus.clone();
                    let context =
                        provider_action_context(this, restore_focus.clone(), parent_focus);
                    this.provider_profiles
                        .start_action(index, ProfileAction::SignIn, context, cx);
                }))
        }
        ProfileActionKind::Disabled => Button::new(format!("{row_id}-action"))
            .label("Connect")
            .accessibility_label(format!("Connect {provider}"))
            .small()
            .outline()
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
                .w(px(6.0))
                .h(px(6.0))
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
    feedback: Option<ProfileFeedback>,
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
            ProfileActionKind::TryAgain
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
