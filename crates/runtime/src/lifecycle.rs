//! Store-independent lifecycle policy calculations for F5b.
//!
//! The caller supplies the observation time, making decisions deterministic in tests and after
//! restart. This module does not read or mutate `Store` state. `Runtime` must remain awake whenever
//! the startup observation is incomplete or any work/control blocker exists.

use chrono::Duration;
use hull_core::Timestamp;

/// Reasons a seat or rig cannot safely enter dormancy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IdleBlockers {
    /// The startup/recovery observation was complete and within its configured bound.
    pub snapshot_complete: bool,
    /// A provider attempt or run is still active.
    pub active_runs: usize,
    /// Effects are admitted or have unresolved outcomes.
    pub unsettled_effects: usize,
    /// Queued task obligations still need this seat or rig.
    pub pending_obligations: usize,
    /// A human currently owns an unexpired control lease.
    pub human_control_lease: bool,
    /// Wakes are due now or are otherwise eligible for dispatch.
    pub eligible_wakes: usize,
}

impl IdleBlockers {
    fn prevents_dormancy(self) -> bool {
        !self.snapshot_complete
            || self.active_runs > 0
            || self.unsettled_effects > 0
            || self.pending_obligations > 0
            || self.human_control_lease
            || self.eligible_wakes > 0
    }
}

/// Configuration used by the pure idle state calculation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IdlePolicy {
    pub enabled: bool,
    /// Duration without meaningful activity before the seat or rig may become dormant.
    pub idle_after: Duration,
}

/// Decision for an idle-eligible owner at one injected UTC observation time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleDecision {
    /// Stay awake because policy is disabled, evidence is incomplete, or work/control blocks idle.
    Awake,
    /// Persist or retain an idle-pending state and schedule another check at this UTC deadline.
    IdlePending { dormant_at: Timestamp },
    /// Persist dormancy. Caller must still atomically fence ownership before releasing resources.
    Dormant,
}

