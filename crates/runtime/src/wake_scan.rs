use hull_core::Timestamp;
use jiff::SignedDuration;

#[cfg(test)]
mod tests;

/// Transient failures retry after 5, 10, 20, 40, 80, 160, then 300 seconds. The eighth failure
/// stops automatic retries and leaves the wake and its failure history for the host or lead.
const BASE_DELAY: SignedDuration = SignedDuration::from_secs(5);
const MAX_DELAY: SignedDuration = SignedDuration::from_secs(300);
const MAX_ATTEMPTS: u32 = 8;

/// Chooses a retry time from an injected clock and the persisted attempt count (one-based after
/// failure; zero counts as the first). Permanent failures and an exhausted budget stop retry.
pub(crate) fn decide_wake_retry(
    now: Timestamp,
    attempts: u32,
    retryable: bool,
) -> Option<Timestamp> {
    let attempts = attempts.max(1);
    if !retryable || attempts >= MAX_ATTEMPTS {
        return None;
    }
    let mut delay = BASE_DELAY;
    for _ in 1..attempts {
        delay = delay.checked_mul(2).unwrap_or(MAX_DELAY).min(MAX_DELAY);
    }
    now.as_utc()
        .checked_add(delay)
        .ok()
        .and_then(Timestamp::from_utc)
}
