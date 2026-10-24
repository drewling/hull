use hull_core::AttemptId;
use std::{
    collections::BTreeSet,
    fmt,
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RouteId(String);

impl RouteId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for RouteId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProviderId(String);

impl From<&str> for ProviderId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl ProviderId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub struct CredentialRef(String);

impl From<&str> for CredentialRef {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl CredentialRef {
    /// Returns the opaque local reference identifier, never the credential value itself.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for CredentialRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialRef([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum Capability {
    Streaming,
    ToolCalls,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CapabilityRequirements(BTreeSet<Capability>);

impl From<BTreeSet<Capability>> for CapabilityRequirements {
    fn from(capabilities: BTreeSet<Capability>) -> Self {
        Self(capabilities)
    }
}

impl CapabilityRequirements {
    #[must_use]
    pub fn contains(&self, capability: Capability) -> bool {
        self.0.contains(&capability)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CapabilityAvailability(BTreeSet<Capability>);

impl From<BTreeSet<Capability>> for CapabilityAvailability {
    fn from(capabilities: BTreeSet<Capability>) -> Self {
        Self(capabilities)
    }
}

impl CapabilityAvailability {
    #[must_use]
    pub fn contains(&self, capability: Capability) -> bool {
        self.0.contains(&capability)
    }

    #[must_use]
    pub fn supports(&self, required: &CapabilityRequirements) -> bool {
        self.0.is_superset(&required.0)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RouteCapabilities {
    pub required: CapabilityRequirements,
    pub available: CapabilityAvailability,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum DisclosureCategory {
    Project,
    Private,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DisclosureApprovals(BTreeSet<DisclosureCategory>);

impl From<BTreeSet<DisclosureCategory>> for DisclosureApprovals {
    fn from(disclosures: BTreeSet<DisclosureCategory>) -> Self {
        Self(disclosures)
    }
}

impl DisclosureApprovals {
    #[must_use]
    pub fn contains(&self, category: DisclosureCategory) -> bool {
        self.0.contains(&category)
    }
}

impl FromIterator<Capability> for CapabilityRequirements {
    fn from_iter<T: IntoIterator<Item = Capability>>(capabilities: T) -> Self {
        Self(capabilities.into_iter().collect())
    }
}

impl FromIterator<Capability> for CapabilityAvailability {
    fn from_iter<T: IntoIterator<Item = Capability>>(capabilities: T) -> Self {
        Self(capabilities.into_iter().collect())
    }
}

impl FromIterator<DisclosureCategory> for DisclosureApprovals {
    fn from_iter<T: IntoIterator<Item = DisclosureCategory>>(disclosures: T) -> Self {
        Self(disclosures.into_iter().collect())
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Route {
    pub id: RouteId,
    pub provider: ProviderId,
    endpoint: String,
    pub model: String,
    pub credential: Option<CredentialRef>,
    /// Capabilities required by the generation request.
    pub required_capabilities: CapabilityRequirements,
    /// Capabilities validated as available for this provider/model route.
    pub available_capabilities: CapabilityAvailability,
    /// Data categories approved for disclosure to this route.
    pub allowed_disclosures: DisclosureApprovals,
}

impl fmt::Debug for Route {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Route")
            .field("id", &self.id)
            .field("provider", &self.provider)
            .field("endpoint", &"[REDACTED]")
            .field("model", &self.model)
            .field("credential", &self.credential)
            .field("required_capabilities", &self.required_capabilities)
            .field("available_capabilities", &self.available_capabilities)
            .field("allowed_disclosures", &self.allowed_disclosures)
            .finish()
    }
}

impl Route {
    #[must_use]
    pub fn new(
        id: RouteId,
        provider: ProviderId,
        endpoint: impl Into<String>,
        model: impl Into<String>,
        credential: Option<CredentialRef>,
        capabilities: RouteCapabilities,
        allowed_disclosures: DisclosureApprovals,
    ) -> Self {
        Self {
            id,
            provider,
            endpoint: endpoint.into(),
            model: model.into(),
            credential,
            required_capabilities: capabilities.required,
            available_capabilities: capabilities.available,
            allowed_disclosures,
        }
    }

    /// Returns the configured endpoint for explicit transport use.
    ///
    /// The endpoint can contain sensitive routing data. Do not log it.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureKind {
    Authentication,
    RateLimited,
    Transient,
    InvalidRequest,
    UnsupportedCapability,
    Cancelled,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attempt {
    pub id: AttemptId,
    pub route: RouteId,
    pub failure: FailureKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetryBudget {
    max_attempts: usize,
    deadline: SystemTime,
    max_retry_after: Duration,
}

impl RetryBudget {
    #[must_use]
    pub const fn new(max_attempts: usize, deadline: SystemTime, max_retry_after: Duration) -> Self {
        Self {
            max_attempts,
            deadline,
            max_retry_after,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RetryDecision {
    RetryAt(SystemTime),
    NextRoute(RouteId),
    Stop,
}

pub struct FallbackPolicy;

impl FallbackPolicy {
    /// Chooses only a route from the approved list that has not been attempted.
    ///
    /// Authentication errors quarantine all routes sharing the same known
    /// credential. If the credential identity is unknown, sibling routes for
    /// that provider are conservatively skipped. Invalid requests, cancellation,
    /// and unclassified failures do not automatically fall back.
    #[must_use]
    pub fn next_route<'a>(routes: &'a [Route], attempts: &[Attempt]) -> Option<&'a Route> {
        let latest = attempts.last()?;
        if !routes.iter().any(|route| route.id == latest.route) {
            return None;
        }
        let primary = routes.iter().find(|route| route.id == attempts[0].route)?;

        if matches!(
            latest.failure,
            FailureKind::InvalidRequest | FailureKind::Cancelled | FailureKind::Other
        ) {
            return None;
        }

        routes.iter().find(|candidate| {
            if attempts.iter().any(|attempt| attempt.route == candidate.id) {
                return false;
            }

            if !candidate
                .available_capabilities
                .0
                .is_superset(&primary.required_capabilities.0)
                || !candidate
                    .available_capabilities
                    .0
                    .is_superset(&candidate.required_capabilities.0)
                || candidate.required_capabilities != primary.required_capabilities
                || !candidate
                    .allowed_disclosures
                    .0
                    .is_subset(&primary.allowed_disclosures.0)
            {
                return false;
            }

            !attempts
                .iter()
                .filter(|attempt| attempt.failure == FailureKind::Authentication)
                .any(|attempt| {
                    let Some(failed_route) = routes.iter().find(|route| route.id == attempt.route)
                    else {
                        return false;
                    };
                    match &failed_route.credential {
                        Some(credential) => candidate.credential.as_ref() == Some(credential),
                        None => candidate.provider == failed_route.provider,
                    }
                })
        })
    }

    /// Computes a retry or fallback without sleeping, mutating history, or
    /// consulting the clock. The caller persists the returned decision before
    /// dispatching another attempt.
    #[must_use]
    pub fn decide(
        routes: &[Route],
        attempts: &[Attempt],
        budget: &RetryBudget,
        now: SystemTime,
        retry_after: Option<Duration>,
        jitter: Duration,
    ) -> RetryDecision {
        let Some(latest) = attempts.last() else {
            return RetryDecision::Stop;
        };
        if !routes.iter().any(|route| route.id == latest.route) {
            return RetryDecision::Stop;
        }
        if attempts.len() >= budget.max_attempts || now >= budget.deadline {
            return RetryDecision::Stop;
        }
        let retryable = matches!(
            latest.failure,
            FailureKind::Transient | FailureKind::RateLimited
        );
        if retryable && attempts.len() < budget.max_attempts {
            if retry_after.is_some_and(|delay| delay > budget.max_retry_after) {
                return Self::next_route(routes, attempts).map_or(RetryDecision::Stop, |route| {
                    RetryDecision::NextRoute(route.id.clone())
                });
            }
            let delay = retry_after.unwrap_or_default().saturating_add(jitter);
            if delay > budget.max_retry_after {
                return Self::next_route(routes, attempts).map_or(RetryDecision::Stop, |route| {
                    RetryDecision::NextRoute(route.id.clone())
                });
            }
            if let Some(at) = now.checked_add(delay).filter(|at| *at <= budget.deadline) {
                return RetryDecision::RetryAt(at);
            }
        }

        Self::next_route(routes, attempts).map_or(RetryDecision::Stop, |route| {
            RetryDecision::NextRoute(route.id.clone())
        })
    }
}

/// Parses Retry-After's delay-seconds or HTTP-date form without shortening it.
/// The retry policy decides whether the requested delay fits its budget. Past
/// dates become an immediate retry.
#[must_use]
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    let delay = if value.bytes().all(|byte| byte.is_ascii_digit()) && !value.is_empty() {
        let seconds = value.bytes().fold(0_u64, |seconds, byte| {
            seconds
                .saturating_mul(10)
                .saturating_add(u64::from(byte - b'0'))
        });
        Duration::from_secs(seconds)
    } else {
        let at = httpdate::parse_http_date(value).ok()?;
        at.duration_since(now).unwrap_or(Duration::ZERO)
    };
    Some(delay)
}
