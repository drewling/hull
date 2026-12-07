//! Provider rows: one card per connection with its status line and actions.

use super::{
    ProfileAction, ProfileActionKind, ProfileFeedback, ProfileStatus, ProviderProfileRow,
    ProviderProfiles, provider_action_context,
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
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable, h_flex};
use gpui_kit::TestSupportExt;
use hull_runtime::RouteId;
use hull_runtime::auth::{
    AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
    OAuthCredentialObservationState,
};
use hull_runtime::{ProviderRouteCredentialMode, ProviderRouteSummary};
use std::rc::Rc;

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
    let actions = h_flex().items_center().gap(px(spacing::XS)).child(action);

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
                    crate::components::ActionVariant::QuietIcon,
                    crate::components::ActionSize::Small,
                )
                .child(crate::components::DisclosureChevron::new(
                    gpui::ElementId::Name(format!("{row_id}-chevron").into()),
                    expanded,
                    crate::theme::ICON_SIZE_SM,
                ))
                .accessibility_label(format!(
                    "Manage {} models",
                    provider_label(row.option.provider)
                ))
                .tooltip("Manage models")
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.provider_profiles.open_models(route.clone(), cx)
                })),
            )
        });

    let waiting_for_code =
        row.busy && row.option.provider == AuthProvider::Anthropic && row.code_input.is_some();
    let content = div()
        .id(row_id.clone())
        .w_full()
        .flex()
        .flex_col()
        .child(content)
        .when(waiting_for_code, |column| {
            column.child(render_code_paste(index, &row_id, row, cx))
        });
    content.rounded_none().into_any_element()
}

/// Fallback for a blocked callback: paste the code or redirect address shown by the browser.
fn render_code_paste(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let Some(input) = row.code_input.clone() else {
        return div().into_any_element();
    };
    let empty = input.read(cx).value().trim().is_empty();
    div()
        .w_full()
        .pl(px(ROW_PAD_X))
        .pr(px(spacing::SM))
        .pb(px(spacing::SM))
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(
            div()
                .text_size(px(META_SIZE))
                .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child("Didn’t return to Hull? Paste the code or the address from the browser."),
        )
        .child(
            h_flex()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .id(format!("{row_id}-code"))
                        .role(gpui::Role::Group)
                        .aria_label("Sign-in code")
                        .min_w_0()
                        .flex_1()
                        .child(crate::components::text_input_state(
                            gpui_component::input::Input::new(&input).w_full(),
                            false,
                            false,
                            cx,
                        )),
                )
                .child(
                    crate::components::action_button(
                        format!("{row_id}-code-submit"),
                        crate::components::ActionVariant::Default,
                        crate::components::ActionSize::Small,
                    )
                    .label("Submit")
                    .accessibility_label("Submit sign-in code")
                    .disabled(empty)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.provider_profiles
                            .submit_sign_in_code(index, window, cx);
                    })),
                ),
        )
        .into_any_element()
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
                crate::components::ActionVariant::QuietIcon,
                crate::components::ActionSize::Small,
            )
            .child(crate::components::DisclosureChevron::new(
                gpui::ElementId::Name(format!("{row_id}-chevron").into()),
                expanded,
                crate::theme::ICON_SIZE_SM,
            ))
            .accessibility_label(format!("Manage {} models", route.display_name))
            .tooltip("Manage models")
            .on_click(cx.listener(move |view, _, _, cx| {
                view.provider_profiles.open_models(route_id.clone(), cx)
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
        crate::components::ActionVariant::Default,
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
            button
                .label(if kind == ProfileActionKind::TryAgain {
                    "Try again"
                } else {
                    "Sign in"
                })
                .accessibility_label(if kind == ProfileActionKind::TryAgain {
                    format!("Try signing in to {provider} again")
                } else {
                    format!("Sign in to {provider}")
                })
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if kind == ProfileActionKind::TryAgain {
                        super::completion::retry_connection(this, &route_id, &retry_id, cx);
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
            .label("Sign in")
            .accessibility_label(format!("Sign in to {provider}"))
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
    if matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::UnsupportedPlatform
        })
    ) {
        return ProfileActionKind::Disabled;
    }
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
        ProfileStatus::SignInRequired
            | ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession)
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
        ProfileStatus::SignInRequired => "Sign in again to load models.",
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            "Not connected."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. }) => {
            "Connected. Access is checked when a request runs."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::UnsupportedPlatform,
        }) => "Provider credentials are unavailable on this platform.",
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }) => "Couldn't read the saved connection. Retry.",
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

