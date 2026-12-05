use std::{
    future::Future,
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, AppContext, AsyncApp, Context, WeakEntity, Window};
use hull_core::SeatId;
use hull_runtime::{
    HostProviderRouteSettings, RouteId, RouteModelDiscovery, SeatModelSelectionView,
};
use tokio_util::sync::CancellationToken;

use super::{ModelMenuNotice, ModelPicker, pending_failure_message};
use crate::runtime_data::RuntimeModelData;

#[cfg(test)]
mod tests;

/// Overall budget for listing every connected route before the picker reports a timeout.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
enum RouteDiscoveryDenial {
    Provider,
    Credential,
}

type CatalogDiscoveryAttempt = (
    RouteId,
    hull_runtime::CatalogRequestIdentity,
    Option<RouteDiscoveryDenial>,
);

struct ReloadRequest {
    data: RuntimeModelData,
    seat: SeatId,
    discover_models: bool,
    discovery_routes: Vec<RouteId>,
    route_cancellations: Vec<(RouteId, CancellationToken)>,
    discovery_cancellation: CancellationToken,
    request_cancellation: CancellationToken,
    window: Option<AnyWindowHandle>,
}

impl ModelPicker {
    pub(super) fn reload_selection(
        &mut self,
        discover_models: bool,
        retry_routes: Option<Vec<RouteId>>,
        window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        self.cancel_reload();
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
        self.menu_notice = None;
        self.invalidate_changed_catalogs();
        let settings = self.data.current_route_settings();
        self.settings = settings.as_ref().ok().cloned();
        let discovery_routes: Vec<RouteId> = settings
            .as_ref()
            .ok()
            .filter(|_| discover_models)
            .map(|settings| {
                let mut routes: Vec<_> = settings
                    .route_summaries
                    .iter()
                    .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
                    .collect();
                routes.sort_by_key(|route| route.oauth_provider.is_none());
                routes.into_iter().map(|route| route.id.clone()).collect()
            })
            .unwrap_or_default();
        let discovery_routes: Vec<RouteId> = discovery_routes
            .into_iter()
            .filter(|route| {
                let Some(current) = self.data.catalog_request_identity(route).ok().flatten() else {
                    return false;
                };
                self.discovery_denied_routes
                    .iter()
                    .all(|(denied, identity)| denied != route || current != *identity)
            })
            .filter(|route| {
                retry_routes
                    .as_ref()
                    .is_none_or(|retry| retry.contains(route))
            })
            .collect();
        let discovery_cancellation = CancellationToken::new();
        let route_cancellations = discovery_routes
            .iter()
            .map(|route| (route.clone(), discovery_cancellation.child_token()))
            .collect::<Vec<_>>();
        if !discovery_routes.is_empty() {
            self.discovery_cancellation = Some(discovery_cancellation.clone());
            self.discovery_route_cancellations = route_cancellations.clone();
        }
        self.sync_open_menu(cx);
        let request = ReloadRequest {
            data: self.data.clone(),
            seat,
            discover_models,
            discovery_routes,
            route_cancellations,
            request_cancellation: discovery_cancellation.child_token(),
            discovery_cancellation,
            window,
        };
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            run_reload(this, cx, request, settings).await;
        }));
    }

    fn invalidate_changed_catalogs(&mut self) {
        self.discovered_model_identities
            .retain(|(route, previous)| {
                let changed = self
                    .data
                    .catalog_request_identity(route)
                    .ok()
                    .flatten()
                    .is_some_and(|current| current != *previous);
                if changed {
                    self.discovered_models
                        .retain(|model| &model.route_id != route);
                }
                !changed
            });
    }

    pub(super) fn cancel_reload(&mut self) {
        self.cancel_discovery();
        drop(self.reload_task.take());
    }

    pub(super) fn cancel_discovery(&mut self) {
        self.discovery_route_cancellations.clear();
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
    let selection = request.data.seat_model_selection(request.seat).await;
    let selection_loaded = this
        .update(cx, |this, cx| {
            update_selection(this, selection, settings, cx)
        })
        .ok()
        .is_some_and(|loaded| loaded);
    if request.discover_models && selection_loaded && !request.discovery_routes.is_empty() {
        let cached = load_cached_models(&request).await;
        if !cached.is_empty() && !request.discovery_cancellation.is_cancelled() {
            this.update(cx, |this, cx| update_cached_models(this, cached, cx))
                .ok();
        }
        let ((models, result, retry_routes, completed_routes, denied_routes), refusals) =
            discover_models(&request, cx).await;
        if !request.discovery_cancellation.is_cancelled() {
            if let Some(handle) = request.window {
                cx.update_window(handle, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        update_discovered_models(
                            this,
                            &request,
                            (
                                models,
                                result,
                                retry_routes,
                                completed_routes,
                                denied_routes,
                            ),
                            refusals,
                            Some(window),
                            cx,
                        );
                    })
                    .ok();
                })
                .ok();
            } else {
                this.update(cx, |this, cx| {
                    update_discovered_models(
                        this,
                        &request,
                        (
                            models,
                            result,
                            retry_routes,
                            completed_routes,
                            denied_routes,
                        ),
                        refusals,
                        None,
                        cx,
                    );
                })
                .ok();
            }
        }
    }
}

