use crate::{AttemptId, RunId, Scope, SeatId};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    /// Provider-reported cached input tokens. `None` means the provider omitted this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    /// Provider-reported cache creation tokens. `None` means the provider omitted this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    /// Provider-reported cache-write lifetime buckets when the response includes them.
    /// Missing detail remains distinct from a reported zero.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_details: Option<CacheWriteDetails>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum CacheWriteDetails {
    Anthropic {
        cache_write_5m: Option<u64>,
        cache_write_1h: Option<u64>,
    },
    OpenAi {
        cache_write_30m: Option<u64>,
        cache_write_12h: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatus {
    ProviderReported,
    Estimated,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalReason {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct CurrencyCode(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("currency code must be three uppercase ASCII letters")]
pub struct InvalidCurrencyCode;

impl CurrencyCode {
    /// Creates a three-letter uppercase ISO-style currency code.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidCurrencyCode`] for values that are not exactly three uppercase letters.
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidCurrencyCode> {
        let value = value.into();
        if value.len() != 3 || !value.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err(InvalidCurrencyCode);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for CurrencyCode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CostAmount {
    pub micros: u64,
    pub currency: CurrencyCode,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRoute {
    pub provider: String,
    pub model: String,
    pub price_catalog_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub report_key: String,
    pub run: RunId,
    pub attempt: AttemptId,
    /// None for the Hull lead, which has no project.
    pub scope: Option<Scope>,
    pub seat: SeatId,
    pub route: UsageRoute,
    pub tokens: Option<TokenUsage>,
    pub cost: Option<CostAmount>,
    pub status: UsageStatus,
    pub terminal_reason: TerminalReason,
}
