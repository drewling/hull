//! Provider rows: one row per connection with its status line and actions.

use super::{
    ProfileAction, ProfileActionKind, ProfileFeedback, ProfileStatus, ProviderProfileRow,
    ProviderProfiles, provider_action_context,
};
use crate::{
    components::{
        back_button, settings_group, settings_row_box, settings_row_shell, settings_row_text,
        settings_tile,
    },
    hull_row::HullRow,
    settings_view::SettingsView,
    theme::{ActiveHullTheme as _, META_SIZE, SETTINGS_ROW_META_LINE_HEIGHT, spacing},
};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable, Icon, IconName, h_flex};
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
    settings_tile(cx)
        .child(match mark {
            Some((path, color)) => gpui::svg()
                .path(path)
                .size(px(crate::theme::ICON_SIZE))
                .text_color(color)
                .into_any_element(),
            None => Icon::new(gpui_kit::assets::IconName::Server)
                .text_color(theme.text_muted)
                .into_any_element(),
        })
        .into_any_element()
}

pub(super) fn render_profile_row(
    index: usize,
    row: &ProviderProfileRow,
    is_default: bool,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let row_id = format!("settings-provider-profile-{index}");
    let action_focus = row.action_focus.clone();
    let is_saved = has_saved_session(row.status);
    // A working account says what it is; a status is shown only when something is wrong or moving.
    let status_line = if is_saved && !row.busy {
        let default = if is_default { " · Default" } else { "" };
        div()
            .child(format!("Subscription{default}"))
            .into_any_element()
    } else {
        render_profile_status_line(row, cx)
    };
    let action = render_profile_action(index, &row_id, row, &action_focus, cx);
    // A healthy account has no row action, so the row is where focus returns.
    let row_focus = action.is_none().then(|| action_focus.clone());

    let title = h_flex()
        .min_w_0()
        .items_baseline()
        .gap(px(spacing::XS))
        .child(provider_label(row.option.provider))
        .children(row.label.clone().map(|label| {
            div()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(theme.text_muted)
                .child(label)
        }));
    let tile = provider_tile(
        match row.option.provider {
            AuthProvider::OpenAi => "OpenAI",
            AuthProvider::Anthropic => "Anthropic",
        },
        cx,
    );
    let text = settings_row_text(title, Some(status_line), cx);
    // Only a saved account has a page of its own.
    let content = if is_saved {
        let route = row.option.route_id.clone();
        let mut open = HullRow::new(format!("{row_id}-models")).accessibility_label(format!(
            "Manage {} models",
            provider_label(row.option.provider)
        ));
        open = match &row_focus {
            Some(focus) => open.track_focus(focus),
            None => open.focusable(),
        };
        settings_row_box(open)
            .child(tile)
            .child(text)
            .children(action)
            .child(Icon::new(IconName::ChevronRight).size(px(crate::theme::ICON_SIZE_SM)))
            .on_click(cx.listener(move |view, _, window, cx| {
                view.open_provider_account(route.clone(), window, cx);
            }))
            .into_any_element()
    } else {
        settings_row_shell()
            .flex_nowrap()
            .child(tile)
            .child(text)
            .children(action)
            .into_any_element()
    };

    div()
        .id(row_id.clone())
        .w_full()
        .flex()
        .flex_col()
        .child(content)
        .when(waits_for_code(row), |column| {
            column.child(
                div()
                    .px(px(spacing::XS))
                    .pb(px(spacing::XS))
                    .child(render_code_paste(index, &row_id, row, cx)),
            )
        })
        .into_any_element()
}

