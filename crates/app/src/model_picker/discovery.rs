use std::time::Duration;

use gpui::{AsyncApp, Context, WeakEntity};
use hull_runtime::{HostProviderRouteSettings, RouteId, SeatModelSelectionView};
use tokio_util::sync::CancellationToken;

use super::{DiscoveredModel, ModelMenuNotice, ModelPicker, pending_failure_message};
use crate::model_catalog::{self, ModelSource};

/// Overall budget for listing every connected route before the picker stops waiting.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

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
            self.status = Some("Choose an available seat to select its model.".to_owned());
            cx.notify();
            return;
        };
        self.loading = true;
        self.menu_notice = None;
        if discover_models {
            self.discovery_problem = None;
            self.discovery_note = None;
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
            .filter(|route| !self.has_live_models_for(route))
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
                    update_selection(this, selection, settings, cx)
                })
                .ok()
                .is_some_and(|loaded| loaded);
            if loaded && !routes.is_empty() {
                discover(&this, cx, &data, routes, &cancellation).await;
            }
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

/// Shows each route's last recorded list at once, then replaces it with the live list as each
/// route answers. A route that fails keeps its recorded models and reports the provider's message.
async fn discover(
    this: &WeakEntity<ModelPicker>,
    cx: &mut AsyncApp,
    data: &crate::runtime_data::RuntimeModelData,
    routes: Vec<RouteId>,
    cancellation: &CancellationToken,
) {
    #[cfg(feature = "offscreen-capture")]
    if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
        && std::env::var("HULL_CAPTURE_COMPLETE_MODEL_CATALOG").as_deref() == Ok("1")
        && data
            .data_dir()
            .is_some_and(crate::offscreen_capture::is_marked_scratch)
    {
        for route in &routes {
            let catalog = model_catalog::RouteCatalog::live_models(
                route.clone(),
                vec![hull_runtime::ProviderModel {
                    supported_efforts: Vec::new(),
                    id: "claude-haiku-4-5".to_owned(),
                    display_name: None,
                    context_window_tokens: None,
                    max_output_tokens: None,
                    pricing: None,
                }],
            );
            this.update(cx, |this, cx| this.apply_catalog(&catalog, cx))
                .ok();
        }
        this.update(cx, |this, cx| {
            this.discovery_cancellation = None;
            this.finish_discovery(cx);
        })
        .ok();
        return;
    }
    for route in &routes {
        if let Some(recorded) = model_catalog::recorded(data, route.clone()).await {
            this.update(cx, |this, cx| {
                if !cancellation.is_cancelled() {
                    this.apply_catalog(&recorded, cx);
                }
            })
            .ok();
        }
    }
    let deadline = cx.background_executor().timer(DISCOVERY_TIMEOUT);
    let listing = async {
        for route in &routes {
            let Some(live) = model_catalog::live(data, route.clone(), cancellation).await else {
                return;
            };
            this.update(cx, |this, cx| {
                if !cancellation.is_cancelled() {
                    this.apply_catalog(&live, cx);
                }
            })
            .ok();
        }
    };
    let timed_out = tokio::select! {
        () = listing => false,
        () = deadline => true,
    };
    this.update(cx, |this, cx| {
        if cancellation.is_cancelled() {
            return;
        }
        this.discovery_cancellation = None;
        if timed_out {
            cancellation.cancel();
            this.discovery_problem = Some("Loading models took too long.".to_owned());
        }
        this.finish_discovery(cx);
    })
    .ok();
}

impl ModelPicker {
    fn apply_catalog(&mut self, catalog: &model_catalog::RouteCatalog, cx: &mut Context<Self>) {
        let live = catalog.source == ModelSource::Live;
        if let Some(problem) = &catalog.problem {
            self.discovery_problem
                .get_or_insert_with(|| problem.message.clone());
        } else if live || !self.has_models_for(&catalog.route) {
            if live && !catalog.complete {
                self.discovery_note.get_or_insert_with(|| {
                    "This endpoint did not confirm the model list is complete.".to_owned()
                });
            }
            self.discovered_models
                .retain(|model| model.route_id != catalog.route);
            self.discovered_models
                .extend(catalog.models.iter().map(|model| DiscoveredModel {
                    route_id: catalog.route.clone(),
                    model: model.clone(),
                    source: if live {
                        ModelSource::Live
                    } else {
                        ModelSource::LastRecorded
                    },
                }));
        }
        self.sync_open_menu(cx);
        cx.notify();
    }

    fn has_live_models_for(&self, route: &RouteId) -> bool {
        self.discovered_models
            .iter()
            .any(|model| &model.route_id == route && model.source == ModelSource::Live)
    }

    fn has_models_for(&self, route: &RouteId) -> bool {
        self.discovered_models
            .iter()
            .any(|model| &model.route_id == route)
    }

    fn finish_discovery(&mut self, cx: &mut Context<Self>) {
        let message = self
            .discovery_problem
            .clone()
            .or_else(|| self.discovery_note.clone());
        if !self.saved_notice_pending {
            self.status = message;
        }
        self.sync_open_menu(cx);
        cx.notify();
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
        route_settings.is_some()
    } else if route_settings.is_none() {
        this.menu_notice = Some(ModelMenuNotice::ModelDetailsUnavailable);
        false
    } else {
        this.menu_notice = None;
        true
    }
}
