use crate::theme::ActiveHullTheme as _;
use std::collections::HashMap;

use gpui::{Context, FocusHandle, ParentElement, Styled, Task, div, px};
use gpui_component::button::Button;
use gpui_component::{Disableable, Sizable, h_flex};

mod completion;
mod route_management;
mod rows;

use completion::{reconnect_completion, sign_in_error_completion};
use route_management::RouteManagement;
use rows::render_connection_list;

use super::SettingsView;
use crate::{
    components::settings_section,
    runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, spacing},
};
use hull_runtime::{
    ProviderConnectionOption,
    auth::{OAuthCredentialObservationState, OAuthProfileCredentialObservation},
};

#[derive(Default)]
pub(super) struct ProviderProfiles {
    data: Option<RuntimeHostData>,
    rows: Vec<ProviderProfileRow>,
    active_actions: HashMap<String, u64>,
    next_action_id: u64,
    load_error: bool,
    route_management: RouteManagement,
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
    observation_task: Option<Task<()>>,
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
    ImportClaudeCode,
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
        cx: &mut Context<SettingsView>,
    ) {
        self.data.clone_from(&data);
        self.load_error = false;
        let Some(data) = data else {
            self.route_management.set_data(None, cx);
            self.rows.clear();
            cx.notify();
            return;
        };

        let options = data.provider_connection_options();
        self.route_management.set_data(Some(data.clone()), cx);
        let Ok(options) = options else {
            self.rows.clear();
            self.load_error = true;
            cx.notify();
            return;
        };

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
                    "Default model".to_owned()
                } else {
                    format!("Model {ordinal}")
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
                observation_task: None,
            });
        }

        for index in 0..self.rows.len() {
            self.observe_row(index, cx);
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
        runtime_starting: bool,
        cx: &mut Context<SettingsView>,
    ) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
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
        runtime_starting: bool,
        cx: &mut Context<SettingsView>,
    ) -> impl gpui::IntoElement {
        let theme = cx.hull_theme();
        let add_provider = self.route_management.render_add_dialog(cx);
        let routes = self.route_management.routes().unwrap_or(&[]);
        let has_route = routes.iter().any(|route| {
            route.credential_mode != hull_runtime::ProviderRouteCredentialMode::Subscription
        });
        let mut content = div().w_full().flex().flex_col().gap(px(spacing::SM));

        if self.data.is_none() {
            content = content.child(Self::render_runtime_unavailable(runtime_starting, cx));
        } else {
            if self.load_error {
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(spacing::SM))
                        .child(
                            div()
                                .text_size(px(BODY_SIZE))
                                .text_color(theme.status_error)
                                .child("Subscription provider profiles could not be loaded."),
                        )
                        .child(
                            Button::new("settings-provider-profiles-retry-load")
                                .label("Retry")
                                .small()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let data = this.provider_profiles.data.clone();
                                    this.provider_profiles.set_data(data, cx);
                                })),
                        ),
                );
            }
            if !self.rows.is_empty() || has_route {
                content = content.child(render_connection_list(&self.rows, routes, cx));
            } else if self.route_management.is_loaded() {
                content = content.child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("No provider routes are configured yet. Add a provider or connect a subscription below."),
                );
            }
            content = content.child(self.route_management.render_status(cx));
        }
        settings_section(
            "Providers",
            "Connect providers and manage the models you use.",
            Some(add_provider),
            content,
            cx,
        )
    }

    fn observe_row(&mut self, index: usize, cx: &mut Context<SettingsView>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        drop(row.observation_task.take());
        row.status = ProfileStatus::Checking;
        row.observation_revision = row.observation_revision.wrapping_add(1);
        let revision = row.observation_revision;
        let option = row.option.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .observe_provider_profile_credentials(option.clone())
                .await;
            // The view or window may already be closed.
            this.update(cx, |view, cx| {
                view.provider_profiles
                    .apply_observation(revision, &option.route_id, result, cx);
            })
            .ok();
        });
        if let Some(row) = self.rows.get_mut(index) {
            row.observation_task = Some(task);
        }
    }

    fn observe_row_from_action(&mut self, index: usize, cx: &mut Context<SettingsView>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.feedback = None;
        }
        self.observe_row(index, cx);
        cx.notify();
    }

    fn apply_observation(
        &mut self,
        revision: u64,
        route_id: &hull_runtime::RouteId,
        result: Result<OAuthProfileCredentialObservation, hull_runtime::ProviderConnectionError>,
        cx: &mut Context<SettingsView>,
    ) {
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
        cx: &mut Context<SettingsView>,
    ) {
        let ProviderActionContext {
            restore_focus,
            parent_focus,
            window_handle,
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
                if observe_status {
                    profiles.observe_row(index, cx);
                }
                cx.notify();
                true
            });
            // Even an error or a removed row may follow a completed credential change.
            this.update(cx, |_, cx| cx.emit(super::SettingsEvent::ProviderChanged))
                .ok();
            if updated.unwrap_or(false) {
                let focus = if matches!(action, ProfileAction::RetryRoutes) {
                    &route_retry_focus
                } else {
                    &restore_focus
                };
                if return_to_context {
                    // The view or window may already be closed.
                    this.update(cx, |_, cx| cx.emit(super::SettingsEvent::ReturnToContext))
                        .ok();
                } else {
                    // The view or window may already be closed.
                    window_handle
                        .update(cx, |_, window, cx| {
                            if parent_focus.contains_focused(window, cx) {
                                window.focus(focus, cx);
                            }
                        })
                        .ok();
                }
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
        ProfileAction::SignIn | ProfileAction::ImportClaudeCode => match data
            .reconnect_provider(
                route_id.clone(),
                matches!(action, ProfileAction::ImportClaudeCode),
            )
            .await
        {
            Ok(outcome) => reconnect_completion(&outcome),
            Err(error) => sign_in_error_completion(&error),
        },
        ProfileAction::SignOut => ActionCompletion {
            feedback: Some(match data.logout_provider(route_id.clone()).await {
                Ok(()) => ProfileFeedback {
                    message: "Disconnected from this profile. Your model choice was left unchanged.",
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
                    message: "Provider models refreshed.",
                    is_error: false,
                    retry_sign_in: false,
                    retry_route_refresh: false,
                }),
                return_to_context: true,
                observe_status: true,
            },
            Err(_) => ActionCompletion {
                feedback: Some(ProfileFeedback {
                    message: "Hull could not refresh provider models. Try again.",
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

fn provider_action_context(
    view: &SettingsView,
    restore_focus: FocusHandle,
    parent_focus: FocusHandle,
) -> ProviderActionContext {
    ProviderActionContext {
        restore_focus,
        parent_focus,
        window_handle: view.window_handle,
    }
}
