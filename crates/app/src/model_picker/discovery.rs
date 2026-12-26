use futures_util::{StreamExt as _, stream::FuturesUnordered};
use gpui::Context;
use hull_runtime::{
    HostProviderRouteSettings, RouteId, RouteModelDiscovery, RouteModels, SeatModelSelectionView,
};
use tokio_util::sync::CancellationToken;

use super::{DiscoveredModel, ModelPicker};
use crate::model_catalog;

impl ModelPicker {
    /// Reloads the seat's saved choice and, when asked, the models of every signed-in account.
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
        let accounts = settings
            .as_ref()
            .ok()
            .map(connected_accounts)
            .unwrap_or_default();
        let mut ask = accounts.clone();
        ask.retain(|account| {
            discover_models
                && !self
                    .discovered_models
                    .iter()
                    .any(|m| &m.route_id == account)
        });
        let cancellation = CancellationToken::new();
        if !ask.is_empty() {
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
            // A missing or unreadable record only leaves that account's list to the provider.
            for account in accounts {
                if let Ok(Some(RouteModels {
                    outcome: RouteModelDiscovery::Complete { models },
                    ..
                })) = data.cached_route_models(account.clone()).await
                {
                    this.update(cx, |this, cx| {
                        replace_models(&mut this.recorded_models, &account, models);
                        this.sync_open_menu(cx);
                        cx.notify();
                    })
                    .ok();
                }
            }
            // One request for each account, all at once; a failed one reports the provider's
            // message and keeps its recorded list.
            let mut listings: FuturesUnordered<_> = ask
                .into_iter()
                .map(|account| {
                    let (data, cancellation) = (&data, &cancellation);
                    async move {
                        let listing =
                            model_catalog::live(data, account.clone(), cancellation).await;
                        (account, listing)
                    }
                })
                .collect();
            while let Some((account, listing)) = listings.next().await {
                let Some(listing) = listing else {
                    return;
                };
                this.update(cx, |this, cx| this.apply_listing(account, listing, cx))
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
            Ok(models) => replace_models(&mut self.discovered_models, &route, models),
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

fn replace_models(
    list: &mut Vec<DiscoveredModel>,
    account: &RouteId,
    models: Vec<hull_runtime::ProviderModel>,
) {
    list.retain(|found| &found.route_id != account);
    list.extend(models.into_iter().map(|model| DiscoveredModel {
        route_id: account.clone(),
        model,
    }));
}

/// Accounts worth asking: saved keys and endpoints, and signed-in sign-ins.
fn connected_accounts(settings: &HostProviderRouteSettings) -> Vec<RouteId> {
    settings
        .route_summaries
        .iter()
        .filter(|route| route.oauth_provider.is_none() || route.has_credential_metadata)
        .map(|route| route.id.clone())
        .collect()
}
