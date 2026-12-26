//! Model selection for seat chat.
use crate::toast_stack::ToastWindowExt as _;
use gpui::{AppContext, Context, Entity, Task, Window};
use hull_core::SeatId;
use hull_runtime::{
    HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelection, SeatModelSelectionView,
};

pub(crate) const NO_MODEL_SELECTED: &str = "No model selected";
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{ModelChoiceTarget, ModelMenuState};
use crate::runtime_data::RuntimeModelData;

/// Heading of the menu's only row when nothing is connected; the menu draws it with a plug mark.
pub(crate) const NO_PROVIDER_HEADING: &str = "No provider connected";

pub(crate) mod choices;
mod discovery;
mod menu;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DiscoveredModel {
    pub route_id: hull_runtime::RouteId,
    pub model: hull_runtime::ProviderModel,
}

fn has_no_configured_model(settings: Option<&HostProviderRouteSettings>) -> bool {
    settings.is_some_and(|settings| {
        !settings.provider_config_unavailable
            && settings.configured_routes.is_empty()
            && settings.route_summaries.is_empty()
    })
}

pub(crate) struct ModelPicker {
    data: RuntimeModelData,
    seat: Option<SeatId>,
    save_cancellation: CancellationToken,
    selection: Option<SeatModelSelectionView>,
    settings: Option<HostProviderRouteSettings>,
    discovered_models: Vec<DiscoveredModel>,
    /// The selected route's last recorded catalog, read without asking the provider, so its
    /// effort levels are known before the menu is opened.
    recorded_models: Vec<DiscoveredModel>,
    discovery_cancellation: Option<CancellationToken>,
    /// First provider message from the last model load; the menu offers a refresh while set.
    discovery_problem: Option<String>,
    reload_task: Option<Task<()>>,
    pub open: bool,
    pub menu: ModelMenuState,
    loading: bool,
    saving: bool,
    /// The choice whose save failed, kept so its toast or the welcome screen can retry it.
    retry_choice: Option<ModelChoiceTarget>,
}

impl ModelPicker {
    pub fn new(data: RuntimeModelData) -> Self {
        Self {
            data,
            seat: None,
            save_cancellation: CancellationToken::new(),
            selection: None,
            settings: None,
            discovered_models: Vec::new(),
            recorded_models: Vec::new(),
            discovery_cancellation: None,
            discovery_problem: None,
            reload_task: None,
            open: false,
            menu: std::rc::Rc::default(),
            loading: false,
            saving: false,
            retry_choice: None,
        }
    }

    pub fn set_target(
        &mut self,
        data: RuntimeModelData,
        seat: Option<SeatId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data.project() == data.project() && self.seat == seat && self.data.same_host(&data)
        {
            self.data = data;
            return;
        }
        self.cancel_reload();
        if self.retry_choice.is_some() {
            window.remove_toast::<Self>(cx);
        }
        self.discovery_problem = None;
        self.save_cancellation.cancel();
        self.save_cancellation = CancellationToken::new();
        self.data = data;
        self.seat = seat;
        self.selection = None;
        self.settings = None;
        self.discovered_models.clear();
        self.recorded_models.clear();
        self.open = false;
        self.saving = false;
        self.retry_choice = None;
        self.reload(cx);
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if !open {
            self.cancel_discovery();
            *self.menu.borrow_mut() = None;
        } else if !self.saving
            && self.discovery_cancellation.is_none()
            && self.discovery_problem.is_none()
        {
            // A failed load waits for "Refresh models" or a sign-in change instead of repeating.
            self.reload_selection(true, cx);
        }
        cx.notify();
    }

    pub(crate) fn dismissed_save_choice(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<ModelChoiceTarget> {
        if self.saving || window.has_toast::<Self>(cx) {
            return None;
        }
        self.retry_choice.clone()
    }

    pub(crate) fn retry_saved_choice(
        &mut self,
        choice: ModelChoiceTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.saving && self.retry_choice.as_ref() == Some(&choice) {
            self.select(choice, window, cx);
        }
    }

    /// A sign-in or sign-out changed what a provider will list, so ask again.
    pub(crate) fn provider_credentials_changed(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            self.discovered_models.clear();
            self.recorded_models.clear();
            self.reload_selection(true, cx);
        }
    }