async fn load_cached_models(request: &ReloadRequest) -> Vec<super::DiscoveredModel> {
    let mut discovered = Vec::new();
    for route in &request.discovery_routes {
        if request.discovery_cancellation.is_cancelled() {
            break;
        }
        let Ok(Some(cached)) = request.data.cached_route_models(route.clone()).await else {
            continue;
        };
        let Some(identity) = cached.identity.as_ref() else {
            continue;
        };
        if !cached.cached
            || request
                .data
                .catalog_request_identity(route)
                .ok()
                .flatten()
                .as_ref()
                != Some(identity)
        {
            continue;
        }
        let source = if cached.built_in {
            super::ModelCatalogSource::BuiltIn
        } else {
            super::ModelCatalogSource::LastRecorded
        };
        let models = match cached.outcome {
            RouteModelDiscovery::Complete { models }
            | RouteModelDiscovery::Incomplete { models } => models,
            RouteModelDiscovery::Failed { .. } => continue,
        };
        discovered.extend(models.into_iter().map(|model| super::DiscoveredModel {
            route_id: route.clone(),
            model,
            source,
        }));
    }
    discovered
}

fn update_cached_models(
    this: &mut ModelPicker,
    models: Vec<super::DiscoveredModel>,
    cx: &mut Context<ModelPicker>,
) {
    let mut routes = Vec::new();
    for model in &models {
        if !routes.contains(&model.route_id) {
            routes.push(model.route_id.clone());
        }
    }
    for route in routes {
        let Some(identity) = this.data.catalog_request_identity(&route).ok().flatten() else {
            continue;
        };
        if this.discovered_models.iter().any(|model| {
            model.route_id == route && model.source != super::ModelCatalogSource::LastRecorded
        }) {
            continue;
        }
        this.discovered_model_identities
            .retain(|(id, _)| id != &route);
        this.discovered_model_identities
            .push((route.clone(), identity));
        this.discovered_models
            .retain(|model| model.route_id != route);
        this.discovered_models.extend(
            models
                .iter()
                .filter(|model| model.route_id == route)
                .cloned(),
        );
    }
    this.sync_open_menu(cx);
    cx.notify();
}