pub(super) fn render_connection_list(
    profiles: &ProviderProfiles,
    routes: &[hull_runtime::ProviderRouteSummary],
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let settings = profiles
        .data
        .as_ref()
        .and_then(|data| data.current_route_settings().ok());
    let rows = [
        hull_runtime::auth::AuthProvider::OpenAi,
        hull_runtime::auth::AuthProvider::Anthropic,
    ]
    .into_iter()
    .flat_map(|provider| {
        profiles
            .rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| row.option.provider == provider)
    })
    .map(|(index, row)| {
        let header = super::rows::render_profile_row(
            index,
            row,
            profiles.model_page.as_ref() == Some(&row.option.route_id),
            cx,
        );
        let header =
            provider_row_reveal(&row.option.route_id, header, &profiles.scroll, window, cx);
        render_provider_card(profiles, &row.option.route_id, header, cx)
    })
    .collect::<Vec<_>>();
    let rows = rows
        .into_iter()
        .chain(
            routes
                .iter()
                .filter(|route| {
                    route.credential_mode != hull_runtime::ProviderRouteCredentialMode::Subscription
                })
                .filter(|route| {
                    settings.as_ref().is_none_or(|settings| {
                        settings
                            .route_summaries
                            .iter()
                            .find(|summary| summary.id == route.route_id)
                            .is_none_or(|summary| summary.credential_route.is_none())
                    })
                })
                .enumerate()
                .map(|(index, route)| {
                    let header = super::rows::render_saved_route_row(
                        index,
                        route,
                        profiles.model_page.as_ref() == Some(&route.route_id),
                        cx,
                    );
                    let header =
                        provider_row_reveal(&route.route_id, header, &profiles.scroll, window, cx);
                    render_provider_card(profiles, &route.route_id, header, cx)
                }),
        )
        .collect::<Vec<_>>();
    let theme = cx.hull_theme();
    crate::components::outlined_surface(div(), theme)
        .w_full()
        .mt(px(spacing::XXS + spacing::XXXS))
        .flex()
        .flex_col()
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(row)
        }))
        .into_any_element()
}

fn provider_row_reveal(
    route: &RouteId,
    header: gpui::AnyElement,
    scroll: &gpui::ScrollHandle,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let state = window.use_keyed_state(
        format!("provider-row-reveal-{}", route.as_str()),
        cx,
        |_, cx| (cx.focus_handle(), Rc::<std::cell::Cell<bool>>::default()),
    );
    let (focus, was_focused) = state.read(cx).clone();
    crate::components::focus_reveal_region(
        crate::components::RevealScroll::BelowToast(scroll.clone()),
        &focus,
        &was_focused,
    )
    .child(header)
    .into_any_element()
}

fn render_provider_card(
    profiles: &ProviderProfiles,
    route: &hull_runtime::RouteId,
    header: gpui::AnyElement,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let page = profiles.model_drafts.get(route);
    let expanded = profiles.model_page.as_ref() == Some(route);
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(header)
        .when_some(page.filter(|_| expanded), |card, page| {
            card.child(page.render(cx))
        })
        .into_any_element()
}

#[cfg(test)]
mod unsupported_platform_tests {
    use super::*;

    #[test]
    fn unsupported_provider_status_never_offers_retry_or_sign_in() {
        let status =
            ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
                reason: CredentialLookupUnavailable::UnsupportedPlatform,
            });
        assert!(matches!(
            profile_action_kind(status, false, None, false),
            ProfileActionKind::Disabled
        ));
        assert!(matches!(
            profile_action_kind(status, true, None, false),
            ProfileActionKind::Disabled
        ));
        assert_eq!(
            status_presentation(status),
            "Provider credentials are unavailable on this platform."
        );
    }
}