    pub(crate) fn deactivate(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.set_open(false, cx);
        } else {
            self.cancel_discovery();
        }
    }

    pub(crate) fn refresh_after_change(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_selection(false, cx);
    }

    pub fn select(
        &mut self,
        target: ModelChoiceTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            ModelChoiceTarget::Refresh => {
                if !self.loading && !self.saving {
                    self.discovered_models.clear();
                    self.reload_selection(true, cx);
                }
                return;
            }
            ModelChoiceTarget::OpenSettings | ModelChoiceTarget::ManageDiscovered { .. } => return,
            _ => {}
        }
        if (self.loading && self.retry_choice.as_ref() != Some(&target)) || self.saving {
            return;
        }
        let (Some(seat), Some(_)) = (self.seat, self.selection.as_ref()) else {
            return;
        };
        self.cancel_reload();
        let cancellation = self.save_cancellation.clone();
        let data = self.data.clone();
        let retry_choice = target.clone();
        if self.retry_choice.take().is_some() {
            window.remove_toast::<Self>(cx);
        }
        let window_handle = window.window_handle();
        self.saving = true;
        *self.menu.borrow_mut() = None;
        self.open = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = save_model_choice(data, seat, target).await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if cancellation.is_cancelled() {
                        return;
                    }
                    this.saving = false;
                    *this.menu.borrow_mut() = None;
                    this.apply_save_outcome(outcome, retry_choice, window, cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    fn apply_save_outcome(
        &mut self,
        outcome: Result<SeatModelSelection, ()>,
        retry_choice: ModelChoiceTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(_) => {
                self.reload(cx);
            }
            Err(()) => {
                self.retry_choice = Some(retry_choice.clone());
                let retry = cx.weak_entity();
                let dismissed = cx.weak_entity();
                // Only a speed change targets the route the seat is already on with a new speed.
                let message = match &retry_choice {
                    ModelChoiceTarget::Configured(target)
                        if self.selected_route_id().map(hull_runtime::RouteId::as_str)
                            == Some(target.route_id.as_str()) =>
                    {
                        "Couldn’t change speed."
                    }
                    _ => "Couldn’t change model.",
                };
                window.push_toast(
                    crate::toast_stack::Notice::error()
                        .id::<Self>()
                        .with_dismiss("model-picker-save-dismiss")
                        .on_dismiss(move |_, cx| {
                            dismissed.update(cx, |_, cx| cx.notify()).ok();
                        })
                        .message(message)
                        .action(move |_, _| {
                            let (retry, choice) = (retry.clone(), retry_choice.clone());
                            crate::components::toast_retry("model-picker-save-retry").on_click(
                                move |_, window, cx| {
                                    retry
                                        .update(cx, |picker, cx| {
                                            picker.retry_saved_choice(choice.clone(), window, cx);
                                        })
                                        .ok();
                                },
                            )
                        }),
                    cx,
                );
            }
        }
    }

    pub fn submission_blocker(&self) -> Option<&'static str> {
        self.saving
            .then_some("Wait for the model selection to finish saving.")
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn has_no_configured_model(&self) -> bool {
        self.data
            .current_route_settings()
            .is_ok_and(|settings| has_no_configured_model(Some(&settings)))
    }

    pub fn selected_route_ready(&self) -> bool {
        let Some(route_id) = self.selected_route_id() else {
            return false;
        };
        self.selection
            .as_ref()
            .and_then(|view| view.route_settings.as_ref())
            .is_some_and(|settings| {
                !settings.provider_config_unavailable
                    && settings.route_summaries.iter().any(|summary| {
                        &summary.id == route_id
                            && (summary.has_credential_metadata || summary.allows_keyless)
                    })
            })
    }

    pub(crate) fn selected_route_id(&self) -> Option<&hull_runtime::RouteId> {
        let view = self.selection.as_ref()?;
        match &view.current_route {
            SeatModelRouteStatus::Configured { route_id, .. } => Some(route_id),
            _ => None,
        }
    }

    /// The route whose provider catalog describes the selected route's model.
    fn selected_source_route(&self) -> Option<hull_runtime::RouteId> {
        let route = self.selected_route_id()?;
        let summary = self
            .settings
            .as_ref()?
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)?;
        Some(
            summary
                .credential_route
                .clone()
                .unwrap_or(summary.id.clone()),
        )
    }

    pub(crate) fn context_usage(
        &self,
        usage: &hull_runtime::ContextUsageState,
    ) -> hull_runtime::ContextUsageState {
        use hull_runtime::ContextUsageState;
        if let ContextUsageState::Reported(snapshot) = usage
            && !self.saving
            && let Some(SeatModelRouteStatus::Configured {
                route_id, model, ..
            }) = self.selection.as_ref().map(|view| &view.current_route)
            && *route_id == snapshot.route
            && *model == snapshot.model
        {
            return usage.clone();
        }
        ContextUsageState::Unknown
    }

    pub(crate) fn context_window_tokens(&self) -> Option<u32> {
        if self.loading || self.saving {
            return None;
        }
        self.selected_model()?.context_window_tokens
    }

    /// The selected model entry shared by catalog-backed composer values.
    fn selected_model(&self) -> Option<&hull_runtime::ProviderModel> {
        let (Some(source), Some(route)) = (self.selected_source_route(), self.selected_route_id())
        else {
            return None;
        };
        let model = self
            .settings
            .as_ref()?
            .route_summaries
            .iter()
            .find(|summary| &summary.id == route)
            .map(|summary| &summary.model)?;
        self.discovered_models
            .iter()
            .chain(&self.recorded_models)
            .find(|found| found.route_id == source && &found.model.id == model)
            .map(|found| &found.model)
    }

    /// Effort levels the provider catalog lists for the selected route's model.
    pub(crate) fn effort_levels(&self) -> &[String] {
        self.selected_model()
            .map_or(&[], |model| &model.supported_efforts)
    }

    /// Faster tiers the provider catalog lists for the selected route's model.
    pub(crate) fn speeds(&self) -> &[hull_runtime::ProviderSpeed] {
        self.selected_model().map_or(&[], |model| &model.speeds)
    }

    /// The selected route and the effort the seat sends there.
    pub(crate) fn effort(&self) -> Option<(hull_runtime::RouteId, Option<String>)> {
        match &self.selection.as_ref()?.current_route {
            SeatModelRouteStatus::Configured {
                route_id, effort, ..
            } => Some((route_id.clone(), effort.clone())),
            _ => None,
        }
    }

    /// The selected route and the speed the seat sends there, when there is a speed to choose.
    pub(crate) fn speed(&self) -> Option<(hull_runtime::RouteId, Option<String>)> {
        match &self.selection.as_ref()?.current_route {
            SeatModelRouteStatus::Configured {
                route_id, speed, ..
            } => (speed.is_some() || !self.speeds().is_empty())
                .then(|| (route_id.clone(), speed.clone())),
            _ => None,
        }
    }

    pub(super) fn signed_out_model_with_alternative(
        &self,
    ) -> Option<&hull_runtime::ConfiguredRouteSummary> {
        if self.loading || self.unavailable() {
            return None;
        }
        let settings = self
            .settings
            .as_ref()
            .filter(|settings| !settings.provider_config_unavailable)?;
        let route_id = self.selected_route_id()?;
        let signed_out = settings.route_summaries.iter().find(|route| {
            &route.id == route_id
                && route.oauth_provider.is_some()
                && !route.has_credential_metadata
                && !route.allows_keyless
        })?;
        settings
            .route_summaries
            .iter()
            .any(|route| {
                &route.id != route_id
                    && route.enabled
                    && (route.has_credential_metadata || route.allows_keyless)
            })
            .then_some(signed_out)
    }

    pub fn first_load_blocker(&self) -> Option<&'static str> {
        (self.loading && self.selection.is_none()).then_some("Waiting for the model to load.")
    }
}

async fn save_model_choice(
    data: RuntimeModelData,
    seat: SeatId,
    target: ModelChoiceTarget,
) -> Result<SeatModelSelection, ()> {
    let result = match target {
        ModelChoiceTarget::Configured(target) => data.request_seat_model_change(seat, target).await,
        ModelChoiceTarget::OpenSettings
        | ModelChoiceTarget::ManageDiscovered { .. }
        | ModelChoiceTarget::Refresh => {
            return Err(());
        }
    };
    result.map_err(|_| ())
}

impl Drop for ModelPicker {
    fn drop(&mut self) {
        self.cancel_reload();
    }
}

pub(crate) fn create(data: RuntimeModelData, cx: &mut gpui::App) -> Entity<ModelPicker> {
    cx.new(|_| ModelPicker::new(data))
}
