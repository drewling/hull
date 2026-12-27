//! A route whose validated local metadata has no saved OAuth profile.

use hull_providers::{
    Provider, ProviderError, ProviderFuture, ProviderRequest, ProviderStream, Route,
};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

pub(super) struct MissingOAuthProfile {
    route: Route,
}

impl MissingOAuthProfile {
    pub(super) fn new(route: Route) -> Self {
        Self { route }
    }

    fn failure(
        &self,
        request: &ProviderRequest,
        cancellation: &CancellationToken,
    ) -> ProviderError {
        if cancellation.is_cancelled() {
            ProviderError::Cancelled
        } else {
            self.route_failure(request.route())
        }
    }

    fn route_failure(&self, route: &Route) -> ProviderError {
        if route.id != self.route.id
            || route.provider != self.route.provider
            || route.credential != self.route.credential
            || route.endpoint() != self.route.endpoint()
        {
            ProviderError::InvalidRequest
        } else {
            ProviderError::MissingOAuthProfile
        }
    }
}

impl Provider for MissingOAuthProfile {
    fn preflight_route(&self, route: &Route) -> Result<(), ProviderError> {
        Err(self.route_failure(route))
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move { Err(self.failure(&request, &cancellation)) })
    }
}
