use std::{
    future::Future,
    time::{Duration, Instant},
};

use gpui::{AsyncApp, Context, WeakEntity};
use hull_core::SeatId;
use hull_runtime::{
    HostProviderRouteSettings, RouteId, RouteModelDiscovery, SeatModelSelectionView,
};
use tokio_util::sync::CancellationToken;

use super::{LOADING_MODEL_STATUS, ModelMenuNotice, ModelPicker, pending_failure_message};
use crate::runtime_data::RuntimeModelData;

#[cfg(test)]
mod tests;

/// Overall budget for listing every connected route before the picker reports a timeout.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

struct ReloadRequest {
    data: RuntimeModelData,
    seat: SeatId,
    discover_models: bool,
    discovery_routes: Vec<RouteId>,
    discovery_cancellation: CancellationToken,
    request_cancellation: CancellationToken,
}

pub(super) async fn complete_before_timeout<F, T, Timer>(future: F, timer: Timer) -> Result<T, ()>
where
    F: Future<Output = T>,
    Timer: Future<Output = ()>,
{
    tokio::select! {
        result = future => Ok(result),
        () = timer => Err(()),
    }
}

impl ModelPicker {
    pub(super) fn reload_selection(&mut self, discover_models: bool, cx: &mut Context<Self>) {
        if self.unsettled_write {
            return;
        }
        self.cancel_reload();
        if discover_models {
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
        self.loading = true;
        self.status = Some(super::LOADING_MODEL_STATUS.to_owned());
        self.menu_notice = None;
        self.sync_open_menu(cx);
        let settings = self.data.model_route_settings();
        self.settings = settings.as_ref().ok().cloned();
        let discovery_routes: Vec<RouteId> = settings
            .as_ref()
            .ok()
            .filter(|_| discover_models)
            .map(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
                    .map(|route| route.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let discovery_cancellation = CancellationToken::new();
        if !discovery_routes.is_empty() {
            self.discovery_cancellation = Some(discovery_cancellation.clone());
        }
        let request = ReloadRequest {
            data: self.data.clone(),
            seat,
            discover_models,
            discovery_routes,
            request_cancellation: discovery_cancellation.child_token(),
            discovery_cancellation,
        };
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            run_reload(this, cx, request, settings).await;
        }));
    }

    pub(super) fn cancel_reload(&mut self) {
        self.cancel_discovery();
        drop(self.reload_task.take());
    }

    pub(super) fn cancel_discovery(&mut self) {
        if let Some(cancellation) = self.discovery_cancellation.take() {
            cancellation.cancel();
        }
    }
}

async fn run_reload(
    this: WeakEntity<ModelPicker>,
    cx: &mut AsyncApp,
    request: ReloadRequest,
    settings: Result<HostProviderRouteSettings, String>,
) {
    let selection = load_selection(&request.data, request.seat, cx).await;
    let selection_loaded = this
        .update(cx, |this, cx| {
            update_selection(this, &request, selection, settings, cx)
        })
        .ok()
        .is_some_and(|loaded| loaded);
    if request.discover_models && selection_loaded && !request.discovery_routes.is_empty() {
        let (models, result) = discover_models(&request, cx).await;
        if !request.discovery_cancellation.is_cancelled() {
            let status = discovery_status(result);
            this.update(cx, |this, cx| {
                update_discovered_models(this, &request, models, status, cx);
            })
            .ok();
        }
    }
}

async fn load_selection(
    data: &RuntimeModelData,
    seat: SeatId,
    cx: &mut AsyncApp,
) -> Result<SeatModelSelectionView, String> {
    match complete_before_timeout(
        data.seat_model_selection(seat),
        cx.background_executor().timer(Duration::from_secs(10)),
    )
    .await
    {
        Ok(selection) => selection,
        Err(()) => Err("Could not load the saved model selection. Try again.".to_owned()),
    }
}

fn update_selection(
    this: &mut ModelPicker,
    request: &ReloadRequest,
    selection: Result<SeatModelSelectionView, String>,
    settings: Result<HostProviderRouteSettings, String>,
    cx: &mut Context<ModelPicker>,
) -> bool {
    this.loading = false;
    let selection_loaded = match (selection, settings) {
        (Ok(selection), settings) => install_selection(this, &selection, settings),
        (Err(_), Ok(_)) if this.confirmed_write.is_some() => {
            this.selection = None;
            this.settings = None;
            set_saved_details_unavailable(this);
            false
        }
        (Err(_), Err(_)) if this.confirmed_write.is_some() => {
            this.selection = None;
            this.settings = None;
            set_saved_details_unavailable(this);
            false
        }
        (Err(_), Ok(settings)) => {
            this.selection = None;
            this.settings = Some(settings);
            this.menu_notice = Some(this.selection_unavailable_notice());
            this.status = None;
            false
        }
        (Err(_), Err(_)) => {
            this.selection = None;
            this.settings = None;
            this.menu_notice = Some(ModelMenuNotice::SelectionUnavailableNoRoutes);
            this.status = None;
            false
        }
    };
    if request.discover_models
        && this.open
        && !request.discovery_cancellation.is_cancelled()
        && !request.discovery_routes.is_empty()
        && selection_loaded
    {
        this.status = Some(LOADING_MODEL_STATUS.to_owned());
    }
    this.sync_open_menu(cx);
    cx.notify();
    selection_loaded
}

