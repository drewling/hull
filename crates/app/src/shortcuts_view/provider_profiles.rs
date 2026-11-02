use std::collections::HashMap;

use gpui::{Context, FocusHandle, Focusable, InteractiveElement, ParentElement, Styled, div, px};
use gpui_component::button::{Button, ButtonVariants};

use super::ShortcutsView;
use crate::{
    shell::runtime_data::RuntimeHostData,
    theme::{BODY_SIZE, LABEL_SIZE, META_SIZE, Theme, spacing},
};
use hull_runtime::{
    ProviderConnectionOption, ProviderReconnectOutcome,
    auth::{OAuthCredentialObservationState, OAuthProfileCredentialObservation},
};

#[derive(Default)]
pub(super) struct ProviderProfiles {
    data: Option<RuntimeHostData>,
    rows: Vec<ProviderProfileRow>,
    load_error: bool,
    generation: u64,
}

struct ProviderProfileRow {
    option: ProviderConnectionOption,
    label: String,
    status: ProfileStatus,
    action_focus: FocusHandle,
    sign_out_focus: FocusHandle,
    retry_focus: FocusHandle,
    busy: bool,
    feedback: Option<(&'static str, bool)>,
    observation_revision: u64,
    last_observation: Option<OAuthCredentialObservationState>,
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

impl ProviderProfiles {
    pub(super) fn set_data(
        &mut self,
        data: Option<RuntimeHostData>,
        cx: &mut Context<ShortcutsView>,
    ) {
        self.data = data.clone();
        self.generation = self.generation.wrapping_add(1);
        self.load_error = false;
        let Some(data) = data else {
            self.rows.clear();
            cx.notify();
            return;
        };

        let options = match data.provider_connection_options() {
            Ok(options) => options,
            Err(_) => {
                self.rows.clear();
                self.load_error = true;
                cx.notify();
                return;
            }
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
            let label = if totals
                .get(option.provider_name)
                .copied()
                .unwrap_or_default()
                > 1
            {
                format!("{} profile {ordinal}", option.provider_name)
            } else {
                option.provider_name.to_owned()
            };
            let previous = previous_rows
                .iter()
                .find(|row| row.option.route_id == option.route_id);
            self.rows.push(ProviderProfileRow {
                option,
                label,
                status: ProfileStatus::Checking,
                action_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.action_focus.clone(),
                ),
                sign_out_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.sign_out_focus.clone(),
                ),
                retry_focus: previous.map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |row| row.retry_focus.clone(),
                ),
                busy: false,
                feedback: None,
                observation_revision: 0,
                last_observation: None,
            });
        }

