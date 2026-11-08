use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Styled, div, px};
use gpui_component::button::Button;
use gpui_component::{Disableable, Sizable, h_flex};

use super::ShortcutsView;
use crate::{
    components::settings_section,
    shell::runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, LABEL_SIZE, META_SIZE, SHORTCUT_ROW_HEIGHT, Theme, spacing},
};
use hull_runtime::{
    ProviderConnectionError, ProviderConnectionOption, ProviderReconnectOutcome,
    auth::{
        AuthError, AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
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
    route_retry_focus: FocusHandle,
    busy: bool,
    feedback: Option<ProfileFeedback>,
    observation_revision: u64,
}

#[derive(Clone, Copy)]
struct ProfileFeedback {
    message: &'static str,
    is_error: bool,
    retry_sign_in: bool,
    retry_route_refresh: bool,
}

#[derive(Clone, Copy)]
struct ActionCompletion {
    feedback: Option<ProfileFeedback>,
    return_to_context: bool,
    observe_status: bool,
}

struct ProviderActionContext {
    restore_focus: FocusHandle,
    parent_focus: FocusHandle,
    window_handle: gpui::AnyWindowHandle,
    shell: gpui::WeakEntity<crate::shell::AppShell>,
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
    RetryRoutes,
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
                route_retry_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.route_retry_focus.clone(),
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
                        "Connecting to Hull…"
                    } else {
                        "Hull is not connected. Retry to reconnect."
                    }),
            )
            .child(
                Button::new("settings-provider-runtime-retry")
                    .label(if runtime_starting {
                        "Connecting…"
                    } else {
                        "Reconnect"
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
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));

        if self.data.is_none() {
            content = content.child(Self::render_runtime_unavailable(
                theme,
                runtime_starting,
                cx,
            ));
        } else if self.load_error {
            content = content.child(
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
            content = content.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("No provider sign-ins are set up. Add a provider route to Hull's config, then reopen Settings."),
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
                            .child(
                                div()
                                    .pt(px(spacing::SM))
                                    .text_size(px(LABEL_SIZE))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(provider_label(provider)),
                            )
                            .child(div().border_1().border_color(theme.border).children(rows))
                            .into_any_element(),
                    );
                }
            }
            content = content.children(groups);
        }
        settings_section(
            "Providers",
            "Sign in to use your subscription.",
            None,
            content,
            theme,
        )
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
        context: ProviderActionContext,
        cx: &mut Context<ShortcutsView>,
    ) {
        let ProviderActionContext {
            restore_focus,
            parent_focus,
            window_handle,
            shell,
        } = context;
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
        let route_retry_focus = row.route_retry_focus.clone();
        let Ok(settings_generation) = shell.update(cx, |shell, _| shell.destination_generation())
        else {
            return;
        };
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
            let outcome = complete_profile_action(&data, &route_id, action).await;
            let return_to_context = outcome.return_to_context;
            let observe_status = outcome.observe_status;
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
                row.feedback = outcome.feedback;
                let generation = profiles.generation;
                if observe_status {
                    profiles.observe_row(index, generation, cx);
                }
                cx.notify();
                true
            });
            if updated.unwrap_or(false) {
                let focus = if matches!(action, ProfileAction::RetryRoutes) {
                    &route_retry_focus
                } else {
                    &restore_focus
                };
                let _ = window_handle.update(cx, |_, window, cx| {
                    let did_return = return_to_context
                        && shell
                            .update(cx, |shell, cx| {
                                shell.return_from_settings_if_current(
                                    settings_generation,
                                    window,
                                    cx,
                                )
                            })
                            .unwrap_or(false);
                    if !did_return && parent_focus.contains_focused(window, cx) {
                        window.focus(focus, cx);
                    }
                });
            }
        })
        .detach();
    }
}