/// Calculates the idle state without reading a clock or touching persistence.
///
/// `None` activity, incomplete startup data, or any blocker is handled conservatively as awake.
#[must_use]
pub fn decide_idle(
    now: Timestamp,
    policy: IdlePolicy,
    last_activity: Option<Timestamp>,
    blockers: IdleBlockers,
) -> IdleDecision {
    if !policy.enabled || policy.idle_after < Duration::zero() || blockers.prevents_dormancy() {
        return IdleDecision::Awake;
    }
    let Some(last_activity) = last_activity else {
        return IdleDecision::Awake;
    };
    let Some(dormant_at) = last_activity
        .as_utc()
        .checked_add_signed(policy.idle_after)
        .map(Timestamp::from_utc)
    else {
        return IdleDecision::Awake;
    };
    if now >= dormant_at {
        IdleDecision::Dormant
    } else {
        IdleDecision::IdlePending { dormant_at }
    }
}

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

    fn clear() -> IdleBlockers {
        IdleBlockers {
            snapshot_complete: true,
            ..IdleBlockers::default()
        }
    }

    #[test]
    fn idle_state_table_uses_injected_time_and_exact_deadline() {
        let now = now();
        let last = shift(now, -Duration::seconds(9));
        let policy = IdlePolicy {
            enabled: true,
            idle_after: Duration::seconds(10),
        };
        let pending_at = shift(now, Duration::seconds(1));
        assert_eq!(
            decide_idle(now, policy, Some(last), clear()),
            IdleDecision::IdlePending {
                dormant_at: pending_at
            }
        );
        assert_eq!(
            decide_idle(pending_at, policy, Some(last), clear()),
            IdleDecision::Dormant
        );
        assert_eq!(
            decide_idle(
                now,
                IdlePolicy {
                    enabled: false,
                    ..policy
                },
                Some(last),
                clear()
            ),
            IdleDecision::Awake
        );
        assert_eq!(decide_idle(now, policy, None, clear()), IdleDecision::Awake);
        assert_eq!(
            decide_idle(
                now,
                IdlePolicy {
                    enabled: true,
                    idle_after: Duration::seconds(-1),
                },
                Some(shift(now, -Duration::days(1))),
                clear(),
            ),
            IdleDecision::Awake
        );
    }

    #[test]
    fn every_work_control_or_incomplete_snapshot_blocks_dormancy() {
        let now = now();
        let policy = IdlePolicy {
            enabled: true,
            idle_after: Duration::zero(),
        };
        for blockers in [
            IdleBlockers::default(),
            IdleBlockers {
                snapshot_complete: true,
                active_runs: 1,
                ..IdleBlockers::default()
            },
            IdleBlockers {
                snapshot_complete: true,
                unsettled_effects: 1,
                ..IdleBlockers::default()
            },
            IdleBlockers {
                snapshot_complete: true,
                pending_obligations: 1,
                ..IdleBlockers::default()
            },
            IdleBlockers {
                snapshot_complete: true,
                human_control_lease: true,
                ..IdleBlockers::default()
            },
            IdleBlockers {
                snapshot_complete: true,
                eligible_wakes: 1,
                ..IdleBlockers::default()
            },
        ] {
            assert_eq!(
                decide_idle(now, policy, Some(shift(now, -Duration::days(1))), blockers),
                IdleDecision::Awake
            );
        }
    }

    #[test]
    fn default_wake_backoff_is_bounded_and_stops_after_eight_failures() {
        let now = now();
        let policy = WakeBackoffPolicy::default();
        let expected_seconds = [5, 10, 20, 40, 80, 160, 300];
        assert_eq!(policy.max_attempts, 8);
        for (index, seconds) in expected_seconds.into_iter().enumerate() {
            assert_eq!(
                decide_wake_retry(now, (index + 1) as u32, true, policy),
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

    #[test]
    fn wake_backoff_is_injected_bounded_and_stops_when_exhausted() {
        let now = now();
        let policy = WakeBackoffPolicy {
            base_delay: Duration::seconds(5),
            max_delay: Duration::seconds(12),
            max_attempts: 4,
        };
        assert_eq!(
            decide_wake_retry(now, 1, true, policy),
            WakeRetryDecision::RetryAt(shift(now, Duration::seconds(5)))
        );
        assert_eq!(
            decide_wake_retry(now, 0, true, policy),
            WakeRetryDecision::RetryAt(shift(now, Duration::seconds(5)))
        );
        assert_eq!(
            decide_wake_retry(now, 2, true, policy),
            WakeRetryDecision::RetryAt(shift(now, Duration::seconds(10)))
        );
        assert_eq!(
            decide_wake_retry(now, 3, true, policy),
            WakeRetryDecision::RetryAt(shift(now, Duration::seconds(12)))
        );
        assert_eq!(
            decide_wake_retry(
                now,
                40,
                true,
                WakeBackoffPolicy {
                    max_attempts: 100,
                    ..policy
                },
            ),
            WakeRetryDecision::RetryAt(shift(now, Duration::seconds(12)))
        );
        assert_eq!(
            decide_wake_retry(now, 4, true, policy),
            WakeRetryDecision::Stop
        );
        assert_eq!(
            decide_wake_retry(now, 1, false, policy),
            WakeRetryDecision::Stop
        );
        assert_eq!(
            decide_wake_retry(
                now,
                1,
                true,
                WakeBackoffPolicy {
                    max_attempts: 0,
                    ..policy
                },
            ),
            WakeRetryDecision::Stop
        );
        assert_eq!(
            decide_wake_retry(
                now,
                1,
                true,
                WakeBackoffPolicy {
                    base_delay: Duration::zero(),
                    max_delay: Duration::zero(),
                    max_attempts: 4,
                },
            ),
            WakeRetryDecision::Stop
        );
    }
}
