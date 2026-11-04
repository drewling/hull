use std::collections::HashMap;

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::spinner::Spinner;
use gpui_component::{Disableable, Sizable, h_flex, tooltip::Tooltip};

use super::ShortcutsView;
use crate::{
    components::settings_section_heading,
    shell::runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, LABEL_SIZE, META_SIZE, SHORTCUT_ROW_HEIGHT, Theme, spacing},
};
use hull_runtime::{
    ProviderConnectionOption, ProviderReconnectOutcome,
    auth::{
        AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
        OAuthCredentialObservationState, OAuthProfileCredentialObservation,
    },
};

#[derive(Default)]
pub(super) struct ProviderProfiles {
    data: Option<RuntimeHostData>,
    rows: Vec<ProviderProfileRow>,
    active_actions: HashMap<String, u64>,
    next_action_id: u64,
    load_error: bool,
    generation: u64,
}

struct ProviderProfileRow {
    option: ProviderConnectionOption,
    label: Option<String>,
    status: ProfileStatus,
    action_focus: FocusHandle,
    busy: bool,
    feedback: Option<ProfileFeedback>,
    observation_revision: u64,
}

#[derive(Clone, Copy)]
struct ProfileFeedback {
    message: &'static str,
    is_error: bool,
    retry_sign_in: bool,
}

#[derive(Clone, Copy)]
enum ProfileStatus {
    Checking,
    Observed(OAuthCredentialObservationState),
    Unavailable,
}

#[derive(Clone, Copy)]
enum ProfileAction {
    SignIn,
    SignOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProfileActionKind {
    Loading,
    SignOut,
    RetryStatus,
    TryAgain,
    SignIn,
    Disabled,
}

impl ProviderProfiles {
    pub(super) fn set_data(
        &mut self,
        data: Option<RuntimeHostData>,
        cx: &mut Context<ShortcutsView>,
    ) {
        self.data.clone_from(&data);
        self.generation = self.generation.wrapping_add(1);
        self.load_error = false;
        let Some(data) = data else {
            self.rows.clear();
            cx.notify();
            return;
        };

        let Ok(options) = data.provider_connection_options() else {
            self.rows.clear();
            self.load_error = true;
            cx.notify();
            return;
        };

        let generation = self.generation;
        let previous_rows = std::mem::take(&mut self.rows);
        let mut totals = HashMap::<&'static str, usize>::new();
        for option in &options {
            *totals.entry(option.provider_name).or_default() += 1;
        }
        let mut seen = HashMap::<&'static str, usize>::new();
        for option in options {
            let count = seen.entry(option.provider_name).or_default();
            *count += 1;
            let ordinal = *count;
            let multiple = totals
                .get(option.provider_name)
                .copied()
                .unwrap_or_default()
                > 1;
            let label = multiple.then(|| {
                if option.selected {
                    "Default route".to_owned()
                } else {
                    format!("Route {ordinal}")
                }
            });
            let previous = previous_rows
                .iter()
                .find(|row| row.option.route_id == option.route_id);
            let busy = self.action_is_busy(option.route_id.as_str());
            self.rows.push(ProviderProfileRow {
                option,
                label,
                status: ProfileStatus::Checking,
                action_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.action_focus.clone(),
                ),
                busy,
                feedback: None,
                observation_revision: 0,
            });
        }

        for index in 0..self.rows.len() {
            self.observe_row(index, generation, cx);
        }
        cx.notify();
    }

    fn action_is_busy(&self, route_id: &str) -> bool {
        self.active_actions.contains_key(route_id)
    }

    fn begin_action(&mut self, route_id: &str) -> Option<u64> {
        if self.action_is_busy(route_id) {
            return None;
        }
        self.next_action_id = self.next_action_id.wrapping_add(1).max(1);
        let action_id = self.next_action_id;
        self.active_actions.insert(route_id.to_owned(), action_id);
        Some(action_id)
    }

