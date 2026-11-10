//! Deterministic retry timing for failed wake deliveries.

use chrono::Duration;
use hull_core::Timestamp;

/// Deterministic exponential backoff configuration for wake delivery failures.
///
/// The Runtime default retries transient failures after 5, 10, 20, 40, 80, 160, and 300 seconds.
/// The eighth recorded failure stops automatic retries while preserving the wake and its failure
/// history for attention by the host or lead.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeBackoffPolicy {
    pub base_delay: Duration,
    pub max_delay: Duration,
    /// Maximum number of delivery attempts, including the attempt that just failed.
    pub max_attempts: u32,
}

impl Default for WakeBackoffPolicy {
    fn default() -> Self {
        Self {
            base_delay: Duration::seconds(5),
            max_delay: Duration::minutes(5),
            max_attempts: 8,
        }
    }
}

/// Result of classifying a failed wake delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeRetryDecision {
    /// Keep the wake owed and make it eligible at the supplied absolute UTC time.
    RetryAt(Timestamp),
    /// Do not automatically retry a permanent failure or an exhausted attempt budget.
    Stop,
}

/// Chooses a deterministic retry time from an injected clock and persisted attempt count.
///
/// Attempts are one-based after failure. A zero count is treated as the first failed attempt.
/// Delay doubles per later failure, capped at `max_delay`. Invalid values, non-positive delays,
/// time overflow, permanent failures, or exhausted budgets stop automatic retry.
#[must_use]
pub fn decide_wake_retry(
    now: Timestamp,
    attempts: u32,
    retryable: bool,
    policy: WakeBackoffPolicy,
) -> WakeRetryDecision {
    let attempts = attempts.max(1);
    if !retryable
        || attempts >= policy.max_attempts
        || policy.base_delay <= Duration::zero()
        || policy.max_delay < policy.base_delay
    {
        return WakeRetryDecision::Stop;
    }
    let mut delay = policy.base_delay;
    for _ in 1..attempts {
        delay = delay
            .checked_mul(2)
            .unwrap_or(policy.max_delay)
            .min(policy.max_delay);
        if delay == policy.max_delay {
            break;
        }
    }
    now.as_utc()
        .checked_add_signed(delay)
        .map(Timestamp::from_utc)
        .map_or(WakeRetryDecision::Stop, WakeRetryDecision::RetryAt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn now() -> Timestamp {
        Timestamp::from_utc(Utc.timestamp_opt(1_800_000_000, 0).single().unwrap())
    }

    fn shift(timestamp: Timestamp, by: Duration) -> Timestamp {
        Timestamp::from_utc(timestamp.as_utc().checked_add_signed(by).unwrap())
    }

    #[test]
    fn default_wake_backoff_is_bounded_and_stops_after_eight_failures() {
        let now = now();
        let policy = WakeBackoffPolicy::default();
        let expected_seconds = [5, 10, 20, 40, 80, 160, 300];
        assert_eq!(policy.max_attempts, 8);
        for (attempt, seconds) in (1_u32..=7).zip(expected_seconds) {
            assert_eq!(
                decide_wake_retry(now, attempt, true, policy),
                WakeRetryDecision::RetryAt(shift(now, Duration::seconds(seconds)))
            );
        }
        assert_eq!(
            decide_wake_retry(now, 8, true, policy),
            WakeRetryDecision::Stop
        );
        assert_eq!(
            decide_wake_retry(now, 1, false, policy),
            WakeRetryDecision::Stop
        );
    }
}
