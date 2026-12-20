use crate::{AttemptId, MissionId, ProjectId, RunId, SeatId};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    /// Trustworthy total input tokens, including cached tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_total: Option<u64>,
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

/// One provider response's usage, written once to the `usage` table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResponseUsage {
    pub run: RunId,
    pub attempt: AttemptId,
    pub seat: SeatId,
    // ponytail: nullable so Host runs (the Hull lead, once it is a seat) can record usage with no
    // project; make it ProjectId when every run has one.
    pub project: Option<ProjectId>,
    pub mission: Option<MissionId>,
    pub model: String,
    pub tokens: TokenUsage,
    /// `None` when the catalog has no price for the model or the response reported no usage.
    pub cost_microusd: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageBy {
    Seat,
    Mission,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum UsageSubject {
    Seat(SeatId),
    Mission(MissionId),
}

/// Summed usage for one seat or mission. `cost_microusd` sums only priced responses, so it is a
/// lower bound unless `priced_responses == responses`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub subject: UsageSubject,
    /// Uncached input only; cached tokens are counted in the two cache fields.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_microusd: u64,
    pub responses: u64,
    pub priced_responses: u64,
}

impl UsageTotals {
    #[must_use]
    pub const fn empty(subject: UsageSubject) -> Self {
        Self {
            subject,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_microusd: 0,
            responses: 0,
            priced_responses: 0,
        }
    }

    /// Share of prompt tokens served from cache, or `None` before any prompt tokens exist.
    #[must_use]
    pub fn cache_hit_percent(&self) -> Option<u64> {
        let prompt = self
            .input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens);
        (prompt > 0).then(|| self.cache_read_tokens.saturating_mul(100) / prompt)
    }
}
