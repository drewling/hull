//! Provenance and request coverage for provider-side input token preflight.
//!
//! These values describe a request estimate only. They are not billed usage, and consumers must
//! require full request coverage before using them to decide whether a prompt fits.

use crate::{ProviderId, RouteId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputTokenProvenance {
    /// The provider's preflight endpoint reports a count estimate for the submitted request.
    ProviderPreflightEstimate,
    /// The provider's preflight endpoint reports an exact count for the submitted request.
    ProviderPreflightExact,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputRequestCoverage {
    /// All input messages, instructions, and tool schemas for this request were included.
    Complete,
    /// The provider omitted part of the request. This must not be treated as a complete count.
    Partial { omitted_features: Vec<&'static str> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderInputEstimate {
    tokens: u32,
    provider: ProviderId,
    route: RouteId,
    model: String,
    provenance: InputTokenProvenance,
    coverage: InputRequestCoverage,
}

impl ProviderInputEstimate {
    #[must_use]
    pub fn new(
        tokens: u32,
        provider: ProviderId,
        route: RouteId,
        model: impl Into<String>,
        provenance: InputTokenProvenance,
        coverage: InputRequestCoverage,
    ) -> Self {
        Self {
            tokens,
            provider,
            route,
            model: model.into(),
            provenance,
            coverage,
        }
    }

    #[must_use]
    pub const fn tokens(&self) -> u32 {
        self.tokens
    }

    #[must_use]
    pub const fn provider(&self) -> &ProviderId {
        &self.provider
    }

    #[must_use]
    pub const fn route(&self) -> &RouteId {
        &self.route
    }

    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    #[must_use]
    pub const fn provenance(&self) -> InputTokenProvenance {
        self.provenance
    }

    #[must_use]
    pub const fn coverage(&self) -> &InputRequestCoverage {
        &self.coverage
    }

    #[must_use]
    pub fn covers_complete_request(&self) -> bool {
        self.coverage == InputRequestCoverage::Complete
    }
}