    fn finish_action(&mut self, route_id: &str, action_id: u64) -> bool {
        if self.active_actions.get(route_id) != Some(&action_id) {
            return false;
        }
        self.active_actions.remove(route_id);
        true
    }

    fn render_runtime_unavailable(
        theme: &Theme,
        runtime_starting: bool,
        cx: &mut Context<ShortcutsView>,
    ) -> impl gpui::IntoElement {
        h_flex()
            .items_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .flex_1()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child(if runtime_starting {
                        "Connecting to Runtime…"
                    } else {
                        "Runtime is not connected."
                    }),
            )
            .child(
                Button::new("settings-provider-runtime-retry")
                    .label(if runtime_starting {
                        "Connecting…"
                    } else {
                        "Retry Runtime"
                    })
                    .small()
                    .outline()
                    .disabled(runtime_starting)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_runtime(cx))),
            )
    }

    pub(super) fn render(
        &self,
        theme: &Theme,
        runtime_starting: bool,
        cx: &mut Context<ShortcutsView>,
    ) -> impl gpui::IntoElement {
        let mut section = div()
            .w_full()
            .pt(px(spacing::MD))
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(settings_section_heading("Providers", None, theme))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Sign in to use your subscription."),
            );

        if self.data.is_none() {
            section = section.child(Self::render_runtime_unavailable(
                theme,
                runtime_starting,
                cx,
            ));
        } else if self.load_error {
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.status_error)
                            .child("Provider profiles could not be loaded."),
                    )
                    .child(
                        Button::new("settings-provider-profiles-retry-load")
                            .label("Retry")
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let data = this.provider_profiles.data.clone();
                                this.provider_profiles.set_data(data, cx);
                            })),
                    ),
            );
        } else if self.rows.is_empty() {
            section = section.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("No supported OAuth provider profiles are configured."),
            );
        } else {
            let mut groups = Vec::new();
            for provider in [AuthProvider::OpenAi, AuthProvider::Anthropic] {
                let rows = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row.option.provider == provider)
                    .map(|(index, row)| render_profile_row(index, row, theme, cx))
                    .collect::<Vec<_>>();
                if !rows.is_empty() {
                    groups.push(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(spacing::XS))
                            .child(
                                div()
                                    .pt(px(spacing::SM))
                                    .text_size(px(LABEL_SIZE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(provider_label(provider)),
                            )
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            section = section.children(groups);
        }
        section
    }

    fn observe_row(&mut self, index: usize, generation: u64, cx: &mut Context<ShortcutsView>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        row.status = ProfileStatus::Checking;
        row.observation_revision = row.observation_revision.wrapping_add(1);
        let revision = row.observation_revision;
        let option = row.option.clone();
        cx.spawn(async move |this, cx| {
            let result = data
                .observe_provider_profile_credentials(option.clone())
                .await;
            let _ = this.update(cx, |view, cx| {
                view.provider_profiles.apply_observation(
                    generation,
                    revision,
                    &option.route_id,
                    result,
                    cx,
                );
            });
        })
        .detach();
    }

    fn observe_row_from_action(&mut self, index: usize, cx: &mut Context<ShortcutsView>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.feedback = None;
        }
        self.observe_row(index, self.generation, cx);
        cx.notify();
    }

    fn apply_observation(
        &mut self,
        generation: u64,
        revision: u64,
        route_id: &hull_runtime::RouteId,
        result: Result<OAuthProfileCredentialObservation, hull_runtime::ProviderConnectionError>,
        cx: &mut Context<ShortcutsView>,
    ) {
        if self.generation != generation {
            return;
        }
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.option.route_id.as_str() == route_id.as_str())
        else {
            return;
        };
        if row.observation_revision != revision {
            return;
        }
        row.status = match result {
            Ok(observation) => ProfileStatus::Observed(observation.state),
            Err(_) => ProfileStatus::Unavailable,
        };
        cx.notify();
    }

    fn start_action(
        &mut self,
        index: usize,
        action: ProfileAction,
        restore_focus: FocusHandle,
        parent_focus: FocusHandle,
        window_handle: gpui::AnyWindowHandle,
        cx: &mut Context<ShortcutsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if row.busy {
            return;
        }
        let route_id = row.option.route_id.clone();
        let action_focus = row.action_focus.clone();
        let Some(action_id) = self.begin_action(route_id.as_str()) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            self.finish_action(route_id.as_str(), action_id);
            return;
        };
        row.busy = true;
        row.feedback = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = match action {
                ProfileAction::SignIn => data
                    .reconnect_provider(route_id.clone())
                    .await
                    .map(|outcome| reconnect_message(&outcome))
                    .map_err(|_| "Sign in failed. Check provider setup."),
                ProfileAction::SignOut => data
                    .logout_provider(route_id.clone())
                    .await
                    .map(|()| "Signed out of this profile. Route selection was left unchanged.")
                    .map_err(
                        |_| "Could not confirm sign-out. Check the profile status before retrying.",
                    ),
            };
            let is_error = outcome.is_err();
            let message = outcome.unwrap_or_else(|message| message);
            let updated = this.update(cx, |view, cx| {
                let profiles = &mut view.provider_profiles;
                if !profiles.finish_action(route_id.as_str(), action_id) {
                    return false;
                }
                let Some(index) = profiles
                    .rows
                    .iter()
                    .position(|row| row.option.route_id.as_str() == route_id.as_str())
                else {
                    return false;
                };
                let row = &mut profiles.rows[index];
                row.busy = false;
                row.feedback = Some(ProfileFeedback {
                    message,
                    is_error,
                    retry_sign_in: is_error && matches!(action, ProfileAction::SignIn),
                });
                let generation = profiles.generation;
                profiles.observe_row(index, generation, cx);
                cx.notify();
                true
            });
            if updated.unwrap_or(false) {
                let focus = if is_error {
                    &restore_focus
                } else {
                    &action_focus
                };
                let _ = window_handle.update(cx, |_, window, cx| {
                    if parent_focus.contains_focused(window, cx) {
                        window.focus(focus, cx);
                    }
                });
            }
        })
        .detach();
    }
}