fn update_selection(
    this: &mut ModelPicker,
    selection: Result<SeatModelSelectionView, String>,
    settings: Result<HostProviderRouteSettings, String>,
    cx: &mut Context<ModelPicker>,
) -> bool {
    this.loading = false;
    let selection_loaded = match (selection, settings) {
        (Ok(selection), settings) => install_selection(this, &selection, settings),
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
    if !selection_loaded {
        this.cancel_discovery();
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
    this.status = None;
    this.saved_notice_pending &=
        selection.selection.pending.is_some() && !selection.selection.pending_failed;
    if this.saved_notice_pending {
        this.status = Some(super::MODEL_SELECTION_SAVED_FOR_NEXT_TURN.to_owned());
    }
    if selection.selection.pending_failed {
        this.saved_notice_pending = false;
        this.menu_notice = Some(ModelMenuNotice::PendingModelFailed(Some(
            pending_failure_message(selection),
        )));
        route_settings.is_some()
    } else if route_settings.is_none() {
        this.menu_notice = Some(ModelMenuNotice::ModelDetailsUnavailable);
        false
    } else {
        this.menu_notice = None;
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DiscoveryStatus {
    Complete,
    Incomplete,
    Failed,
}

type DiscoveryResult = (
    Vec<super::DiscoveredModel>,
    Result<DiscoveryStatus, ()>,
    Vec<RouteId>,
    Vec<RouteId>,
    Vec<RouteId>,
);

/// Lists each route in turn, keeping models from completed routes if the shared budget expires.
/// Provider failures are reduced to a safe aggregate status; their details never reach the UI.
async fn list_routes_until<L, LFut, Budget, BudgetFut, Cancelled>(
    routes: &[RouteId],
    mut list_route: L,
    mut budget: Budget,
    cancelled: Cancelled,
) -> DiscoveryResult
where
    L: FnMut(RouteId) -> LFut,
    LFut: Future<Output = Result<hull_runtime::IdentifiedRouteModelDiscovery, String>>,
    Budget: FnMut() -> BudgetFut,
    BudgetFut: Future<Output = ()>,
    Cancelled: Fn() -> bool,
{
    let mut discovered = Vec::new();
    let mut status = DiscoveryStatus::Complete;
    let mut retry_routes = Vec::new();
    let mut completed_routes = Vec::new();
    let mut denied_routes = Vec::new();
    for (index, route) in routes.iter().enumerate() {
        if cancelled() {
            return (
                discovered,
                Ok(status),
                retry_routes,
                completed_routes,
                denied_routes,
            );
        }
        let result = tokio::select! {
            result = list_route(route.clone()) => Ok(result),
            () = budget() => Err(()),
        };
        match result {
            Ok(Ok(identified)) => {
                if identified.credential_denied {
                    denied_routes.push(route.clone());
                    status = DiscoveryStatus::Failed;
                    continue;
                }
                let source = if identified.built_in {
                    super::ModelCatalogSource::BuiltIn
                } else if identified.cached {
                    super::ModelCatalogSource::LastRecorded
                } else {
                    super::ModelCatalogSource::Live
                };
                match identified.outcome {
                    RouteModelDiscovery::Complete { models } => {
                        completed_routes.push(route.clone());
                        discovered.extend(models.into_iter().map(|model| super::DiscoveredModel {
                            route_id: route.clone(),
                            model,
                            source,
                        }));
                    }
                    RouteModelDiscovery::Incomplete { models } => {
                        if !identified.refused && (models.is_empty() || identified.built_in) {
                            retry_routes.push(route.clone());
                        }
                        if !models.is_empty() {
                            completed_routes.push(route.clone());
                        }
                        if identified.refused && models.is_empty() {
                            denied_routes.push(route.clone());
                        }
                        discovered.extend(models.into_iter().map(|model| super::DiscoveredModel {
                            route_id: route.clone(),
                            model,
                            source,
                        }));
                        if status == DiscoveryStatus::Complete {
                            status = DiscoveryStatus::Incomplete;
                        }
                    }
                    RouteModelDiscovery::Failed { retryable, .. } => {
                        if retryable {
                            retry_routes.push(route.clone());
                        } else {
                            denied_routes.push(route.clone());
                        }
                        status = DiscoveryStatus::Failed;
                    }
                }
            }
            Ok(Err(_)) => {
                retry_routes.push(route.clone());
                status = DiscoveryStatus::Failed;
            }
            Err(()) => {
                retry_routes.extend(routes.iter().skip(index).cloned());
                return (
                    discovered,
                    Err(()),
                    retry_routes,
                    completed_routes,
                    denied_routes,
                );
            }
        }
    }
    (
        discovered,
        Ok(status),
        retry_routes,
        completed_routes,
        denied_routes,
    )
}

async fn discover_models(
    request: &ReloadRequest,
    cx: &mut AsyncApp,
) -> (DiscoveryResult, Vec<CatalogDiscoveryAttempt>) {
    #[cfg(feature = "offscreen-capture")]
    if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
        && std::env::var("HULL_CAPTURE_COMPLETE_MODEL_CATALOG").as_deref() == Ok("1")
        && request
            .data
            .data_dir()
            .is_some_and(crate::offscreen_capture::is_marked_scratch)
    {
        let models = request
            .discovery_routes
            .iter()
            .map(|route| super::DiscoveredModel {
                route_id: route.clone(),
                model: hull_runtime::ProviderModel {
                    supported_efforts: Vec::new(),
                    id: "claude-haiku-4-5".to_owned(),
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                },
                source: super::ModelCatalogSource::Live,
            })
            .collect();
        return (
            (
                models,
                Ok(DiscoveryStatus::Complete),
                Vec::new(),
                request.discovery_routes.clone(),
                Vec::new(),
            ),
            Vec::new(),
        );
    }
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    let denials = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let listed = list_routes_until(
        &request.discovery_routes,
        |route| {
            let cancellation = request
                .route_cancellations
                .iter()
                .find(|(id, _)| id == &route)
                .map(|(_, cancellation)| cancellation.clone())
                .unwrap_or_else(|| {
                    let cancellation = CancellationToken::new();
                    cancellation.cancel();
                    cancellation
                });
            let data = request.data.clone();
            let denials = denials.clone();
            async move {
                let result = data
                    .discover_route_models(route.clone(), cancellation)
                    .await?;
                let current = data.catalog_request_identity(&route)?;
                if result.identity.is_none() || result.identity != current {
                    return Ok(hull_runtime::IdentifiedRouteModelDiscovery {
                        identity: current.clone(),
                        outcome: RouteModelDiscovery::Failed {
                            reason: "Provider settings changed.".to_owned(),
                            retryable: current.is_some(),
                        },
                        built_in: false,
                        cached: false,
                        authentication_required: false,
                        credential_denied: false,
                        refused: false,
                    });
                }
                if let Some(identity) = result.identity.clone() {
                    let denial = if result.credential_denied {
                        Some(RouteDiscoveryDenial::Credential)
                    } else if result.refused {
                        Some(RouteDiscoveryDenial::Provider)
                    } else {
                        None
                    };
                    denials.borrow_mut().push((route.clone(), identity, denial));
                }
                if !result.built_in
                    && !result.cached
                    && !result.refused
                    && !result.credential_denied
                    && matches!(
                        result.outcome,
                        RouteModelDiscovery::Complete { .. }
                            | RouteModelDiscovery::Incomplete { .. }
                    )
                {
                    // A disk-cache failure must not discard a live provider response.
                    drop(data.cache_route_models(route, &result).await);
                }
                Ok(result)
            }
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
        for (route, cancellation) in &request.route_cancellations {
            if listed.2.contains(route) {
                cancellation.cancel();
            }
        }
    }
    let denials = denials.borrow().clone();
    (listed, denials)
}

fn update_discovered_models(
    this: &mut ModelPicker,
    request: &ReloadRequest,
    (mut models, result, mut retry_routes, mut completed_routes, denied_routes): DiscoveryResult,
    mut denials: Vec<CatalogDiscoveryAttempt>,
    _error_window: Option<&mut Window>,
    cx: &mut Context<ModelPicker>,
) {
    if request.discovery_cancellation.is_cancelled() {
        return;
    }
    this.discovery_cancellation = None;
    this.discovery_route_cancellations.clear();
    this.invalidate_changed_catalogs();
    for route in &this.discovery_retry_routes {
        if !request.discovery_routes.contains(route) && !retry_routes.contains(route) {
            retry_routes.push(route.clone());
        }
    }
    for (route, cancellation) in &request.route_cancellations {
        if cancellation.is_cancelled() {
            models.retain(|model| &model.route_id != route);
            completed_routes.retain(|id| id != route);
            denials.retain(|(id, _, _)| id != route);
            if !retry_routes.contains(route) {
                retry_routes.push(route.clone());
            }
        }
    }
    let denied_identities: Vec<RouteId> = denials
        .iter()
        .filter(|(route, identity, denial)| {
            denial.is_some()
                && this
                    .data
                    .catalog_request_identity(route)
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(identity)
        })
        .map(|(route, _, _)| route.clone())
        .collect();
    this.discovery_reopen_routes = denied_routes
        .into_iter()
        .filter(|route| !denied_identities.contains(route))
        .filter(|route| {
            this.data
                .catalog_request_identity(route)
                .ok()
                .flatten()
                .is_some()
        })
        .collect();
    let mut provider_denied = false;
    let mut credential_denied = false;
    let mut credential_denied_routes = Vec::new();
    for (route, identity, denial) in denials {
        let current = this.data.catalog_request_identity(&route).ok().flatten();
        if current.as_ref() != Some(&identity) {
            models.retain(|model| model.route_id != route);
            completed_routes.retain(|id| id != &route);
            retry_routes.retain(|id| id != &route);
            if current.is_some() {
                retry_routes.push(route.clone());
            }
        } else {
            provider_denied |= matches!(denial, Some(RouteDiscoveryDenial::Provider));
            credential_denied |= matches!(denial, Some(RouteDiscoveryDenial::Credential));
            if matches!(denial, Some(RouteDiscoveryDenial::Credential)) {
                credential_denied_routes.push(route.clone());
            }
            if models.iter().any(|model| model.route_id == route)
                || completed_routes.contains(&route)
            {
                this.discovered_model_identities
                    .retain(|(id, _)| id != &route);
                this.discovered_model_identities
                    .push((route.clone(), identity.clone()));
            }
            this.discovery_denied_routes
                .retain(|(id, previous)| id != &route || previous == &identity);
            if denial.is_some()
                && !this
                    .discovery_denied_routes
                    .iter()
                    .any(|(id, _)| id == &route)
            {
                this.discovery_denied_routes.push((route, identity));
            }
        }
    }
    let live_incomplete = matches!(result, Ok(DiscoveryStatus::Incomplete))
        && models
            .iter()
            .any(|model| model.source == super::ModelCatalogSource::Live);
    let fallback_routes: Vec<_> = models
        .iter()
        .filter(|model| model.source == super::ModelCatalogSource::BuiltIn)
        .map(|model| model.route_id.clone())
        .collect();
    for route in fallback_routes {
        if this.discovered_models.iter().any(|model| {
            model.route_id == route && model.source != super::ModelCatalogSource::BuiltIn
        }) {
            models.retain(|model| model.route_id != route);
            completed_routes.retain(|completed| completed != &route);
        }
    }
    this.discovered_models.retain(|model| {
        let route = &model.route_id;
        !completed_routes.contains(route)
            && !(credential_denied_routes.contains(route)
                && model.source == super::ModelCatalogSource::BuiltIn)
            && !models
                .iter()
                .any(|discovered| &discovered.route_id == route)
            && this.settings.as_ref().is_none_or(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|summary| &summary.id == route)
            })
    });
    this.discovered_models.extend(models);
    this.discovery_retry_routes = retry_routes;
    this.discovery_error = (!this.discovery_retry_routes.is_empty()
        || !this.discovery_reopen_routes.is_empty())
    .then(|| request.discovery_cancellation.clone());
    let choices = this.choices();
    let builtin_visible = choices.iter().any(|choice| {
        choice
            .tags
            .contains(&crate::composer_pill::ModelTag::BuiltIn)
    });
    if !this.saved_notice_pending {
        this.status = if credential_denied {
            Some("macOS denied access to a saved provider credential.".to_owned())
        } else if builtin_visible && provider_denied {
            Some("Access denied · Built-in models".to_owned())
        } else if builtin_visible {
            Some("Fetch failed · Built-in models".to_owned())
        } else if provider_denied {
            Some("Provider access was denied. Check its connection in Settings.".to_owned())
        } else if live_incomplete {
            Some("This endpoint did not confirm the model list is complete.".to_owned())
        } else if matches!(result, Ok(DiscoveryStatus::Failed) | Err(())) {
            Some(super::MODEL_DISCOVERY_FAILED.to_owned())
        } else {
            None
        };
    }
    this.sync_open_menu(cx);
    cx.notify();
}

#[cfg(test)]
pub(super) fn discovery_status(result: Result<DiscoveryStatus, ()>) -> Option<&'static str> {
    match result {
        Ok(DiscoveryStatus::Complete | DiscoveryStatus::Incomplete) => None,
        Ok(DiscoveryStatus::Failed) | Err(()) => Some(super::MODEL_DISCOVERY_FAILED),
    }
}