async fn complete_profile_action(
    data: &RuntimeHostData,
    route_id: &hull_runtime::RouteId,
    action: ProfileAction,
) -> ActionCompletion {
    match action {
        ProfileAction::SignIn => match data.reconnect_provider(route_id.clone()).await {
            Ok(outcome) => reconnect_completion(&outcome),
            Err(error) => sign_in_error_completion(&error),
        },
        ProfileAction::SignOut => ActionCompletion {
            feedback: Some(match data.logout_provider(route_id.clone()).await {
                Ok(()) => ProfileFeedback {
                    message: "Signed out of this profile. Route selection was left unchanged.",
                    is_error: false,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                },
                Err(_) => ProfileFeedback {
                    message: "Could not confirm sign-out. Check the profile status before retrying.",
                    is_error: true,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                },
            }),
            return_to_context: false,
            observe_status: true,
        },
        ProfileAction::RetryRoutes => match data.retry_provider_routes(route_id.clone()).await {
            Ok(_) => ActionCompletion {
                feedback: Some(ProfileFeedback {
                    message: "Provider routes refreshed.",
                    is_error: false,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                }),
                return_to_context: true,
                observe_status: true,
            },
            Err(_) => ActionCompletion {
                feedback: Some(ProfileFeedback {
                    message: "Hull could not refresh provider routes. Try again.",
                    is_error: true,
                    retry_sign_in: false,
                    retry_route_refresh: true,
                }),
                return_to_context: false,
                observe_status: true,
            },
        },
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
    let route_retry_focus = row.route_retry_focus.clone();
    let is_saved = has_saved_session(row.status);
    let status_line = render_profile_status_line(row, is_saved, theme);
    let action = render_profile_action(index, &row_id, row, &action_focus, cx);
    let actions = h_flex()
        .items_center()
        .gap(px(spacing::XS))
        .child(action)
        .when_some(
            row.feedback
                .filter(|feedback| offers_route_refresh_retry(Some(*feedback)) && !row.busy)
                .map(|_| render_route_retry_action(index, &row_id, &route_retry_focus, cx)),
            gpui::ParentElement::child,
        );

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
        .child(actions);

    theme.list_row(content.id(row_id), false).into_any_element()
}

fn render_route_retry_action(
    index: usize,
    row_id: &str,
    focus: &FocusHandle,
    cx: &mut Context<ShortcutsView>,
) -> Button {
    let restore_focus = focus.clone();
    Button::new(format!("{row_id}-retry-routes"))
        .label("Retry routes")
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
                    "Updating…"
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
                    let context =
                        provider_action_context(this, restore_focus.clone(), parent_focus);
                    this.provider_profiles
                        .start_action(index, ProfileAction::SignOut, context, cx);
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
                    let context =
                        provider_action_context(this, restore_focus.clone(), parent_focus);
                    this.provider_profiles
                        .start_action(index, ProfileAction::SignIn, context, cx);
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

fn provider_action_context(
    view: &ShortcutsView,
    restore_focus: FocusHandle,
    parent_focus: FocusHandle,
) -> ProviderActionContext {
    ProviderActionContext {
        restore_focus,
        parent_focus,
        window_handle: view.window_handle,
        shell: view.shell.clone(),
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
    theme: &Theme,
) -> gpui::AnyElement {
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
        .text_size(px(META_SIZE))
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
            crate::theme::HULL_SPINNER_INLINE_SIZE,
            theme,
            false,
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
            "Sign-in is saved, but Hull could not refresh provider routes. Retry routes."
        }
    }
}

fn sign_in_error_completion(error: &ProviderConnectionError) -> ActionCompletion {
    if error.is_user_cancelled() {
        ActionCompletion {
            feedback: None,
            return_to_context: false,
            observe_status: false,
        }
    } else {
        let message = match error {
            ProviderConnectionError::Authentication(
                AuthError::Browser | AuthError::BrowserWorker(_),
            ) => "Hull couldn't open the system browser. Try again.",
            ProviderConnectionError::Authentication(AuthError::Provider) => {
                "Provider sign-in couldn't be completed. Check your provider account and try again."
            }
            ProviderConnectionError::Authentication(
                AuthError::InvalidMetadata
                | AuthError::InvalidMetadataJson(_)
                | AuthError::SerializeMetadata(_),
            ) => "Provider sign-in metadata is invalid. Review provider settings and try again.",
            ProviderConnectionError::Authentication(
                AuthError::MetadataIo
                | AuthError::MetadataIoCause(_)
                | AuthError::MetadataWorker(_),
            ) => "Hull couldn't update provider sign-in metadata. Try again.",
            ProviderConnectionError::Authentication(AuthError::CredentialChanged) => {
                "Provider settings changed during sign-in. Review the selected route and try again."
            }
            ProviderConnectionError::Authentication(AuthError::ProfileNotConfigured)
            | ProviderConnectionError::ProfileUnavailable => {
                "The selected provider profile is no longer configured. Refresh provider settings and try again."
            }
            ProviderConnectionError::Configuration(_) => {
                "Provider settings are invalid or unavailable. Review the configuration and try again."
            }
            ProviderConnectionError::SafeUpdateUnavailable => {
                "Provider route settings could not be updated safely. Refresh and try again."
            }
            ProviderConnectionError::RuntimeUnavailable => {
                "Hull is unavailable. Reopen the project and try again."
            }
            ProviderConnectionError::Authentication(_) => {
                "Provider sign-in could not be completed. Review the provider settings and try again."
            }
        };
        ActionCompletion {
            feedback: Some(ProfileFeedback {
                message,
                is_error: true,
                retry_sign_in: true,
                retry_route_refresh: false,
            }),
            return_to_context: false,
            observe_status: true,
        }
    }
}

fn reconnect_completion(outcome: &ProviderReconnectOutcome) -> ActionCompletion {
    let refresh_failed = matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompletedButRefreshFailed { .. }
    );
    let settings_changed = matches!(
        outcome,
        ProviderReconnectOutcome::SignInCompletedButCredentialMetadataChanged { .. }
            | ProviderReconnectOutcome::SignInCompletedButSettingsChanged { .. }
    );
    ActionCompletion {
        feedback: Some(ProfileFeedback {
            message: reconnect_message(outcome),
            is_error: refresh_failed || settings_changed,
            retry_sign_in: false,
            retry_route_refresh: refresh_failed,
        }),
        return_to_context: matches!(outcome, ProviderReconnectOutcome::SignInCompleted { .. }),
        observe_status: true,
    }
}

