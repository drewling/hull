//! Model selection for seat chat.
use crate::toast_stack::ToastWindowExt as _;
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_kit::TestSupportExt as _;
use hull_core::SeatId;
use hull_runtime::{
    HostProviderRouteSettings, SeatModelRouteStatus, SeatModelSelection, SeatModelSelectionView,
};
use std::rc::Rc;

#[cfg(test)]
pub(crate) const LOADING_MODEL_STATUS: &str = "Checking providers…";
pub(crate) const MODEL_SELECTION_SAVED_FOR_NEXT_TURN: &str = "Saved for the next turn";
pub(crate) const MODEL_DISCOVERY_FAILED: &str = "Couldn’t load models: request failed.";
pub(crate) const NO_MODEL_SELECTED: &str = "No model selected";
use tokio_util::sync::CancellationToken;

use crate::composer_pill::{ModelChoiceTarget, ModelMenuNotice, ModelMenuState};
use crate::runtime_data::RuntimeModelData;

mod choices;
pub(crate) use choices::REMOVED_MODEL_LABEL;
mod discovery;
mod menu;
pub(super) use menu::pending_failure_message;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModelCatalogSource {
    Live,
    LastRecorded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DiscoveredModel {
    pub route_id: hull_runtime::RouteId,
    pub model: hull_runtime::ProviderModel,
    pub source: ModelCatalogSource,
}

fn has_no_configured_model(settings: Option<&HostProviderRouteSettings>) -> bool {
    settings.is_some_and(|settings| {
        !settings.provider_config_unavailable
            && settings.default_route.is_none()
            && settings.configured_routes.is_empty()
            && settings.route_summaries.is_empty()
    })
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Menu visibility, I/O progress, deferred refresh, and saved-turn feedback are independent picker states."
)]
pub(crate) struct ModelPicker {
    data: RuntimeModelData,
    seat: Option<SeatId>,
    save_cancellation: CancellationToken,
    selection: Option<SeatModelSelectionView>,
    settings: Option<HostProviderRouteSettings>,
    discovered_models: Vec<DiscoveredModel>,
    discovered_model_identities: Vec<(hull_runtime::RouteId, hull_runtime::CatalogRequestIdentity)>,
    discovery_reopen_routes: Vec<hull_runtime::RouteId>,
    discovery_cancellation: Option<CancellationToken>,
    discovery_route_cancellations: Vec<(hull_runtime::RouteId, CancellationToken)>,
    discovery_error: Option<CancellationToken>,
    discovery_retry_routes: Vec<hull_runtime::RouteId>,
    discovery_denied_routes: Vec<(hull_runtime::RouteId, hull_runtime::CatalogRequestIdentity)>,
    reload_task: Option<Task<()>>,
    pub open: bool,
    pub menu: ModelMenuState,
    loading: bool,
    saving: bool,
    include_catalog: bool,
    saved_notice_pending: bool,
    pub status: Option<String>,
    menu_notice: Option<ModelMenuNotice>,
    retry_choice: Option<Rc<ModelChoiceTarget>>,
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
            discovered_model_identities: Vec::new(),
            discovery_reopen_routes: Vec::new(),
            discovery_cancellation: None,
            discovery_route_cancellations: Vec::new(),
            discovery_error: None,
            discovery_retry_routes: Vec::new(),
            discovery_denied_routes: Vec::new(),
            reload_task: None,
            open: false,
            menu: std::rc::Rc::default(),
            loading: false,
            saving: false,
            include_catalog: false,
            saved_notice_pending: false,
            status: Some("Choose an available seat to select its model.".to_owned()),
            menu_notice: None,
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
        self.discovery_error = None;
        self.save_cancellation.cancel();
        self.save_cancellation = CancellationToken::new();
        if !self.data.same_host(&data) {
            self.discovery_denied_routes.clear();
        }
        self.data = data;
        self.seat = seat;
        self.selection = None;
        self.settings = None;
        self.discovered_models.clear();
        self.discovered_model_identities.clear();
        self.discovery_reopen_routes.clear();
        self.discovery_retry_routes.clear();
        self.open = false;
        self.saving = false;
        self.saved_notice_pending = false;
        self.menu_notice = None;
        self.retry_choice = None;
        self.reload(cx);
    }

    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if open {
            self.discovery_denied_routes.retain(|(route, identity)| {
                let changed = self
                    .data
                    .catalog_request_identity(route)
                    .ok()
                    .flatten()
                    .is_some_and(|current| current != *identity);
                if changed && !self.discovery_reopen_routes.contains(route) {
                    self.discovery_reopen_routes.push(route.clone());
                }
                !changed
            });
        }
        if !open {
            self.cancel_discovery();
            *self.menu.borrow_mut() = None;
        }
        if open
            && !self.saving
            && self.discovery_cancellation.is_none()
            && self.discovery_error.is_none()
        {
            self.reload_selection(true, None, Some(window.window_handle()), cx);
        }
        cx.notify();
    }

    pub(crate) fn dismissed_save_choice(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<Rc<ModelChoiceTarget>> {
        if self.saving || window.has_toast::<Self>(cx) {
            return None;
        }
        self.retry_choice.clone()
    }

    pub(crate) fn retry_saved_choice(
        &mut self,
        choice: Rc<ModelChoiceTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.saving
            && self
                .retry_choice
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &choice))
        {
            self.select(choice.as_ref().clone(), window, cx);
        }
    }

    pub(crate) fn provider_credentials_changed(
        &mut self,
        base_route: &hull_runtime::RouteId,
        cx: &mut Context<Self>,
    ) {
        let settings = self.data.current_route_settings().ok();
        let settings = settings.as_ref().or(self.settings.as_ref());
        let matches_route = |route: &hull_runtime::RouteId| {
            route == base_route
                || settings.is_some_and(|settings| {
                    settings.route_summaries.iter().any(|summary| {
                        &summary.id == route
                            && summary.credential_route.as_ref() == Some(base_route)
                    })
                })
        };
        if self.discovery_reopen_routes.iter().any(&matches_route) {
            self.discovery_reopen_routes
                .retain(|route| !matches_route(route));
            self.discovery_error = None;
        }
        for (route, cancellation) in &self.discovery_route_cancellations {
            if matches_route(route) {
                cancellation.cancel();
            }
        }
        let mut cleared = Vec::new();
        self.discovery_denied_routes.retain(|(route, _)| {
            let matches = matches_route(route);
            if matches {
                cleared.push(route.clone());
            }
            !matches
        });
        if self.discovery_error.is_some() {
            for route in cleared {
                if !self.discovery_retry_routes.contains(&route) {
                    self.discovery_retry_routes.push(route);
                }
            }
        }
        self.sync_open_menu(cx);
        cx.notify();
    }

    fn can_retry_discovery(&self, failure: &CancellationToken) -> bool {
        !self.discovery_retry_routes.is_empty()
            && !self.saving
            && !self.loading
            && self.discovery_cancellation.is_none()
            && self
                .discovery_error
                .as_ref()
                .is_some_and(|token| token == failure)
    }

    pub(crate) fn deactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.set_open(false, window, cx);
        } else {
            self.cancel_discovery();
        }
    }

    pub(crate) fn retry_discovery(
        &mut self,
        failure: &CancellationToken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open || !self.can_retry_discovery(failure) {
            return;
        }
        self.discovery_error = None;
        let routes = std::mem::take(&mut self.discovery_retry_routes);
        self.set_open(false, window, cx);
        self.reload_selection(true, Some(routes), Some(window.window_handle()), cx);
    }

    pub fn set_include_catalog(&mut self, include: bool) {
        self.include_catalog = include;
    }

    pub(crate) fn refresh_after_change(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_selection(false, None, None, cx);
    }

    pub fn select(
        &mut self,
        target: ModelChoiceTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match target {
            ModelChoiceTarget::RefreshSelection => {
                if !self.loading && !self.saving {
                    self.reload_selection(false, None, None, cx);
                }
                return;
            }
            ModelChoiceTarget::RetryDiscovery(failure) => {
                self.retry_discovery(&failure, window, cx);
                return;
            }
            target => target,
        };
        if (self.loading && self.retry_choice.as_deref() != Some(&target))
            || self.saving
            || matches!(
                target,
                ModelChoiceTarget::OpenSettings | ModelChoiceTarget::SignIn(_)
            )
        {
            return;
        }
        let (Some(seat), Some(_)) = (self.seat, self.selection.as_ref()) else {
            return;
        };
        self.saved_notice_pending = false;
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
        self.menu_notice = None;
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
        self.status = None;
        self.saved_notice_pending = false;
        match outcome {
            Ok(selection) => {
                self.saved_notice_pending =
                    selection.pending.is_some() && !selection.pending_failed;
                self.reload(cx);
            }
            Err(()) => {
                let retry_choice = Rc::new(retry_choice);
                self.retry_choice = Some(retry_choice.clone());
                let weak = cx.weak_entity();
                let dismiss_picker = weak.clone();
                let dismiss_choice = retry_choice.clone();
                let toast_active = Rc::new(std::cell::Cell::new(true));
                let dismiss_active = toast_active.clone();
                window.push_toast(
                    crate::toast_stack::Notice::error()
                        .id::<Self>()
                        .persistent()
                        .with_dismiss("model-picker-save-dismiss")
                        .on_dismiss(move |_, cx| {
                            dismiss_active.set(false);
                            dismiss_picker
                                .update(cx, |picker, cx| {
                                    if picker
                                        .retry_choice
                                        .as_ref()
                                        .is_some_and(|current| Rc::ptr_eq(current, &dismiss_choice))
                                    {
                                        cx.notify();
                                    }
                                })
                                .ok();
                        })
                        .content(|| {
                            div()
                                .id("model-picker-save-error")
                                .role(gpui::Role::Status)
                                .aria_label("Couldn’t change model.")
                                .text_size(px(crate::theme::BODY_SIZE))
                                .child("Couldn’t change model.")
                                .test_support()
                                .into_any_element()
                        })
                        .action(move |_, _| {
                            let weak = weak.clone();
                            let choice = retry_choice.clone();
                            let active = toast_active.clone();
                            crate::theme::toast_retry("model-picker-save-retry").on_click(
                                move |_, window, cx| {
                                    if !active.get() {
                                        return;
                                    }
                                    weak.update(cx, |picker, cx| {
                                        picker.retry_saved_choice(choice.clone(), window, cx)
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

    pub fn turn_started(&mut self, cx: &mut Context<Self>) {
        let saved_notice_pending = self.saved_notice_pending;
        self.saved_notice_pending = false;
        if self.status.as_deref() == Some(MODEL_SELECTION_SAVED_FOR_NEXT_TURN) {
            self.status = None;
            cx.notify();
        } else if saved_notice_pending {
            cx.notify();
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

    pub(crate) fn selected_route_id(&self) -> Option<&hull_runtime::RouteId> {
        let view = self.selection.as_ref()?;
        let pending = view.selection.pending.is_some() && !view.selection.pending_failed;
        let status = if pending {
            view.pending_route.as_ref().unwrap_or(&view.current_route)
        } else {
            &view.current_route
        };
        match status {
            SeatModelRouteStatus::Configured { route_id, .. } => Some(route_id),
            _ => None,
        }
    }

    pub(crate) fn selected_efforts(&self) -> &[String] {
        let Some(settings) = &self.settings else {
            return &[];
        };
        let Some(route) = self.selected_route_id().and_then(|id| {
            settings
                .route_summaries
                .iter()
                .find(|route| &route.id == id)
        }) else {
            return &[];
        };
        let source = route.credential_route.as_ref().unwrap_or(&route.id);
        self.discovered_models
            .iter()
            .find(|model| {
                (&model.route_id == source || model.route_id == route.id)
                    && model.model.id == route.model
            })
            .map_or(&[], |model| model.model.supported_efforts.as_slice())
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

    pub(super) fn signed_out_model_with_alternative(
        &self,
    ) -> Option<&hull_runtime::ConfiguredRouteSummary> {
        if self.loading || self.menu_notice.is_some() {
            return None;
        }
        let selection = self.selection.as_ref()?;
        let settings = self
            .settings
            .as_ref()
            .filter(|settings| !settings.provider_config_unavailable)?;
        let route_id = self.selected_route_id().or_else(|| {
            (selection.selection.current.is_none() && selection.selection.pending.is_none())
                .then_some(settings.default_route.as_ref())
                .flatten()
        })?;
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
    let revision = data
        .seat_model_selection(seat)
        .await
        .map_err(|_| ())?
        .selection
        .revision;
    let result = match target {
        ModelChoiceTarget::Configured(target) => {
            data.request_seat_model_change(seat, revision, target).await
        }
        ModelChoiceTarget::Catalog {
            source_route,
            model,
        } => {
            data.request_catalog_model_change(hull_runtime::CatalogModelRequest {
                project: data.project(),
                seat,
                expected_revision: revision,
                source_route,
                model,
            })
            .await
        }
        ModelChoiceTarget::OpenSettings
        | ModelChoiceTarget::SignIn(_)
        | ModelChoiceTarget::RefreshSelection
        | ModelChoiceTarget::RetryDiscovery(_) => {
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

#[cfg(test)]
mod tests;
