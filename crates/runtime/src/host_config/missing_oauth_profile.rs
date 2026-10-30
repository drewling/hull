//! A route whose validated local metadata has no saved OAuth profile.

use hull_providers::{
    CapabilityAvailability, Provider, ProviderError, ProviderFuture, ProviderRequest,
    ProviderStream, Route,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

pub(super) struct MissingOAuthProfile {
    route: Route,
    adapter: Arc<dyn Provider>,
}

impl MissingOAuthProfile {
    pub(super) fn new(route: Route, adapter: Arc<dyn Provider>) -> Self {
        Self { route, adapter }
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
            || route.model != self.route.model
            || route.endpoint() != self.route.endpoint()
        {
            ProviderError::InvalidRequest
        } else {
            ProviderError::MissingOAuthProfile
        }
    }
}

impl Provider for MissingOAuthProfile {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability {
        self.adapter.capabilities(route)
    }

    fn preflight_route(&self, route: &Route) -> Result<(), ProviderError> {
        Err(self.route_failure(route))
    }

    fn oauth_rate_limit_window_kinds(
        &self,
        route: &Route,
    ) -> Option<Vec<hull_providers::RateLimitWindowKind>> {
        self.adapter.oauth_rate_limit_window_kinds(route)
    }

    fn oauth_session_expires_at(
        &self,
        _: &Route,
    ) -> Option<ProviderFuture<'_, Result<Option<u64>, ProviderError>>> {
        Some(Box::pin(async { Ok(None) }))
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move { Err(self.failure(&request, &cancellation)) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move { Err(self.failure(&request, &cancellation)) })
    }
}