        for index in 0..self.rows.len() {
            self.observe_row(index, generation, cx);
        }
        cx.notify();
    }

    pub(super) fn render(
        &self,
        theme: &Theme,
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
            .child(
                div()
                    .text_size(px(LABEL_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Provider sign-in"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Manage saved OAuth credentials for configured provider profiles."),
            );

        if self.data.is_none() {
            section = section.child(
                div()
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text_muted)
                    .child("Connect to Runtime to view provider profiles."),
            );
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
            section = section.children(self.rows.iter().enumerate().map(|(index, row)| {
                let sign_in_focus = row.action_focus.clone();
                let sign_out_focus = row.sign_out_focus.clone();
                let retry_focus = row.retry_focus.clone();
                let has_saved_session = matches!(
                    row.last_observation,
                    Some(OAuthCredentialObservationState::SavedSession { .. })
                );
                let action_label = match row.last_observation {
                    Some(OAuthCredentialObservationState::SavedSession { .. }) => "Reconnect",
                    Some(OAuthCredentialObservationState::NoSavedSession) => "Sign in",
                    _ => "Sign in or reconnect",
                };
                let status_text = status_text(row.status);
                let status_color = status_color(row.status, theme);
                let row_id = format!("settings-provider-profile-{index}");
                let sign_in = Button::new(format!("{row_id}-sign-in"))
                    .label(if row.busy { "Working…" } else { action_label })
                    .small()
                    .outline()
                    .disabled(row.busy)
                    .track_focus(&sign_in_focus)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.provider_profiles.start_action(
                            index,
                            ProfileAction::SignIn,
                            sign_in_focus.clone(),
                            cx,
                        );
                    }));
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(sign_in)
                    .when(has_saved_session, |controls| {
                        controls.child(
                            Button::new(format!("{row_id}-sign-out"))
                                .label("Sign out")
                                .small()
                                .ghost()
                                .disabled(row.busy)
                                .track_focus(&sign_out_focus)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.provider_profiles.start_action(
                                        index,
                                        ProfileAction::SignOut,
                                        sign_out_focus.clone(),
                                        cx,
                                    );
                                })),
                        )
                    })
                    .child(
                        Button::new(format!("{row_id}-retry-status"))
                            .label(if matches!(row.status, ProfileStatus::Checking) {
                                "Check again"
                            } else {
                                "Retry status"
                            })
                            .small()
                            .ghost()
                            .disabled(row.busy)
                            .track_focus(&retry_focus)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.provider_profiles.observe_row_from_action(index, cx);
                            })),
                    );

                div()
                    .w_full()
                    .py(px(spacing::SM))
                    .border_b_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::SM))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(BODY_SIZE))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(row.label.clone()),
                            )
                            .when(row.option.selected, |line| {
                                line.child(
                                    div()
                                        .text_size(px(META_SIZE))
                                        .text_color(theme.accent)
                                        .child("Default for new work"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .children(row.feedback.map(|(message, is_error)| {
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(if is_error {
                                theme.status_error
                            } else {
                                theme.status_running
                            })
                            .child(message)
                    }))
                    .child(controls)
            }));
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
            Ok(observation) => {
                row.last_observation = Some(observation.state);
                ProfileStatus::Observed(observation.state)
            }
            Err(_) => ProfileStatus::Unavailable,
        };
        cx.notify();
    }

    fn start_action(
        &mut self,
        index: usize,
        action: ProfileAction,
        restore_focus: FocusHandle,
        cx: &mut Context<ShortcutsView>,
    ) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if row.busy {
            return;
        }
        row.busy = true;
        row.feedback = None;
        let route_id = row.option.route_id.clone();
        let sign_in_focus = row.action_focus.clone();
        let generation = self.generation;
        let parent_focus = cx.entity().read(cx).focus.clone();
        let window_handle = cx.entity().read(cx).window_handle;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = match action {
                ProfileAction::SignIn => data
                    .reconnect_provider(route_id.clone())
                    .await
                    .map(reconnect_message)
                    .map_err(|_| "Could not complete sign-in. Check provider setup and retry."),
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
                if view.provider_profiles.generation != generation {
                    return false;
                }
                let Some(index) = view
                    .provider_profiles
                    .rows
                    .iter()
                    .position(|row| row.option.route_id.as_str() == route_id.as_str())
                else {
                    return false;
                };
                let row = &mut view.provider_profiles.rows[index];
                row.busy = false;
                row.feedback = Some((message, is_error));
                view.provider_profiles.observe_row(index, generation, cx);
                cx.notify();
                true
            });
            if updated.unwrap_or(false) {
                let focus = if matches!(action, ProfileAction::SignOut) && !is_error {
                    &sign_in_focus
                } else {
                    &restore_focus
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

fn reconnect_message(outcome: ProviderReconnectOutcome) -> &'static str {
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

fn status_text(status: ProfileStatus) -> &'static str {
    match status {
        ProfileStatus::Checking => "Checking saved credentials…",
        ProfileStatus::Unavailable => "Could not check saved credentials.",
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            "No local credentials found."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
            access_token_expired: true,
            ..
        }) => {
            "Local credentials found. The access token was expired at last check; refresh state is unknown."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession {
            access_token_expired: false,
            ..
        }) => {
            "Local credentials found. The access token was unexpired at last check; provider access is unverified."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::LookupUnavailable { .. }) => {
            "Could not check system credential storage."
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::Uninspectable { .. }) => {
            "Could not inspect saved credentials."
        }
    }
}

fn status_color(status: ProfileStatus, theme: &Theme) -> gpui::Rgba {
    match status {
        ProfileStatus::Checking => theme.text_muted,
        ProfileStatus::Unavailable
        | ProfileStatus::Observed(
            OAuthCredentialObservationState::LookupUnavailable { .. }
            | OAuthCredentialObservationState::Uninspectable { .. },
        ) => theme.status_error,
        ProfileStatus::Observed(OAuthCredentialObservationState::NoSavedSession) => {
            theme.text_muted
        }
        ProfileStatus::Observed(OAuthCredentialObservationState::SavedSession { .. }) => {
            theme.text_muted
        }
    }
}
