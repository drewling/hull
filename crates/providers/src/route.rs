use std::{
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

#[derive(Clone, Eq, PartialEq)]
pub struct Route {
    pub id: RouteId,
    pub provider: ProviderId,
    endpoint: String,
    pub model: String,
    pub credential: Option<CredentialRef>,
    /// The faster service tier the user chose for this run; `None` is the standard one.
    pub service_tier: Option<String>,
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
    ) -> Self {
        Self {
            id,
            provider,
            endpoint: endpoint.into(),
            model: model.into(),
            credential,
            service_tier: None,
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
    ContextWindowExceeded,
    UnsupportedCapability,
    Cancelled,
    Other,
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