fn offers_route_refresh_retry(feedback: Option<ProfileFeedback>) -> bool {
    feedback.is_some_and(|feedback| feedback.retry_route_refresh)
}

/// A saved session reads as signed in. The provider adapters renew access tokens on use,
/// so their expiry is not something the user acts on.
fn status_presentation(status: ProfileStatus) -> String {
    match status {
        ProfileStatus::Checking => "Checking saved credentials…",
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            "No saved sign-in."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. }) => {
            "Signed in. Access is checked when a request runs."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        }) => "Keychain access was denied. Allow Hull in Keychain Access, then Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }) => "Keychain couldn't read the saved sign-in. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::InvalidRouteMetadata,
        }) => "Provider route details are invalid. Check this route's settings.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::LocalMetadataUnavailable,
        }) => "Local sign-in details are unavailable. Retry.",
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable {
            reason: CredentialUninspectable::ProviderLookupUnavailable,
        }) => "Provider sign-in could not be inspected. Retry.",
        ProfileStatus::Unavailable => "Couldn't check sign-in status. Retry.",
    }
    .to_owned()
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
            status_presentation(denied),
            "Keychain access was denied. Allow Hull in Keychain Access, then Retry."
        );
        assert_eq!(
            profile_action_kind(denied, false, None),
            ProfileActionKind::RetryStatus
        );

        let signed_out = ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession);
        assert_eq!(status_presentation(signed_out), "No saved sign-in.");
        assert_eq!(
            profile_action_kind(signed_out, false, None),
            ProfileActionKind::SignIn
        );
    }

    #[test]
    fn saved_session_reads_signed_in_whatever_the_access_token_expiry() {
        for access_token_expired in [false, true] {
            let status = ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
                access_token_expires_at_unix_seconds: 1_000,
                access_token_expired,
            });
            assert_eq!(
                status_presentation(status),
                "Signed in. Access is checked when a request runs."
            );
        }
    }

    #[test]
    fn failed_sign_in_retries_without_replacing_status_retry() {
        let signed_out = ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession);
        let failed_sign_in = Some(ProfileFeedback {
            message: "Sign in failed. Try again.",
            is_error: true,
            retry_sign_in: true,
            retry_route_refresh: false,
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
    fn saved_sign_in_with_failed_route_refresh_offers_routes_only() {
        let saved = ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
            access_token_expires_at_unix_seconds: 1_000,
            access_token_expired: false,
        });
        let feedback = ProfileFeedback {
            message: "Sign-in is saved, but Hull could not refresh provider routes. Retry routes.",
            is_error: true,
            retry_sign_in: false,
            retry_route_refresh: true,
        };

        assert!(offers_route_refresh_retry(Some(feedback)));
        assert!(!feedback.retry_sign_in);
        assert_eq!(
            profile_action_kind(saved, false, Some(feedback)),
            ProfileActionKind::SignOut
        );
    }

    #[test]
    fn successful_reconnect_returns_to_origin_without_error_feedback() {
        let completion = reconnect_completion(&ProviderReconnectOutcome::SignInCompleted {
            route_id: hull_runtime::RouteId::from("route-a"),
        });

        assert!(completion.return_to_context);
        assert!(completion.observe_status);
        assert!(
            completion
                .feedback
                .is_some_and(|feedback| !feedback.is_error)
        );
    }

    #[test]
    fn saved_reconnect_with_route_refresh_failure_keeps_settings_and_offers_route_retry() {
        let completion =
            reconnect_completion(&ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id: hull_runtime::RouteId::from("route-a"),
                reason: "route refresh failed",
            });

        assert!(!completion.return_to_context);
        assert!(completion.observe_status);
        assert!(completion.feedback.is_some_and(|feedback| {
            feedback.is_error && feedback.retry_route_refresh && !feedback.retry_sign_in
        }));
    }

    #[test]
    fn explicit_sign_in_cancellation_keeps_profile_state_untouched() {
        let error = ProviderConnectionError::Authentication(AuthError::SignInCancelled);
        let completion = sign_in_error_completion(&error);

        assert!(completion.feedback.is_none());
        assert!(!completion.observe_status);
        assert!(!completion.return_to_context);
    }

    #[test]
    fn browser_sign_in_failure_explains_the_problem_and_keeps_retry_available() {
        let error = ProviderConnectionError::Authentication(AuthError::Browser);
        let completion = sign_in_error_completion(&error);
        let feedback = completion.feedback.expect("failure should be visible");

        assert_eq!(
            feedback.message,
            "Hull couldn't open the system browser. Try again."
        );
        assert!(feedback.is_error);
        assert!(feedback.retry_sign_in);
        assert!(!feedback.retry_route_refresh);
        assert!(completion.observe_status);
    }

    #[test]
    fn provider_sign_in_failure_does_not_assume_a_keychain_problem() {
        let error = ProviderConnectionError::Authentication(AuthError::Provider);
        let completion = sign_in_error_completion(&error);
        let feedback = completion.feedback.expect("failure should be visible");

        assert_eq!(
            feedback.message,
            "Provider sign-in couldn't be completed. Check your provider account and try again."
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
