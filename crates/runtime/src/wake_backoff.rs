//! Deterministic retry timing for failed wake deliveries.

use chrono::Duration;
use hull_core::Timestamp;

/// Transient failures retry after 5, 10, 20, 40, 80, 160, then 300 seconds. The eighth failure
/// stops automatic retries and leaves the wake and its failure history for the host or lead.
const BASE_DELAY: Duration = Duration::seconds(5);
const MAX_DELAY: Duration = Duration::minutes(5);
const MAX_ATTEMPTS: u32 = 8;

/// Result of classifying a failed wake delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeRetryDecision {
    /// Keep the wake owed and make it eligible at the supplied absolute UTC time.
    RetryAt(Timestamp),
    /// Do not automatically retry a permanent failure or an exhausted attempt budget.
    Stop,
}

/// Chooses a retry time from an injected clock and the persisted attempt count (one-based after
/// failure; zero counts as the first). Permanent failures and an exhausted budget stop retry.
pub(crate) fn decide_wake_retry(
    now: Timestamp,
    attempts: u32,
    retryable: bool,
) -> WakeRetryDecision {
    let attempts = attempts.max(1);
    if !retryable || attempts >= MAX_ATTEMPTS {
        return WakeRetryDecision::Stop;
    }
    let mut delay = BASE_DELAY;
    for _ in 1..attempts {
        delay = delay.checked_mul(2).unwrap_or(MAX_DELAY).min(MAX_DELAY);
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
        let expected_seconds = [5, 10, 20, 40, 80, 160, 300];
        for (attempt, seconds) in (1_u32..=7).zip(expected_seconds) {
            assert_eq!(
                decide_wake_retry(now, attempt, true),
                WakeRetryDecision::RetryAt(shift(now, Duration::seconds(seconds)))
            );
        }
        assert_eq!(decide_wake_retry(now, 8, true), WakeRetryDecision::Stop);
        assert_eq!(decide_wake_retry(now, 1, false), WakeRetryDecision::Stop);
    }
}
