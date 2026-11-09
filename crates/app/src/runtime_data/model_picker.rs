//! Shared, project-scoped model selection for both composer surfaces.
use gpui::{AppContext, Context, Entity};
use hull_core::{SeatId, SeatModelSelectionOutcome, SeatModelTarget};
use hull_runtime::{
    HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelectionView,
    SeatModelUnavailableReason,
};

pub(crate) const LOADING_MODEL_STATUS: &str = "Loading saved model selection…";
use std::future::Future;
use std::time::Duration;

use super::RuntimeProjectData;
use crate::composer_pill::{ModelChipState, ModelMenuState, ModelPickerChoice};

#[path = "model_picker/choices.rs"]
mod choices;
#[path = "model_picker/credentials.rs"]
mod credentials;
#[path = "model_picker/runtime.rs"]
mod runtime;

async fn complete_before_timeout<F, T, Timer>(future: F, timer: Timer) -> Result<T, ()>
where
    F: Future<Output = T>,
    Timer: Future<Output = ()>,
{
    tokio::select! {
        result = future => Ok(result),
        () = timer => Err(()),
    }
}

fn has_no_configured_model(settings: Option<&HostProviderRouteSettings>) -> bool {
    settings.is_some_and(|settings| {
        settings.default_route.is_none()
            && settings.configured_routes.is_empty()
            && settings.route_summaries.is_empty()
    })
}

#[allow(clippy::struct_excessive_bools)] // Menu visibility and deferred refresh are independent of I/O state.
pub(crate) struct ModelPicker {
    data: RuntimeProjectData,
    seat: Option<SeatId>,
    generation: u64,
    selection: Option<SeatModelSelectionView>,
    settings: Option<HostProviderRouteSettings>,
    pub open: bool,
    pub menu: ModelMenuState,
    loading: bool,
    saving: bool,
    close_when_unavailable: bool,
    refresh_after_save: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    pub credential_notice: Option<String>,
}

impl ModelPicker {
    pub fn new(data: RuntimeProjectData) -> Self {
        Self {
            data,
            seat: None,
            generation: 0,
            selection: None,
            settings: None,
            open: false,
            menu: std::rc::Rc::default(),
            loading: false,
            saving: false,
            close_when_unavailable: false,
            refresh_after_save: false,
            status: Some("Choose an available seat to select its model.".to_owned()),
            error: None,
            credential_notice: None,
        }
    }

