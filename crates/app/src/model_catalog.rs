//! One route's model list as the model picker and the provider model page show it. The Runtime
//! owns fetching, the saved copy and staleness; this only turns its answer into display state.

use hull_runtime::{ProviderModel, RouteId, RouteModelDiscovery, RouteModels};
use tokio_util::sync::CancellationToken;

use crate::runtime_data::RuntimeModelData;

/// Why a route's list could not be loaded, in the provider-facing words the Runtime chose.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CatalogProblem {
    pub message: String,
    pub retryable: bool,
    /// The provider rejected the saved sign-in; the person must sign in again.
    pub sign_in_required: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RouteCatalog {
    pub route: RouteId,
    pub models: Vec<ProviderModel>,
    /// False when the endpoint did not confirm that the list is complete.
    pub complete: bool,
    pub problem: Option<CatalogProblem>,
}

impl RouteCatalog {
    fn new(route: RouteId, answer: RouteModels) -> Self {
        let (models, complete, problem) = match answer.outcome {
            RouteModelDiscovery::Complete { models } => (models, true, None),
            RouteModelDiscovery::Incomplete { models } => (models, false, None),
            RouteModelDiscovery::Failed { reason, retryable } => (
                Vec::new(),
                false,
                Some(CatalogProblem {
                    message: reason,
                    retryable,
                    sign_in_required: answer.authentication_required,
                }),
            ),
        };
        Self {
            route,
            models,
            complete,
            problem,
        }
    }

    #[cfg(feature = "offscreen-capture")]
    pub(crate) fn live_models(route: RouteId, models: Vec<ProviderModel>) -> Self {
        Self {
            route,
            models,
            complete: true,
            problem: None,
        }
    }

    fn unreachable(route: RouteId) -> Self {
        Self {
            route,
            models: Vec::new(),
            complete: false,
            problem: Some(CatalogProblem {
                message: "Couldn’t load models.".to_owned(),
                retryable: true,
                sign_in_required: false,
            }),
        }
    }
}

/// Asks the provider now. `None` means the request was cancelled and nothing should be shown.
pub(crate) async fn live(
    data: &RuntimeModelData,
    route: RouteId,
    cancellation: &CancellationToken,
) -> Option<RouteCatalog> {
    let answer = data
        .discover_route_models(route.clone(), cancellation.clone())
        .await;
    if cancellation.is_cancelled() {
        return None;
    }
    Some(match answer {
        Ok(answer) => RouteCatalog::new(route, answer),
        Err(_) => RouteCatalog::unreachable(route),
    })
}