fn waits_for_code(row: &ProviderProfileRow) -> bool {
    row.busy && row.option.provider == AuthProvider::Anthropic && row.code_input.is_some()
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
        .pt(px(spacing::XS))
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
                        crate::components::ActionSize::Default,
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

/// The kind of access a saved key or endpoint gives, and the name it is listed under:
/// "OpenRouter" for the only one of its provider, "OpenRouter 2" for the next.
fn saved_route_names(route: &ProviderRouteSummary) -> (&str, &'static str) {
    let title = route
        .display_name
        .strip_suffix(" 1")
        .unwrap_or(&route.display_name);
    let mode = match route.credential_mode {
        ProviderRouteCredentialMode::ApiKey => "API key",
        ProviderRouteCredentialMode::Keyless => "Endpoint",
        ProviderRouteCredentialMode::Subscription => "Subscription",
    };
    (title, mode)
}

pub(super) fn render_saved_route_row(
    index: usize,
    route: &ProviderRouteSummary,
    focus: Option<&FocusHandle>,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let row_id = format!("settings-provider-route-{index}");
    let (title, mode) = saved_route_names(route);
    let default = if route.is_default { " · Default" } else { "" };
    let label = format!(
        "Manage {} models; {mode}{default}; {}",
        route.display_name,
        crate::model_display::name(&route.model_id),
    );
    let route_id = route.route_id.clone();
    let mut open = HullRow::new(format!("{row_id}-models")).accessibility_label(label);
    open = match focus {
        Some(focus) => open.track_focus(focus),
        None => open.focusable(),
    };
    settings_row_box(open)
        .child(provider_tile(route.provider_name, cx))
        .child(settings_row_text(
            div().min_w_0().truncate().child(title.to_owned()),
            Some(format!("{mode}{default}")),
            cx,
        ))
        .child(Icon::new(IconName::ChevronRight).size(px(crate::theme::ICON_SIZE_SM)))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.open_provider_account(route_id.clone(), window, cx);
        }))
        .into_any_element()
}

fn render_profile_action(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    action_focus: &FocusHandle,
    cx: &mut Context<SettingsView>,
) -> Option<Button> {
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
        crate::components::ActionSize::Default,
    );
    Some(match action_kind {
        ProfileActionKind::Loading => button
            .label(loading_label)
            .accessibility_label(loading_accessible)
            .role(gpui::Role::Status)
            .disabled(true)
            .track_focus(action_focus),
        // Disconnect is on the account's own page, below its models.
        ProfileActionKind::SignOut => return None,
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
    })
}

/// Disconnect, for a saved session only, out of the way at the foot of the account's page.
fn render_disconnect(
    index: usize,
    row: &ProviderProfileRow,
    cx: &mut Context<SettingsView>,
) -> Option<gpui::AnyElement> {
    let kind = profile_action_kind(
        row.status,
        row.busy,
        row.feedback.as_ref(),
        row.feedback_dismissed,
    );
    if kind != ProfileActionKind::SignOut {
        return None;
    }
    let provider = provider_label(row.option.provider);
    let restore_focus = row.action_focus.clone();
    let button = crate::components::action_button(
        format!("settings-provider-profile-{index}-action"),
        crate::components::ActionVariant::Default,
        crate::components::ActionSize::Default,
    )
    .label("Disconnect")
    .accessibility_label(format!("Disconnect {provider}"))
    .tooltip("Removes saved credentials for this provider from this Mac")
    .on_click(cx.listener(move |this, _, window, cx| {
        this.provider_profiles.model_page = None;
        window.focus(&restore_focus, cx);
        let parent_focus = this.focus.clone();
        let context = provider_action_context(this, restore_focus.clone(), parent_focus);
        this.provider_profiles
            .start_action(index, ProfileAction::SignOut, context, cx);
    }));
    Some(h_flex().child(button).into_any_element())
}

fn has_saved_session(status: ProfileStatus) -> bool {
    matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. })
    )
}

fn render_profile_status_line(row: &ProviderProfileRow, cx: &gpui::App) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    if matches!(row.status, ProfileStatus::Checking) && !row.busy {
        return div()
            .h(px(META_SIZE))
            .w(px(112.0))
            .bg(theme.hover)
            .into_any_element();
    }

    let status_label = if row.busy {
        if has_saved_session(row.status) {
            "Updating…".to_owned()
        } else {
            "Waiting for browser…".to_owned()
        }
    } else {
        status_presentation(row.status)
    };
    let wrong = !row.busy
        && !matches!(
            row.status,
            ProfileStatus::Checking
                | ProfileStatus::Verifying
                | ProfileStatus::Observed(
                    OAuthCredentialObservationState::NoSavedSession
                        | OAuthCredentialObservationState::SavedSession { .. }
                )
        );
    let label = div()
        .min_w_0()
        .flex_1()
        .whitespace_normal()
        .when(wrong, |label| label.text_color(theme.status_error))
        .child(status_label);
    let mut line = div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(spacing::XS));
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
    if busy || matches!(status, ProfileStatus::Checking | ProfileStatus::Verifying) {
        ProfileActionKind::Loading
    } else if matches!(
        status,
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. })
    ) {
        ProfileActionKind::SignOut
    } else if matches!(
        status,
        ProfileStatus::Unavailable
            | ProfileStatus::AccessUnchecked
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

/// Connected means the provider accepted the saved session on the model list request. The
/// adapters renew access tokens on use, so token expiry is not something the user acts on.
pub(super) fn status_presentation(status: ProfileStatus) -> String {
    match status {
        ProfileStatus::Checking => "Checking saved credentials…",
        ProfileStatus::Verifying => "Checking…",
        ProfileStatus::AccessUnchecked => "Couldn't check access. Retry.",
        ProfileStatus::SignInRequired => "Access was refused. Sign in again.",
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            "Not connected."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. }) => {
            "Connected"
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }) => "Couldn't read the saved connection. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::InvalidRouteMetadata,
        }) => "Provider settings are invalid. Check this provider's settings.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::LocalMetadataUnavailable,
        }) => "Couldn't read this connection. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::ProviderLookupUnavailable,
        }) => "Couldn't check this connection. Retry.",
        ProfileStatus::Unavailable => "Couldn't check connection status. Retry.",
    }
    .to_owned()
}