    pub fn set_target(
        &mut self,
        data: RuntimeProjectData,
        seat: Option<SeatId>,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() == data.project() && self.seat == seat {
            if !self.loading
                && !self.saving
                && self.settings.as_ref().is_some_and(|settings| {
                    data.model_route_settings()
                        .is_ok_and(|current| &current != settings)
                })
            {
                self.data = data;
                self.reload(cx);
            }
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.data = data;
        self.seat = seat;
        self.selection = None;
        self.settings = None;
        self.open = false;
        self.saving = false;
        self.refresh_after_save = false;
        self.error = None;
        self.reload(cx);
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if !open {
            *self.menu.borrow_mut() = None;
        }
        if open && !self.saving {
            self.reload_selection(true, cx);
        }
        cx.notify();
    }

    pub fn set_close_when_unavailable(&mut self, close: bool) {
        self.close_when_unavailable = close;
    }

    pub fn refresh_for_events(
        &mut self,
        events: &[hull_core::EventEnvelope],
        cx: &mut Context<Self>,
    ) {
        let changed = events.iter().any(|envelope| {
            envelope.scope.project() == Some(self.data.project())
                && matches!(
                    &envelope.event,
                    hull_core::DomainEvent::SeatModelSelectionChanged { seat, revision, .. }
                        if Some(*seat) == self.seat
                            && self.selection.as_ref().is_none_or(|selection| {
                                *revision > selection.selection.revision
                            })
                )
        });
        if changed && self.saving {
            // Do not invalidate the save generation. An event can arrive after
            // its follow-up read, so retain the request until saving completes.
            self.refresh_after_save = true;
        } else if changed {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_selection(false, cx);
    }

    fn reload_selection(&mut self, inspect_credentials: bool, cx: &mut Context<Self>) {
        self.credential_notice = None;
        if !self.open {
            *self.menu.borrow_mut() = None;
        }
        let Some(seat) = self.seat else {
            self.loading = false;
            self.status = Some("Choose an available seat to select its model.".to_owned());
            cx.notify();
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.status = Some(LOADING_MODEL_STATUS.to_owned());
        self.error = None;
        self.sync_open_menu(cx);
        // Route settings are an in-memory snapshot. Keep the known empty state
        // visible while the saved selection is still being loaded.
        let settings = self.data.model_route_settings();
        self.settings = settings.as_ref().ok().cloned();
        let generation = self.generation;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let selection = match complete_before_timeout(
                data.seat_model_selection(seat),
                cx.background_executor().timer(Duration::from_secs(10)),
            )
            .await
            {
                Ok(selection) => selection,
                Err(()) => Err("Could not load the saved model selection. Try again.".to_owned()),
            };
            let observation_target = this
                .update(cx, |this, cx| {
                    if this.generation != generation {
                        return None;
                    }
                    this.loading = false;
                    let observation_target = match (selection, settings) {
                        (Ok(selection), Ok(settings)) => {
                            if this.close_when_unavailable
                                && matches!(
                                    &selection.current_route,
                                    SeatModelRouteStatus::Unavailable { .. }
                                )
                            {
                                this.open = false;
                                *this.menu.borrow_mut() = None;
                            }
                            this.selection = Some(selection.clone());
                            this.settings = Some(settings.clone());
                            this.status = None;
                            this.error = None;
                            inspect_credentials.then_some((selection, settings))
                        }
                        (Err(error), Ok(settings)) => {
                            this.selection = None;
                            this.settings = Some(settings);
                            this.error = Some(error);
                            this.status = None;
                            None
                        }
                        (Err(error), Err(_)) | (Ok(_), Err(error)) => {
                            this.selection = None;
                            this.settings = None;
                            this.error = Some(error);
                            this.status = None;
                            None
                        }
                    };
                    this.sync_open_menu(cx);
                    cx.notify();
                    observation_target
                })
                .ok()
                .flatten();
            if let Some((selection, settings)) = observation_target {
                let observation = complete_before_timeout(
                    data.observe_seat_model_credentials(seat),
                    cx.background_executor().timer(Duration::from_secs(10)),
                )
                .await;
                let _ = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    this.credential_notice = Some(match observation {
                        Ok(observation) => {
                            credentials::notice(observation.as_ref(), &selection, &settings)
                        }
                        Err(()) => "Local session: Unknown (lookup timed out)".to_owned(),
                    });
                    this.sync_open_menu(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn select(&mut self, target: SeatModelTarget, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let (Some(seat), Some(selection)) = (self.seat, self.selection.as_ref()) else {
            return;
        };
        let revision = selection.selection.revision;
        let generation = self.generation;
        let data = self.data.clone();
        self.saving = true;
        *self.menu.borrow_mut() = None;
        self.open = false;
        self.error = None;
        self.status = Some("Saving model for the next turn…".to_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = data.request_seat_model_change(seat, revision, target).await;
            let result = match saved {
                Ok(_) => data
                    .seat_model_selection(seat)
                    .await
                    .map_err(|error| format!("Selection saved, but could not reload it: {error}")),
                Err(error) => Err(format!("Model change failed: {error}")),
            };
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.saving = false;
                let refresh_after_save = std::mem::take(&mut this.refresh_after_save);
                *this.menu.borrow_mut() = None;
                match result {
                    Ok(selection) => {
                        this.selection = Some(selection);
                        this.status = Some("Saved for the next turn.".to_owned());
                        if refresh_after_save {
                            this.reload(cx);
                        }
                    }
                    Err(error) => {
                        // A save may have succeeded before the follow-up read failed,
                        // or another writer may have changed the selection. Do not
                        // continue displaying the old snapshot as saved truth.
                        this.selection = None;
                        this.error = Some(error);
                        this.status = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submission_blocker(&self) -> Option<&'static str> {
        self.saving
            .then_some("Wait for the model selection to finish saving.")
    }

    pub fn chip_state(&self) -> ModelChipState {
        if self.saving || (self.loading && !has_no_configured_model(self.settings.as_ref())) {
            ModelChipState::Loading
        } else if has_no_configured_model(self.settings.as_ref())
            || self.selection.as_ref().is_some_and(|selection| {
                matches!(
                    &selection.current_route,
                    SeatModelRouteStatus::Unavailable { .. }
                )
            })
        {
            ModelChipState::Unavailable
        } else {
            ModelChipState::Ready
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// New Work waits for the first model selection before it can send.
    pub fn first_load_blocker(&self) -> Option<&'static str> {
        (self.loading && self.selection.is_none()).then_some("Waiting for the model to load.")
    }

    pub fn unavailable_reason(&self) -> Option<SeatModelUnavailableReason> {
        self.selection
            .as_ref()
            .and_then(|selection| match &selection.current_route {
                SeatModelRouteStatus::Unavailable { reason } => Some(reason),
                SeatModelRouteStatus::Configured { .. } => None,
            })
            .copied()
    }

    pub fn label(&self) -> String {
        if self.loading && self.selection.is_none() {
            if has_no_configured_model(self.settings.as_ref()) {
                return "No model".to_owned();
            }
            return "Loading model…".to_owned();
        }
        let Some(selection) = &self.selection else {
            return "Model unknown".to_owned();
        };
        if matches!(
            &selection.current_route,
            SeatModelRouteStatus::Unavailable { .. }
        ) && let Some(label) =
            unavailable_saved_model_label(&selection.selection.current, self.settings.as_ref())
        {
            return label;
        }
        route_label(&selection.selection.current, &selection.current_route)
    }

    pub fn notice(&self, seat_name: Option<&str>) -> Option<String> {
        let current_model = self.label();
        self.selection
            .as_ref()
            .and_then(|selection| {
                selection_notice(selection, seat_name.unwrap_or("This seat"), &current_model)
            })
            .or_else(|| self.status.clone())
    }

    pub fn choices(&self) -> Vec<ModelPickerChoice> {
        let Some(settings) = &self.settings else {
            return Vec::new();
        };
        let mut choices = choices::choices(settings, self.selection.as_ref());
        if self.loading || self.saving || self.selection.is_none() {
            for choice in &mut choices {
                choice.disabled_reason = Some(if self.loading || self.saving {
                    "Wait for the saved selection to load".to_owned()
                } else {
                    "The saved selection could not be loaded.".to_owned()
                });
            }
        }
        choices
    }

    fn sync_open_menu(&self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let menu = self.menu.borrow().clone();
        let choices = self.choices();
        let status = self
            .error
            .clone()
            .or_else(|| self.status.clone())
            .or_else(|| self.credential_notice.clone());
        if let Some(menu) = menu {
            menu.update(cx, |menu, cx| {
                menu.update_contents(choices, status, cx);
            });
        }
    }
}

fn selection_notice(
    selection: &SeatModelSelectionView,
    seat_name: &str,
    current_model_label: &str,
) -> Option<String> {
    if selection.selection.outcome == Some(SeatModelSelectionOutcome::Failed) {
        let model = match &selection.current_route {
            SeatModelRouteStatus::Configured { model, .. } => model.as_str(),
            SeatModelRouteStatus::Unavailable { .. } => current_model_label,
        };
        return Some(format!(
            "Couldn't change the model. {seat_name} still uses {model}. Choose a model to try again."
        ));
    }

    let Some(target) = selection.selection.pending.as_ref() else {
        return match selection.selection.outcome {
            Some(SeatModelSelectionOutcome::Cleared) => {
                Some("Pending model change cleared.".to_owned())
            }
            _ => None,
        };
    };
    let replaced = if selection.selection.outcome == Some(SeatModelSelectionOutcome::Superseded) {
        " · Replaces the previous pending choice"
    } else {
        ""
    };
    Some(format!(
        "Next turn: {}{replaced}",
        selection.pending_route.as_ref().map_or_else(
            || "Model unavailable".to_owned(),
            |route| route_label(target, route),
        )
    ))
}

fn route_label(target: &SeatModelTarget, route: &SeatModelRouteStatus) -> String {
    match (target, route) {
        (_, SeatModelRouteStatus::Unavailable { .. }) => "Saved model unavailable".to_owned(),
        (SeatModelTarget::HostDefault, SeatModelRouteStatus::Configured { model, .. }) => {
            format!("Auto · {model}")
        }
        (SeatModelTarget::Explicit(_), SeatModelRouteStatus::Configured { model, .. }) => {
            model.clone()
        }
    }
}

fn unavailable_saved_model_label(
    target: &SeatModelTarget,
    settings: Option<&HostProviderRouteSettings>,
) -> Option<String> {
    let settings = settings?;
    let route_id = match target {
        SeatModelTarget::HostDefault => settings.default_route.as_ref()?.as_str(),
        SeatModelTarget::Explicit(route)
            if settings.route_source.as_ref() == Some(&route.source_revision) =>
        {
            route.route_id.as_str()
        }
        SeatModelTarget::Explicit(_) => return None,
    };
    let model = &settings
        .route_summaries
        .iter()
        .find(|summary| summary.id.as_str() == route_id)?
        .model;
    if model.trim().is_empty() {
        return None;
    }
    Some(match target {
        SeatModelTarget::HostDefault => format!("Auto · {model}"),
        SeatModelTarget::Explicit(_) => model.clone(),
    })
}

pub(crate) fn create(data: RuntimeProjectData, cx: &mut gpui::App) -> Entity<ModelPicker> {
    cx.new(|_| ModelPicker::new(data))
}

#[cfg(test)]
mod tests {
    use super::{
        complete_before_timeout, has_no_configured_model, selection_notice,
        unavailable_saved_model_label,
    };
    use hull_core::{
        ContentHash, ProjectRelativePath, SeatModelRoute, SeatModelTarget, SourceRevision,
    };
    use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, RouteId};

    #[test]
    fn empty_route_snapshot_identifies_no_model_before_selection_loads() {
        assert!(has_no_configured_model(Some(
            &HostProviderRouteSettings::default()
        )));

        let route_id = RouteId::from("openai:standard");
        let configured = HostProviderRouteSettings {
            configured_routes: vec![route_id],
            ..HostProviderRouteSettings::default()
        };
        assert!(!has_no_configured_model(Some(&configured)));
        assert!(!has_no_configured_model(None));
    }

    #[test]
    fn unavailable_selection_keeps_only_a_still_configured_saved_model_label() {
        let source = SourceRevision::new(
            ProjectRelativePath::new("routes/test.toml").expect("valid path"),
            ContentHash::sha256(b"config-v1"),
        );
        let route_id = RouteId::from("openai:standard");
        let settings = HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            route_source: Some(source.clone()),
            route_summaries: vec![ConfiguredRouteSummary {
                id: route_id.clone(),
                provider_id: "openai".to_owned(),
                model: "gpt-test".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                has_credential_metadata: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        let explicit = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
            source_revision: source.clone(),
        });
        let stale = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
            source_revision: SourceRevision::new(
                ProjectRelativePath::new("routes/test.toml").expect("valid path"),
                ContentHash::sha256(b"config-v2"),
            ),
        });

        assert_eq!(
            unavailable_saved_model_label(&explicit, Some(&settings)).as_deref(),
            Some("gpt-test")
        );
        assert_eq!(
            unavailable_saved_model_label(&SeatModelTarget::HostDefault, Some(&settings))
                .as_deref(),
            Some("Auto · gpt-test")
        );
        assert_eq!(unavailable_saved_model_label(&stale, Some(&settings)), None);
    }

    #[test]
    fn failed_pending_model_change_is_not_presented_as_next_turn() {
        let pending = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: "openai:removed".to_owned(),
            source_revision: SourceRevision::new(
                ProjectRelativePath::new("routes/test.toml").expect("valid path"),
                ContentHash::sha256(b"config-v1"),
            ),
        });
        let selection = hull_runtime::SeatModelSelectionView {
            selection: hull_core::SeatModelSelection {
                project: hull_core::ProjectId::new(),
                seat: hull_core::SeatId::new(),
                revision: 2,
                current: SeatModelTarget::HostDefault,
                pending: Some(pending),
                outcome: Some(hull_core::SeatModelSelectionOutcome::Failed),
            },
            route_settings: None,
            current_route: hull_runtime::SeatModelRouteStatus::Configured {
                route_id: RouteId::from("openai:current"),
                provider_id: "openai".to_owned(),
                provider_name: "OpenAI".to_owned(),
                model: "gpt-6-luna".to_owned(),
            },
            pending_route: Some(hull_runtime::SeatModelRouteStatus::Unavailable {
                reason: hull_runtime::SeatModelUnavailableReason::RouteRemoved,
            }),
        };

        assert_eq!(
            selection_notice(&selection, "Builder", "No model").as_deref(),
            Some(
                "Couldn't change the model. Builder still uses gpt-6-luna. Choose a model to try again."
            )
        );
    }

    #[gpui::test]
    async fn stalled_model_selection_can_become_a_retryable_error() {
        let result = complete_before_timeout(
            futures_util::future::pending::<()>(),
            futures_util::future::ready(()),
        )
        .await;

        assert_eq!(result, Err(()));
    }

    #[gpui::test]
    async fn stalled_credential_observation_does_not_hold_saved_selection() {
        let selection = complete_before_timeout(
            futures_util::future::ready("Auto · gpt-6-luna"),
            futures_util::future::pending::<()>(),
        )
        .await
        .expect("selection finishes before the credential observation");
        let observation = complete_before_timeout(
            futures_util::future::pending::<()>(),
            futures_util::future::ready(()),
        )
        .await;

        assert_eq!(selection, "Auto · gpt-6-luna");
        assert_eq!(observation, Err(()));
    }
}
