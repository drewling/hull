//! One route's live model list for the model menu and the provider model page.
use hull_runtime::{ProviderModel, RouteId, RouteModelDiscovery};
use tokio_util::sync::CancellationToken;

use crate::runtime_data::RuntimeModelData;

/// Why a route's list could not be loaded, in the provider-facing words the Runtime chose.
pub(crate) struct ListError {
    pub message: String,
    /// The provider rejected the saved sign-in; the person must sign in again.
    pub sign_in_required: bool,
}

/// Asks the provider now. `None` means the request was cancelled and nothing should be shown.
pub(crate) async fn live(
    data: &RuntimeModelData,
    route: RouteId,
    cancellation: &CancellationToken,
) -> Option<Result<Vec<ProviderModel>, ListError>> {
    let answer = data
        .discover_route_models(route, cancellation.clone())
        .await;
    if cancellation.is_cancelled() {
        return None;
    }
    Some(match answer {
        Ok(answer) => match answer.outcome {
            RouteModelDiscovery::Complete { models }
            | RouteModelDiscovery::Incomplete { models } => Ok(models),
            RouteModelDiscovery::Failed { reason, .. } => Err(ListError {
                message: reason,
                sign_in_required: answer.authentication_required,
            }),
        },
        Err(_) => Err(ListError {
            message: "Couldn’t load models.".to_owned(),
            sign_in_required: false,
        }),
    })
}