/// Saved keys and endpoints, without those that only reuse another connection's credentials.
fn saved_routes<'a>(
    profiles: &ProviderProfiles,
    routes: &'a [ProviderRouteSummary],
) -> impl Iterator<Item = &'a ProviderRouteSummary> {
    let settings = profiles
        .data
        .as_ref()
        .and_then(|data| data.current_route_settings().ok());
    routes
        .iter()
        .filter(|route| route.credential_mode != ProviderRouteCredentialMode::Subscription)
        .filter(move |route| {
            settings.as_ref().is_none_or(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .find(|summary| summary.id == route.route_id)
                    .is_none_or(|summary| summary.credential_route.is_none())
            })
        })
}

/// The rows of "Connected".
pub(super) fn render_connection_list(
    profiles: &ProviderProfiles,
    routes: &[ProviderRouteSummary],
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    let mut rows = [AuthProvider::OpenAi, AuthProvider::Anthropic]
        .into_iter()
        .flat_map(|provider| {
            profiles
                .rows
                .iter()
                .enumerate()
                .filter(move |(_, row)| row.option.provider == provider)
        })
        .map(|(index, row)| {
            let is_default = routes
                .iter()
                .any(|route| route.route_id == row.option.route_id && route.is_default);
            let header = render_profile_row(index, row, is_default, cx);
            provider_row_reveal(&row.option.route_id, header, &profiles.scroll, window, cx)
        })
        .collect::<Vec<_>>();
    rows.extend(
        saved_routes(profiles, routes)
            .enumerate()
            .map(|(index, route)| {
                let focus = profiles.route_focus.get(&route.route_id);
                let header = render_saved_route_row(index, route, focus, cx);
                provider_row_reveal(&route.route_id, header, &profiles.scroll, window, cx)
            }),
    );
    rows
}

/// One account's own page: its models, then Disconnect. None when the account has gone.
pub(super) fn render_account_page(
    profiles: &ProviderProfiles,
    routes: &[ProviderRouteSummary],
    cx: &mut Context<SettingsView>,
) -> Option<gpui::AnyElement> {
    let account = profiles.model_page.as_ref()?;
    let models = profiles.model_drafts.get(account)?;
    let (title, mode, status, disconnect) = if let Some((index, row)) = profiles
        .rows
        .iter()
        .enumerate()
        .find(|(_, row)| &row.option.route_id == account)
    {
        let status = (row.busy || !has_saved_session(row.status)).then(|| {
            let row_id = format!("settings-provider-profile-{index}");
            let line = h_flex()
                .w_full()
                .gap(px(spacing::XS))
                .child(render_profile_status_line(row, cx))
                .children(render_profile_action(
                    index,
                    &row_id,
                    row,
                    &row.action_focus,
                    cx,
                ));
            div()
                .w_full()
                .child(line)
                .when(waits_for_code(row), |column| {
                    column.child(render_code_paste(index, &row_id, row, cx))
                })
        });
        (
            provider_label(row.option.provider).to_owned(),
            "Subscription",
            status,
            render_disconnect(index, row, cx),
        )
    } else {
        let route = saved_routes(profiles, routes).find(|route| &route.route_id == account)?;
        let (title, mode) = saved_route_names(route);
        (title.to_owned(), mode, None, None)
    };
    let back = back_button("provider-account-back", "Providers")
        .when_some(profiles.back_focus.as_ref(), |button, focus| {
            button.track_focus(focus)
        })
        .on_click(cx.listener(|view, _, window, cx| view.close_provider_account(window, cx)));
    let list = models.render(&profiles.scroll, settings_group(cx), cx);
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(spacing::LG))
            .child(back)
            .child(crate::components::settings_page(title, mode, None, cx).children(status))
            .child(list)
            .children(disconnect)
            .into_any_element(),
    )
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
