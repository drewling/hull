//! Project-scoped model selection for seat chat.
use gpui::{AppContext, Context, Entity};
use hull_core::{SeatId, SeatModelSelectionOutcome, SeatModelTarget};
use hull_runtime::{HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelectionView};

pub(crate) const LOADING_MODEL_STATUS: &str = "Loading models…";
pub(crate) const SELECTION_LOAD_FAILED: &str = "The saved selection could not be loaded.";
pub(crate) const MODEL_DISCOVERY_CHECKING: &str = "Checking connected provider models…";
pub(crate) const MODEL_SELECTION_SAVED_FOR_NEXT_TURN: &str = "Saved for the next turn.";
const MODEL_DISCOVERY_FAILED: &str = "Could not check one or more connected providers.";
const MODEL_DISCOVERY_TIMED_OUT: &str = "Checking connected provider models timed out. Try again.";
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{ModelChipState, ModelChoiceTarget, ModelMenuState, ModelPickerChoice};
use crate::runtime_data::RuntimeProjectData;

mod choices;
mod credentials;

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

#[expect(
    clippy::struct_excessive_bools,
    reason = "Menu visibility, I/O progress, and deferred refresh are independent picker states."
)]
pub(crate) struct ModelPicker {
    data: RuntimeProjectData,
    seat: Option<SeatId>,
    generation: u64,
    selection: Option<SeatModelSelectionView>,
    settings: Option<HostProviderRouteSettings>,
    discovered_models: Vec<(hull_runtime::RouteId, String)>,
    discovery_cancellation: Option<CancellationToken>,
    pub open: bool,
    pub menu: ModelMenuState,
    loading: bool,
    saving: bool,
    include_catalog: bool,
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
            discovered_models: Vec::new(),
            discovery_cancellation: None,
            open: false,
            menu: std::rc::Rc::default(),
            loading: false,
            saving: false,
            include_catalog: false,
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
        self.cancel_discovery();
        self.generation = self.generation.wrapping_add(1);
        self.data = data;
        self.seat = seat;
        self.selection = None;
        self.settings = None;
        self.discovered_models.clear();
        self.open = false;
        self.saving = false;
        self.refresh_after_save = false;
        self.error = None;
        self.reload(cx);
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        if !open {
            self.cancel_discovery();
            if self.status.as_deref() == Some(MODEL_DISCOVERY_CHECKING) {
                self.status = None;
            }
            *self.menu.borrow_mut() = None;
        }
        if open && !self.saving {
            self.reload_selection(true, cx);
        }
        cx.notify();
    }

    pub fn set_include_catalog(&mut self, include: bool) {
        self.include_catalog = include;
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
        self.cancel_discovery();
        self.credential_notice = None;
        if inspect_credentials {
            self.discovered_models.clear();
        }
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
        let discovery_routes = settings
            .as_ref()
            .ok()
            .filter(|_| inspect_credentials)
            .map(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
                    .map(|route| route.id.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let discovery_cancellation = CancellationToken::new();
        if !discovery_routes.is_empty() {
            self.discovery_cancellation = Some(discovery_cancellation.clone());
        }
        let request_cancellation = discovery_cancellation.child_token();
        cx.spawn(async move |this, cx| {
            let discovery_data = data.clone();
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
                    if inspect_credentials
                        && this.open
                        && !discovery_cancellation.is_cancelled()
                        && !discovery_routes.is_empty()
                        && observation_target.is_some()
                    {
                        this.status = Some(MODEL_DISCOVERY_CHECKING.to_owned());
                    }
                    this.sync_open_menu(cx);
                    cx.notify();
                    observation_target
                })
                .ok()
                .flatten();
            if !discovery_routes.is_empty() && observation_target.is_some() {
                let result = complete_before_timeout(
                    async {
                        let mut discovered = Vec::new();
                        let mut failed = false;
                        for route in discovery_routes {
                            if discovery_cancellation.is_cancelled() {
                                return (discovered, failed);
                            }
                            match discovery_data
                                .discover_route_models(
                                    route.clone(),
                                    request_cancellation.child_token(),
                                )
                                .await
                            {
                                Ok(models) => discovered
                                    .extend(models.into_iter().map(|model| (route.clone(), model))),
                                Err(_) => failed = true,
                            }
                        }
                        (discovered, failed)
                    },
                    cx.background_executor().timer(Duration::from_secs(30)),
                )
                .await;
                if discovery_cancellation.is_cancelled() {
                    return;
                }
                let (discovered_models, status) = match result {
                    Ok((models, failed)) => (models, discovery_status(Ok(failed))),
                    Err(()) => {
                        request_cancellation.cancel();
                        (Vec::new(), discovery_status(Err(())))
                    }
                };
                this.update(cx, |this, cx| {
                    if this.generation != generation || discovery_cancellation.is_cancelled() {
                        return;
                    }
                    this.discovered_models = discovered_models;
                    this.status = status.map(str::to_owned);
                    this.sync_open_menu(cx);
                    cx.notify();
                })
                .ok();
            }
            if discovery_cancellation.is_cancelled() {
                return;
            }
            if let Some((selection, settings)) = observation_target {
                let observation = complete_before_timeout(
                    data.observe_seat_model_credentials(seat),
                    cx.background_executor().timer(Duration::from_secs(10)),
                )
                .await;
                // The view or window may already be closed.
                this.update(cx, |this, cx| {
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
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn select(&mut self, target: ModelChoiceTarget, cx: &mut Context<Self>) {
        if matches!(target, ModelChoiceTarget::Retry) {
            if !self.loading && !self.saving {
                self.reload_selection(true, cx);
            }
            return;
        }
        if self.loading || self.saving || matches!(target, ModelChoiceTarget::OpenSettings) {
            return;
        }
        let (Some(seat), Some(selection)) = (self.seat, self.selection.as_ref()) else {
            return;
        };
        let revision = selection.selection.revision;
        self.cancel_discovery();
        let route_source = self
            .settings
            .as_ref()
            .and_then(|settings| settings.route_source.clone());
        let generation = self.generation;
        let data = self.data.clone();
        self.saving = true;
        *self.menu.borrow_mut() = None;
        self.open = false;
        self.error = None;
        self.status = Some("Saving model for the next turn…".to_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = save_model_choice(data, seat, revision, target, route_source).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.saving = false;
                let refresh_after_save = std::mem::take(&mut this.refresh_after_save);
                *this.menu.borrow_mut() = None;
                match result {
                    Ok(selection) => {
                        this.settings = selection.route_settings.clone();
                        this.selection = Some(selection);
                        this.status = Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
                        if refresh_after_save {
                            this.reload(cx);
                        }
                    }
                    Err(failure) => {
                        let (error, observed) = *failure;
                        // A failed command can have an unknown outcome. Only a fresh read
                        // can establish which model remains selected.
                        if let Some(selection) = &observed {
                            this.settings = selection.route_settings.clone();
                        }
                        this.selection = observed;
                        this.error = Some(error);
                        this.status = None;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cancel_discovery(&mut self) {
        if let Some(cancellation) = self.discovery_cancellation.take() {
            cancellation.cancel();
        }
    }

    pub fn turn_started(&mut self, cx: &mut Context<Self>) {
        if self.status.as_deref() == Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN) {
            self.status = None;
            cx.notify();
        }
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

    pub fn first_load_blocker(&self) -> Option<&'static str> {
        (self.loading && self.selection.is_none()).then_some("Waiting for the model to load.")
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
        if self.include_catalog && self.loading {
            return Vec::new();
        }
        let mut choices = self.settings.as_ref().map_or_else(Vec::new, |settings| {
            choices::choices(
                settings,
                self.selection.as_ref(),
                self.include_catalog,
                &self.discovered_models,
            )
        });
        if self.loading || self.saving || self.selection.is_none() {
            for choice in &mut choices {
                if matches!(
                    choice.target,
                    Some(ModelChoiceTarget::OpenSettings | ModelChoiceTarget::Retry)
                ) {
                    continue;
                }
                choice.disabled_reason = Some(if self.loading || self.saving {
                    "Wait for the saved selection to load".to_owned()
                } else {
                    SELECTION_LOAD_FAILED.to_owned()
                });
            }
        }
        if self.error.is_some() && !self.loading && !self.saving {
            choices.push(ModelPickerChoice {
                heading: None,
                label: "Couldn't load saved selection.".to_owned(),
                detail: String::new(),
                target: Some(ModelChoiceTarget::Retry),
                selected: false,
                disabled_reason: None,
            });
        }
        choices
    }

    pub fn menu_status(&self) -> Option<String> {
        (!self.include_catalog)
            .then(|| self.error.clone())
            .flatten()
            .or_else(|| self.status.clone())
            .or_else(|| self.credential_notice.clone())
    }

    fn sync_open_menu(&self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let menu = self.menu.borrow().clone();
        let choices = self.choices();
        let status = self.menu_status();
        if let Some(menu) = menu {
            menu.update(cx, |menu, cx| {
                menu.update_contents(choices, status, cx);
            });
        }
    }
}

async fn save_model_choice(
    data: RuntimeProjectData,
    seat: SeatId,
    revision: u64,
    target: ModelChoiceTarget,
    route_source: Option<hull_core::SourceRevision>,
) -> Result<SeatModelSelectionView, Box<(String, Option<SeatModelSelectionView>)>> {
    let candidate = match &target {
        ModelChoiceTarget::Catalog { model, .. } => Some(model.clone()),
        _ => None,
    };
    let saved = match target {
        ModelChoiceTarget::OpenSettings | ModelChoiceTarget::Retry => {
            Err("No model selected".to_owned())
        }
        ModelChoiceTarget::Configured(target) => {
            data.request_seat_model_change(seat, revision, target).await
        }
        ModelChoiceTarget::Catalog {
            source_route,
            model,
        } => match route_source {
            Some(route_source) => {
                data.request_catalog_model_change(hull_runtime::CatalogModelRequest {
                    project: data.project(),
                    seat,
                    expected_revision: revision,
                    source_route,
                    model,
                    route_source,
                })
                .await
            }
            None => Err("Provider configuration is unavailable".to_owned()),
        },
    };
    match saved {
        Ok(_) => data.seat_model_selection(seat).await.map_err(|error| {
            Box::new((
                format!("Selection saved, but could not reload it: {error}"),
                None,
            ))
        }),
        Err(error) => {
            let message = candidate.map_or_else(
                || format!("Model change failed: {error}"),
                |model| format!("Couldn't add {model}. Try again."),
            );
            Err(Box::new((
                message,
                data.seat_model_selection(seat).await.ok(),
            )))
        }
    }
}

impl Drop for ModelPicker {
    fn drop(&mut self) {
        self.cancel_discovery();
    }
}

fn discovery_status(result: Result<bool, ()>) -> Option<&'static str> {
    match result {
        Ok(false) => None,
        Ok(true) => Some(MODEL_DISCOVERY_FAILED),
        Err(()) => Some(MODEL_DISCOVERY_TIMED_OUT),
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
        "Next: {}{replaced}",
        selection.pending_route.as_ref().map_or_else(
            || "Model unavailable".to_owned(),
            |route| route_label(target, route),
        )
    ))
}

fn route_label(target: &SeatModelTarget, route: &SeatModelRouteStatus) -> String {
    match (target, route) {
        (_, SeatModelRouteStatus::Unavailable { .. }) => "Model unavailable".to_owned(),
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
        SeatModelTarget::Explicit(route) => route.route_id.as_str(),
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
        MODEL_DISCOVERY_TIMED_OUT, RuntimeProjectData, complete_before_timeout, discovery_status,
        has_no_configured_model, selection_notice, unavailable_saved_model_label,
    };
    use gpui::AppContext;
    use hull_core::{
        ContentHash, ProjectRelativePath, SeatModelRoute, SeatModelTarget, SourceRevision,
    };
    use hull_runtime::{ConfiguredRouteSummary, HostProviderRouteSettings, RouteId};
    use tokio_util::sync::CancellationToken;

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
                credential_route: None,
                model: "gpt-test".to_owned(),
                provider_name: "OpenAI",
                oauth_provider: None,
                has_credential_metadata: false,
            }],
            ..HostProviderRouteSettings::default()
        };
        let explicit = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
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
    }

    #[test]
    fn failed_pending_model_change_is_not_presented_as_next_turn() {
        let pending = SeatModelTarget::Explicit(SeatModelRoute {
            route_id: "openai:removed".to_owned(),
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
                model: "gpt-test".to_owned(),
            },
            pending_route: Some(hull_runtime::SeatModelRouteStatus::Unavailable {
                reason: hull_runtime::SeatModelUnavailableReason::RouteRemoved,
            }),
        };

        assert_eq!(
            selection_notice(&selection, "Builder", "No model").as_deref(),
            Some(
                "Couldn't change the model. Builder still uses gpt-test. Choose a model to try again."
            )
        );
    }

    #[gpui::test]
    async fn stalled_provider_discovery_surfaces_a_timeout_error() {
        let result = complete_before_timeout(
            futures_util::future::pending::<bool>(),
            futures_util::future::ready(()),
        )
        .await;

        assert_eq!(discovery_status(result), Some(MODEL_DISCOVERY_TIMED_OUT));
    }

    #[gpui::test]
    async fn dismissing_picker_cancels_provider_model_discovery(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let data = RuntimeProjectData::for_test_with_data_dir(
            runtime.clone(),
            executor.handle().clone(),
            hull_core::ProjectId::new(),
            "Picker",
            root.path().to_path_buf(),
        );
        let cancellation = CancellationToken::new();
        let request_cancellation = cancellation.child_token();
        test_cx.update(|cx| {
            let picker = cx.new(|_| {
                let mut picker = super::ModelPicker::new(data);
                picker.discovery_cancellation = Some(cancellation.clone());
                picker
            });
            picker.update(cx, |picker, cx| picker.set_open(false, cx));
        });
        assert!(cancellation.is_cancelled());
        assert!(request_cancellation.is_cancelled());
        executor
            .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
            .unwrap();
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
}