fn install_selection(
    this: &mut ModelPicker,
    selection: &SeatModelSelectionView,
    settings: Result<HostProviderRouteSettings, String>,
) -> bool {
    let route_settings = selection.route_settings.clone().or_else(|| settings.ok());
    this.selection = Some(selection.clone());
    this.settings = route_settings.clone();
    this.confirmed_write = None;
    this.status = None;
    this.saved_notice_pending &=
        selection.selection.pending.is_some() && !selection.selection.pending_failed;
    if selection.selection.pending_failed {
        this.saved_notice_pending = false;
        this.menu_notice = Some(ModelMenuNotice::PendingModelFailed(Some(
            pending_failure_message(selection),
        )));
        false
    } else if route_settings.is_none() {
        this.menu_notice = Some(ModelMenuNotice::ModelDetailsUnavailable);
        false
    } else {
        this.menu_notice = None;
        true
    }
}

fn set_saved_details_unavailable(this: &mut ModelPicker) {
    let next_turn = this.saved_notice_pending
        && this
            .confirmed_write
            .as_ref()
            .is_some_and(|selection| selection.pending.is_some() && !selection.pending_failed);
    this.menu_notice = Some(ModelMenuNotice::SavedDetailsUnavailable { next_turn });
    this.status = Some(if next_turn {
        "Saved for the next turn · details unavailable".to_owned()
    } else {
        "Model saved · details unavailable".to_owned()
    });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DiscoveryStatus {
    Complete,
    Incomplete,
    Failed,
}

/// Lists each route in turn, keeping models from completed routes if the shared budget expires.
/// Provider failures are reduced to a safe aggregate status; their details never reach the UI.
async fn list_routes_until<L, LFut, Budget, BudgetFut, Cancelled>(
    routes: &[RouteId],
    mut list_route: L,
    mut budget: Budget,
    cancelled: Cancelled,
) -> (Vec<(RouteId, String)>, Result<DiscoveryStatus, ()>)
where
    L: FnMut(RouteId) -> LFut,
    LFut: Future<Output = Result<RouteModelDiscovery, String>>,
    Budget: FnMut() -> BudgetFut,
    BudgetFut: Future<Output = ()>,
    Cancelled: Fn() -> bool,
{
    let mut discovered = Vec::new();
    let mut status = DiscoveryStatus::Complete;
    for route in routes {
        if cancelled() {
            return (discovered, Ok(status));
        }
        match complete_before_timeout(list_route(route.clone()), budget()).await {
            Ok(Ok(RouteModelDiscovery::Complete { model_ids })) => {
                discovered.extend(model_ids.into_iter().map(|model| (route.clone(), model)));
            }
            Ok(Ok(RouteModelDiscovery::Incomplete { model_ids })) => {
                discovered.extend(model_ids.into_iter().map(|model| (route.clone(), model)));
                if status == DiscoveryStatus::Complete {
                    status = DiscoveryStatus::Incomplete;
                }
            }
            Ok(Ok(RouteModelDiscovery::Failed { .. })) | Ok(Err(_)) => {
                status = DiscoveryStatus::Failed;
            }
            Err(()) => return (discovered, Err(())),
        }
    }
    (discovered, Ok(status))
}

async fn discover_models(
    request: &ReloadRequest,
    cx: &mut AsyncApp,
) -> (Vec<(RouteId, String)>, Result<DiscoveryStatus, ()>) {
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    let listed = list_routes_until(
        &request.discovery_routes,
        |route| {
            request
                .data
                .discover_route_models(route, request.request_cancellation.child_token())
        },
        || {
            cx.background_executor()
                .timer(deadline.saturating_duration_since(Instant::now()))
        },
        || request.discovery_cancellation.is_cancelled(),
    )
    .await;
    if listed.1.is_err() {
        request.request_cancellation.cancel();
    }
    listed
}

fn update_discovered_models(
    this: &mut ModelPicker,
    request: &ReloadRequest,
    models: Vec<(RouteId, String)>,
    status: Option<&'static str>,
    cx: &mut Context<ModelPicker>,
) {
    if request.discovery_cancellation.is_cancelled() {
        return;
    }
    this.discovered_models = models;
    this.status = status.map(str::to_owned);
    this.sync_open_menu(cx);
    cx.notify();
}

pub(super) fn discovery_status(result: Result<DiscoveryStatus, ()>) -> Option<&'static str> {
    match result {
        Ok(DiscoveryStatus::Complete) => None,
        Ok(DiscoveryStatus::Incomplete) => Some(super::MODEL_DISCOVERY_INCOMPLETE),
        Ok(DiscoveryStatus::Failed) => Some(super::MODEL_DISCOVERY_FAILED),
        Err(()) => Some(super::MODEL_DISCOVERY_TIMED_OUT),
    }
}