fn render_profile_row(
    index: usize,
    row: &ProviderProfileRow,
    theme: &Theme,
    cx: &mut Context<ShortcutsView>,
) -> gpui::AnyElement {
    let row_id = format!("settings-provider-profile-{index}");
    let action_focus = row.action_focus.clone();
    let is_saved = has_saved_session(row.status);
    let status_line = render_profile_status_line(&row_id, row, is_saved, theme);
    let action = render_profile_action(index, &row_id, row, &action_focus, cx);

    let content = div()
        .w_full()
        .min_h(px(SHORTCUT_ROW_HEIGHT))
        .px(px(spacing::SM))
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
                .children(row.label.clone().map(|label| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label)
                }))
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
        .child(action);

    theme.list_row(content.id(row_id), false).into_any_element()
}

fn render_profile_action(
    index: usize,
    row_id: &str,
    row: &ProviderProfileRow,
    action_focus: &FocusHandle,
    cx: &mut Context<ShortcutsView>,
) -> Button {
    let action_kind = profile_action_kind(row.status, row.busy, row.feedback);
    let is_saved = has_saved_session(row.status);
    match action_kind {
        ProfileActionKind::Loading => Button::new(format!("{row_id}-action"))
            .label(if row.busy {
                if is_saved {
                    "Signing out…"
                } else {
                    "Waiting…"
                }
            } else {
                "Checking…"
            })
            .small()
            .outline()
            .disabled(true)
            .track_focus(action_focus),
        ProfileActionKind::SignOut => {
            let restore_focus = action_focus.clone();
            Button::new(format!("{row_id}-action"))
                .label("Sign out")
                .small()
                .outline()
                .tooltip("Removes saved credentials for this route from this Mac")
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let parent_focus = this.focus.clone();
                    let window_handle = this.window_handle;
                    this.provider_profiles.start_action(
                        index,
                        ProfileAction::SignOut,
                        restore_focus.clone(),
                        parent_focus,
                        window_handle,
                        cx,
                    );
                }))
        }
        ProfileActionKind::RetryStatus => Button::new(format!("{row_id}-action"))
            .label("Retry")
            .small()
            .outline()
            .track_focus(action_focus)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.provider_profiles.observe_row_from_action(index, cx);
            })),
        kind @ (ProfileActionKind::TryAgain | ProfileActionKind::SignIn) => {
            let restore_focus = action_focus.clone();
            Button::new(format!("{row_id}-action"))
                .label(if kind == ProfileActionKind::TryAgain {
                    "Try again"
                } else {
                    "Sign in"
                })
                .small()
                .outline()
                .track_focus(action_focus)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let parent_focus = this.focus.clone();
                    let window_handle = this.window_handle;
                    this.provider_profiles.start_action(
                        index,
                        ProfileAction::SignIn,
                        restore_focus.clone(),
                        parent_focus,
                        window_handle,
                        cx,
                    );
                }))
        }
        ProfileActionKind::Disabled => Button::new(format!("{row_id}-action"))
            .label("Sign in")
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
    row_id: &str,
    row: &ProviderProfileRow,
    is_saved: bool,
    theme: &Theme,
) -> gpui::AnyElement {
    if matches!(row.status, ProfileStatus::Checking) && !row.busy {
        return div()
            .h(px(META_SIZE))
            .w(px(112.0))
            .bg(theme.hover)
            .into_any_element();
    }

    let now = chrono::Utc::now().timestamp();
    let (status_label, status_tip) = status_presentation(row.status, now);
    let status_label = if row.busy {
        if is_saved {
            "Signing out…".to_owned()
        } else {
            "Waiting for browser…".to_owned()
        }
    } else {
        status_label
    };
    let label = div()
        .id(format!("{row_id}-status"))
        .min_w_0()
        .flex_1()
        .whitespace_normal()
        .text_size(px(META_SIZE))
        .text_color(if is_saved && !row.busy {
            theme.text
        } else {
            theme.text_muted
        })
        .child(status_label);
    let label = if let Some(tooltip) = status_tip {
        label
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .into_any_element()
    } else {
        label.into_any_element()
    };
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
        line = line.child(Spinner::new().small().color(theme.status_waiting.into()));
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

fn provider_label(provider: AuthProvider) -> &'static str {
    match provider {
        AuthProvider::OpenAi => "OpenAI / ChatGPT",
        AuthProvider::Anthropic => "Anthropic",
    }
}

