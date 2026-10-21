use std::fmt;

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

#[derive(Clone, Eq, Hash, PartialEq)]
pub struct CredentialRef(String);

impl From<&str> for CredentialRef {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Debug for CredentialRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialRef([REDACTED])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub id: RouteId,
    pub provider: ProviderId,
    pub credential: Option<CredentialRef>,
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
    pub route: RouteId,
    pub failure: FailureKind,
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
}
