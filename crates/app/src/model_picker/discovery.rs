use std::{
    future::Future,
    time::{Duration, Instant},
};

use gpui::{AsyncApp, Context, WeakEntity};
use hull_core::SeatId;
use hull_runtime::{HostProviderRouteSettings, RouteId, SeatModelSelectionView};
use tokio_util::sync::CancellationToken;

use super::{MODEL_DISCOVERY_CHECKING, ModelPicker};
use crate::runtime_data::RuntimeModelData;

#[cfg(test)]
mod tests;

/// Overall budget for listing every connected route before the picker reports a timeout.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

struct ReloadRequest {
    data: RuntimeModelData,
    seat: SeatId,
    generation: u64,
    inspect_credentials: bool,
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
    pub(super) fn reload_selection(&mut self, inspect_credentials: bool, cx: &mut Context<Self>) {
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
        self.status = Some(super::LOADING_MODEL_STATUS.to_owned());
        self.error = None;
        self.sync_open_menu(cx);
        let settings = self.data.model_route_settings();
        self.settings = settings.as_ref().ok().cloned();
        let discovery_routes: Vec<RouteId> = settings
            .as_ref()
            .ok()
            .filter(|_| inspect_credentials)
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
            generation: self.generation,
            inspect_credentials,
            discovery_routes,
            request_cancellation: discovery_cancellation.child_token(),
            discovery_cancellation,
        };
        cx.spawn(async move |this, cx| {
            run_reload(this, cx, request, settings).await;
        })
        .detach();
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
    let observation_target = this
        .update(cx, |this, cx| {
            update_selection(this, &request, selection, settings, cx)
        })
        .ok()
        .flatten();
    if !request.discovery_routes.is_empty() && observation_target.is_some() {
        let (models, result) = discover_models(&request, cx).await;
        if request.discovery_cancellation.is_cancelled() {
            return;
        }
        let status = discovery_status(result);
        this.update(cx, |this, cx| {
            update_discovered_models(this, &request, models, status, cx);
        })
        .ok();
    }
    if request.discovery_cancellation.is_cancelled() {
        return;
    }
    if let Some((selection, settings)) = observation_target {
        let notice = observe_credentials(&request, &selection, &settings, cx).await;
        this.update(cx, |this, cx| {
            if this.generation != request.generation {
                return;
            }
            this.credential_notice = Some(notice);
            this.sync_open_menu(cx);
            cx.notify();
        })
        .ok();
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
) -> Option<(SeatModelSelectionView, HostProviderRouteSettings)> {
    if this.generation != request.generation {
        return None;
    }
    this.loading = false;
    let observation_target = match (selection, settings) {
        (Ok(selection), Ok(settings)) => {
            if selection.selection.pending_failed {
                this.saved_notice_pending = false;
            }
            this.selection = Some(selection.clone());
            this.settings = Some(settings.clone());
            this.status = None;
            this.error = None;
            request.inspect_credentials.then_some((selection, settings))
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
    if request.inspect_credentials
        && this.open
        && !request.discovery_cancellation.is_cancelled()
        && !request.discovery_routes.is_empty()
        && observation_target.is_some()
    {
        this.status = Some(MODEL_DISCOVERY_CHECKING.to_owned());
    }
    this.sync_open_menu(cx);
    cx.notify();
    observation_target
}

/// Lists each route's models in turn, with each wait bounded by `budget`. Models from routes that
/// finished before the budget ran out are kept, so a timeout reports incomplete discovery instead
/// of discarding what already succeeded. The result is `Ok(failed)` when every route finished, or
/// `Err(())` when the budget ended the listing early.
async fn list_routes_until<L, LFut, Budget, BudgetFut, Cancelled>(
    routes: &[RouteId],
    mut list_route: L,
    mut budget: Budget,
    cancelled: Cancelled,
) -> (Vec<(RouteId, String)>, Result<bool, ()>)
where
    L: FnMut(RouteId) -> LFut,
    LFut: Future<Output = Result<Vec<String>, String>>,
    Budget: FnMut() -> BudgetFut,
    BudgetFut: Future<Output = ()>,
    Cancelled: Fn() -> bool,
{
    let mut discovered = Vec::new();
    let mut failed = false;
    for route in routes {
        if cancelled() {
            return (discovered, Ok(failed));
        }
        match complete_before_timeout(list_route(route.clone()), budget()).await {
            Ok(Ok(models)) => {
                discovered.extend(models.into_iter().map(|model| (route.clone(), model)));
            }
            Ok(Err(_)) => failed = true,
            Err(()) => return (discovered, Err(())),
        }
    }
    (discovered, Ok(failed))
}

async fn discover_models(
    request: &ReloadRequest,
    cx: &mut AsyncApp,
) -> (Vec<(RouteId, String)>, Result<bool, ()>) {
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
    if this.generation != request.generation || request.discovery_cancellation.is_cancelled() {
        return;
    }
    this.discovered_models = models;
    this.status = status.map(str::to_owned);
    this.sync_open_menu(cx);
    cx.notify();
}

async fn observe_credentials(
    request: &ReloadRequest,
    selection: &SeatModelSelectionView,
    settings: &HostProviderRouteSettings,
    cx: &mut AsyncApp,
) -> String {
    let observation = complete_before_timeout(
        request.data.observe_seat_model_credentials(request.seat),
        cx.background_executor().timer(Duration::from_secs(10)),
    )
    .await;
    match observation {
        Ok(observation) => super::credentials::notice(observation.as_ref(), selection, settings),
        Err(()) => "Local session: Unknown (lookup timed out)".to_owned(),
    }
}

pub(super) fn discovery_status(result: Result<bool, ()>) -> Option<&'static str> {
    match result {
        Ok(true) => Some(super::MODEL_DISCOVERY_FAILED),
        Ok(false) => None,
        Err(()) => Some(super::MODEL_DISCOVERY_TIMED_OUT),
    }
}