fn reconnect_message(outcome: &ProviderReconnectOutcome) -> &'static str {
    match outcome {
        ProviderReconnectOutcome::SignInCompleted { .. } => {
            "Sign-in completed. Provider access is not verified until a request succeeds."
        }
        ProviderReconnectOutcome::SignInCompletedButCredentialMetadataChanged { .. }
        | ProviderReconnectOutcome::SignInCompletedButSettingsChanged { .. } => {
            "Sign-in completed, but provider settings changed. Checking the profile again."
        }
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. } => {
            "Sign-in completed, but Runtime routes could not refresh. Check the profile status again."
        }
    }
}

fn status_presentation(status: ProfileStatus, now_unix_seconds: i64) -> (String, Option<String>) {
    match status {
        ProfileStatus::Checking => ("Checking saved credentials…".to_owned(), None),
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            ("No saved sign-in.".to_owned(), None)
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
            access_token_expires_at_unix_seconds,
            access_token_expired,
        }) => {
            let now = u64::try_from(now_unix_seconds).unwrap_or_default();
            if access_token_expired || access_token_expires_at_unix_seconds <= now {
                return ("Signed in · renews automatically".to_owned(), None);
            }
            let seconds_until_expiry = access_token_expires_at_unix_seconds - now;
            let relative = if seconds_until_expiry < 60 {
                "<1m".to_owned()
            } else {
                crate::format::relative_age(i64::try_from(seconds_until_expiry).unwrap_or(i64::MAX))
            };
            let tooltip = i64::try_from(access_token_expires_at_unix_seconds)
                .ok()
                .and_then(|timestamp| chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0))
                .map(|expiry| {
                    format!(
                        "Access token expires at {}.",
                        expiry
                            .with_timezone(&chrono::Local)
                            .format("%b %-d, %-I:%M %p")
                    )
                });
            (
                format!("Signed in · access token expires in {relative}"),
                tooltip,
            )
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        }) => (
            "Keychain access was denied. Allow Hull in Keychain Access, then Retry.".to_owned(),
            None,
        ),
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }) => (
            "Keychain couldn't read the saved sign-in. Retry.".to_owned(),
            None,
        ),
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::InvalidRouteMetadata,
        }) => (
            "Provider route details are invalid. Check this route's settings.".to_owned(),
            None,
        ),
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::LocalMetadataUnavailable,
        }) => (
            "Local sign-in details are unavailable. Retry.".to_owned(),
            None,
        ),
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::ProviderLookupUnavailable,
        }) => (
            "Provider sign-in could not be inspected. Retry.".to_owned(),
            None,
        ),
        ProfileStatus::Unavailable => ("Couldn't check sign-in status. Retry.".to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_status_explains_keychain_denial_and_keeps_retry_action() {
        let denied = ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        });

        assert_eq!(
            status_presentation(denied, 0).0,
            "Keychain access was denied. Allow Hull in Keychain Access, then Retry."
        );
        assert_eq!(
            profile_action_kind(denied, false, None),
            ProfileActionKind::RetryStatus
        );

        let signed_out = ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession);
        assert_eq!(status_presentation(signed_out, 0).0, "No saved sign-in.");
        assert_eq!(
            profile_action_kind(signed_out, false, None),
            ProfileActionKind::SignIn
        );
    }

    #[test]
    fn expired_access_token_remains_signed_in_without_claiming_refresh_failure() {
        let status = ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
            access_token_expires_at_unix_seconds: 1_000,
            access_token_expired: true,
        });

        assert_eq!(
            status_presentation(status, 1_000).0,
            "Signed in · renews automatically"
        );
    }

    #[test]
    fn failed_sign_in_retries_without_replacing_status_retry() {
        let signed_out = ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession);
        let failed_sign_in = Some(ProfileFeedback {
            message: "Sign in failed. Check provider setup.",
            is_error: true,
            retry_sign_in: true,
        });

        assert_eq!(
            profile_action_kind(signed_out, false, failed_sign_in),
            ProfileActionKind::TryAgain
        );
        assert_eq!(
            profile_action_kind(signed_out, false, None),
            ProfileActionKind::SignIn
        );
        assert_eq!(
            profile_action_kind(ProfileStatus::Unavailable, false, failed_sign_in),
            ProfileActionKind::RetryStatus
        );
    }

    #[test]
    fn active_provider_action_stays_busy_when_settings_rows_rebuild() {
        let mut profiles = ProviderProfiles::default();
        let action_id = profiles
            .begin_action("route-a")
            .expect("action should start");

        profiles.rows.clear();

        assert!(profiles.action_is_busy("route-a"));
        assert!(profiles.finish_action("route-a", action_id));
        assert!(!profiles.action_is_busy("route-a"));
    }

    #[test]
    fn stale_provider_action_completion_cannot_finish_a_newer_action() {
        let mut profiles = ProviderProfiles::default();
        let stale_action = profiles
            .begin_action("route-a")
            .expect("action should start");
        assert!(profiles.finish_action("route-a", stale_action));
        let current_action = profiles
            .begin_action("route-a")
            .expect("new action should start");

        assert!(!profiles.finish_action("route-a", stale_action));
        assert!(profiles.action_is_busy("route-a"));
        assert!(profiles.finish_action("route-a", current_action));
    }
}
