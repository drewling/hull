use std::{
    future::Future,
    time::{Duration, Instant},
};

use crate::theme::ActiveHullTheme as _;
use crate::toast_stack::ToastWindowExt as _;
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
};
use gpui_kit::TestSupportExt as _;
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

pub(super) struct DiscoveryToast;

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
                settings
                    .route_summaries
                    .iter()
                    .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
                    .map(|route| route.id.clone())
                    .collect()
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
                    self.discovered_models.retain(|(id, _)| id != route);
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
        false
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
    Unsupported,
    Failed,
}

type DiscoveryResult = (
    Vec<(RouteId, String)>,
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
    LFut: Future<Output = Result<RouteModelDiscovery, String>>,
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
        match complete_before_timeout(list_route(route.clone()), budget()).await {
            Ok(Ok(RouteModelDiscovery::Complete { model_ids })) => {
                completed_routes.push(route.clone());
                discovered.extend(model_ids.into_iter().map(|model| (route.clone(), model)));
            }
            Ok(Ok(RouteModelDiscovery::Incomplete { model_ids })) => {
                if model_ids.is_empty() {
                    retry_routes.push(route.clone());
                } else {
                    completed_routes.push(route.clone());
                }
                discovered.extend(model_ids.into_iter().map(|model| (route.clone(), model)));
                if status == DiscoveryStatus::Complete {
                    status = DiscoveryStatus::Incomplete;
                }
            }
            Ok(Ok(RouteModelDiscovery::Unsupported)) => {
                if status != DiscoveryStatus::Failed {
                    status = DiscoveryStatus::Unsupported;
                }
            }
            Ok(Ok(RouteModelDiscovery::Failed { retryable, .. })) => {
                if retryable {
                    retry_routes.push(route.clone());
                } else {
                    denied_routes.push(route.clone());
                }
                status = DiscoveryStatus::Failed;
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
) -> (
    DiscoveryResult,
    Vec<(RouteId, hull_runtime::CatalogRequestIdentity, bool)>,
) {
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    let refusals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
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
            let refusals = refusals.clone();
            async move {
                let result = data
                    .discover_route_models(route.clone(), cancellation)
                    .await?;
                let current = data.catalog_request_identity(&route)?;
                if result.identity.is_none() || result.identity != current {
                    return Ok(RouteModelDiscovery::Failed {
                        reason: "Provider settings changed.".to_owned(),
                        retryable: current.is_some(),
                    });
                }
                if let Some(identity) = result.identity {
                    refusals
                        .borrow_mut()
                        .push((route, identity, result.refused));
                }
                Ok(result.outcome)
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
    let refusals = refusals.borrow().clone();
    (listed, refusals)
}

fn update_discovered_models(
    this: &mut ModelPicker,
    request: &ReloadRequest,
    (mut models, mut result, mut retry_routes, mut completed_routes, denied_routes): DiscoveryResult,
    mut refusals: Vec<(RouteId, hull_runtime::CatalogRequestIdentity, bool)>,
    mut error_window: Option<&mut Window>,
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
            result = Ok(DiscoveryStatus::Failed);
        }
    }
    for (route, cancellation) in &request.route_cancellations {
        if cancellation.is_cancelled() {
            models.retain(|(id, _)| id != route);
            completed_routes.retain(|id| id != route);
            refusals.retain(|(id, _, _)| id != route);
            if !retry_routes.contains(route) {
                retry_routes.push(route.clone());
            }
            result = Ok(DiscoveryStatus::Failed);
        }
    }
    let refused_routes: Vec<RouteId> = refusals
        .iter()
        .filter(|(_, _, refused)| *refused)
        .map(|(route, _, _)| route.clone())
        .collect();
    this.discovery_reopen_routes = denied_routes
        .into_iter()
        .filter(|route| !refused_routes.contains(route))
        .filter(|route| {
            this.data
                .catalog_request_identity(route)
                .ok()
                .flatten()
                .is_some()
        })
        .collect();
    for (route, identity, refused) in refusals {
        let current = this.data.catalog_request_identity(&route).ok().flatten();
        if current.as_ref() != Some(&identity) {
            models.retain(|(id, _)| id != &route);
            completed_routes.retain(|id| id != &route);
            retry_routes.retain(|id| id != &route);
            if current.is_some() {
                retry_routes.push(route.clone());
            }
            result = Ok(DiscoveryStatus::Failed);
        } else {
            if models.iter().any(|(id, _)| id == &route) || completed_routes.contains(&route) {
                this.discovered_model_identities
                    .retain(|(id, _)| id != &route);
                this.discovered_model_identities
                    .push((route.clone(), identity.clone()));
            }
            this.discovery_denied_routes
                .retain(|(id, previous)| id != &route || previous == &identity);
            if refused
                && !this
                    .discovery_denied_routes
                    .iter()
                    .any(|(id, _)| id == &route)
            {
                this.discovery_denied_routes.push((route, identity));
            }
        }
    }
    let incomplete = matches!(result, Ok(DiscoveryStatus::Incomplete)) && !models.is_empty();
    let unsupported = matches!(result, Ok(DiscoveryStatus::Unsupported));
    let message = if matches!(result, Ok(DiscoveryStatus::Incomplete)) && !incomplete {
        Some(super::MODEL_DISCOVERY_FAILED)
    } else if unsupported {
        None
    } else {
        discovery_status(result)
    };
    this.discovered_models.retain(|(route, _)| {
        !completed_routes.contains(route)
            && !models.iter().any(|(id, _)| id == route)
            && this.settings.as_ref().is_none_or(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .any(|summary| &summary.id == route)
            })
    });
    this.discovered_models.extend(models);
    this.discovery_retry_routes = retry_routes;
    this.status = if unsupported {
        Some(hull_runtime::MODEL_DISCOVERY_UNSUPPORTED.to_owned())
    } else {
        incomplete.then(|| "This endpoint did not confirm the model list is complete.".to_owned())
    };
    if message.is_none() {
        this.discovery_error = None;
        if let Some(window) = error_window.as_deref_mut() {
            window.remove_toast1::<DiscoveryToast>(("discovery", cx.entity_id()), cx);
        }
    }
    if let Some((window, message)) = error_window.zip(message) {
        let failure = request.discovery_cancellation.clone();
        this.discovery_error = Some((message, failure.clone()));
        if this.discovery_active {
            let weak = cx.weak_entity();
            let retry_visible = std::rc::Rc::new(std::cell::Cell::new(true));
            let dismiss_retry = retry_visible.clone();
            let notice = crate::toast_stack::Notice::error()
                .id1::<DiscoveryToast>(("discovery", cx.entity_id()))
                .persistent()
                .with_dismiss("dismiss-model-discovery")
                .on_dismiss(move |_, _| dismiss_retry.set(false))
                .content(move || {
                    div()
                        .id("model-picker-discovery-error")
                        .role(gpui::Role::Status)
                        .aria_label(message)
                        .text_size(px(crate::theme::BODY_SIZE))
                        .child(message)
                        .test_support()
                        .into_any_element()
                });
            let notice = if this.discovery_retry_routes.is_empty() {
                notice
            } else {
                notice.action(move |_, cx| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    let notification = cx.weak_entity();
                    let retry_visible = retry_visible.clone();
                    crate::theme::toast_retry("model-picker-discovery-retry")
                        .bg(cx.hull_theme().bg)
                        .on_click(move |_, window, cx| {
                            drop(weak.update(cx, |picker, cx| {
                                if !retry_visible.get() || !picker.can_retry_discovery(&failure) {
                                    return;
                                }
                                if window.last_input_was_keyboard()
                                    && let Some(focus) = &picker.discovery_focus
                                {
                                    focus.focus(window, cx);
                                }
                                notification
                                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                                    .ok();
                                picker.retry_discovery(&failure, window, cx);
                            }));
                        })
                })
            };
            window.push_toast(notice, cx);
        }
    }
    this.sync_open_menu(cx);
    cx.notify();
}

pub(super) fn discovery_status(result: Result<DiscoveryStatus, ()>) -> Option<&'static str> {
    match result {
        Ok(DiscoveryStatus::Complete | DiscoveryStatus::Incomplete) => None,
        Ok(DiscoveryStatus::Unsupported) => Some(hull_runtime::MODEL_DISCOVERY_UNSUPPORTED),
        Ok(DiscoveryStatus::Failed) | Err(()) => Some(super::MODEL_DISCOVERY_FAILED),
    }
}
