use gpui::Context;
use hull_runtime::{
    HostProviderRouteSettings, RouteId, RouteModelDiscovery, RouteModels, SeatModelSelectionView,
};
use tokio_util::sync::CancellationToken;

use super::{DiscoveredModel, ModelPicker};
use crate::model_catalog;

impl ModelPicker {
    /// Reloads the seat's saved choice and, when asked, the models of every connected route.
    /// Callers ask for models on a user action: opening the menu, retrying, or a sign-in change.
    pub(super) fn reload_selection(&mut self, discover_models: bool, cx: &mut Context<Self>) {
        self.cancel_reload();
        if !self.open {
            *self.menu.borrow_mut() = None;
        }
        let Some(seat) = self.seat else {
            self.loading = false;
            cx.notify();
            return;
        };
        self.loading = true;
        if discover_models {
            self.discovery_problem = None;
        }
        let settings = self.data.current_route_settings();
        self.settings = settings.as_ref().ok().cloned();
        let routes = settings
            .as_ref()
            .ok()
            .filter(|_| discover_models)
            .map(connected_routes)
            .unwrap_or_default()
            .into_iter()
            .filter(|route| !self.discovered_models.iter().any(|m| &m.route_id == route))
            .collect::<Vec<_>>();
        let cancellation = CancellationToken::new();
        if !routes.is_empty() {
            self.discovery_cancellation = Some(cancellation.clone());
        }
        self.sync_open_menu(cx);
        let data = self.data.clone();
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            let selection = data.seat_model_selection(seat).await;
            let loaded = this
                .update(cx, |this, cx| {
                    this.install_selection(selection, settings, cx)
                })
                .unwrap_or(false);
            if !loaded {
                return;
            }
            let source = this
                .read_with(cx, |this, _| this.selected_source_route())
                .ok()
                .flatten();
            // A missing or unreadable record only leaves the effort control hidden; opening the
            // menu asks the provider and reports its failure.
            if let Some(source) = source
                && let Ok(Some(RouteModels {
                    outcome: RouteModelDiscovery::Complete { models },
                    ..
                })) = data.cached_route_models(source.clone()).await
            {
                this.update(cx, |this, cx| {
                    this.recorded_models = models
                        .into_iter()
                        .map(|model| DiscoveredModel {
                            route_id: source.clone(),
                            model,
                        })
                        .collect();
                    cx.notify();
                })
                .ok();
            }
            // Each route shows its models as it answers; a failed route reports the provider's
            // message and lists nothing.
            for route in routes {
                let Some(listing) = model_catalog::live(&data, route.clone(), &cancellation).await
                else {
                    return;
                };
                this.update(cx, |this, cx| this.apply_listing(route, listing, cx))
                    .ok();
            }
            this.update(cx, |this, cx| {
                this.discovery_cancellation = None;
                this.sync_open_menu(cx);
                cx.notify();
            })
            .ok();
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

    fn apply_listing(
        &mut self,
        route: RouteId,
        listing: Result<Vec<hull_runtime::ProviderModel>, model_catalog::ListError>,
        cx: &mut Context<Self>,
    ) {
        match listing {
            Err(error) => {
                self.discovery_problem.get_or_insert(error.message);
            }
            Ok(models) => {
                self.discovered_models.retain(|m| m.route_id != route);
                self.discovered_models
                    .extend(models.into_iter().map(|model| DiscoveredModel {
                        route_id: route.clone(),
                        model,
                    }));
            }
        }
        self.sync_open_menu(cx);
        cx.notify();
    }

    /// Installs a freshly read selection. Returns whether discovery may follow.
    fn install_selection(
        &mut self,
        selection: Result<SeatModelSelectionView, String>,
        settings: Result<HostProviderRouteSettings, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.loading = false;
        self.settings = selection
            .as_ref()
            .ok()
            .and_then(|selection| selection.route_settings.clone())
            .or_else(|| settings.ok());
        self.selection = selection.ok();
        let loaded = self.selection.is_some() && self.settings.is_some();
        if !loaded {
            self.cancel_discovery();
        }
        self.sync_open_menu(cx);
        cx.notify();
        loaded
    }
}

/// Routes worth asking: API-key routes and signed-in sign-in routes, sign-in routes first.
fn connected_routes(settings: &HostProviderRouteSettings) -> Vec<RouteId> {
    let mut routes: Vec<_> = settings
        .route_summaries
        .iter()
        .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
        .collect();
    routes.sort_by_key(|route| route.oauth_provider.is_none());
    routes.into_iter().map(|route| route.id.clone()).collect()
}
