use hull_core::RunId;
use hull_providers::{FailureKind, ProviderError};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const MAX_CONNECTION_RETRIES: u8 = 4;
const MAX_RECOVERY_TIME: Duration = Duration::from_secs(180);

pub(super) enum Recovery {
    /// Retry the selected route after the delay. `retry` counts from one.
    Wait {
        retry: u8,
        delay: Duration,
    },
    Fail,
}

/// Recovery from provider failures on the selected route, reset by a successful turn.
#[derive(Default)]
pub(super) struct RouteRecovery {
    retries: u8,
    started: Option<Instant>,
    output_started: bool,
}

impl RouteRecovery {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Waits on the selected route while that fits the recovery budget, otherwise fails.
    pub(super) fn next(&mut self, error: &ProviderError, activity_started: bool) -> Recovery {
        self.output_started |= activity_started;
        // A dropped connection and an overload reported mid-reply are equally temporary.
        if self.output_started && error.failure_kind() != FailureKind::Transient {
            return Recovery::Fail;
        }
        if let Some(delay) = connection_retry_delay(error, self.retries) {
            let started = *self.started.get_or_insert_with(Instant::now);
            if started.elapsed().saturating_add(delay) <= MAX_RECOVERY_TIME {
                self.retries += 1;
                tracing::info!(name: "hull.timing.provider_retry",
                    stage = "provider_retry",
                    retry = self.retries,
                    delay_ms = delay.as_millis(),
                    "waiting to retry the selected route"
                );
                return Recovery::Wait {
                    retry: self.retries,
                    delay,
                };
            }
        }
        Recovery::Fail
    }
}

/// How waiting on a failed provider call ended.
pub(super) enum Waited {
    Retry,
    Stopped,
    Failed,
}

impl crate::Runtime {
    /// Waits for whatever lets the failed request go again and says so in the chat. The request
    /// being repeated ran no tool. With no connection a run whose provider needs it waits for one
    /// and spends no retries; otherwise `recovery` sets the limit.
    pub(super) async fn wait_to_retry(
        &self,
        run: RunId,
        endpoint: &str,
        recovery: &mut RouteRecovery,
        error: &ProviderError,
        activity_started: bool,
        cancellation: &CancellationToken,
    ) -> Waited {
        let say = |status| self.inner.tool_activity.set_provider_status(run, status);
        if error.failure_kind() == FailureKind::Transient
            && !hull_providers::loopback_endpoint(endpoint)
            && let Some(mut network) = self.offline_network()
        {
            say(Some("Waiting for your internet connection".into()));
            let back = tokio::select! {
                () = cancellation.cancelled() => return Waited::Stopped,
                changed = network.wait_for(|online| *online) => changed.is_ok(),
            };
            say(None);
            if back {
                recovery.reset();
                return Waited::Retry;
            }
        }
        let Recovery::Wait { retry, delay } = recovery.next(error, activity_started) else {
            return Waited::Failed;
        };
        say(Some(format!("Retry {retry} after {}s", delay.as_secs())));
        tokio::select! {
            () = cancellation.cancelled() => Waited::Stopped,
            () = tokio::time::sleep(delay) => {
                say(None);
                Waited::Retry
            }
        }
    }
}

/// The request has not produced output, so retrying it cannot repeat a tool or reply.
fn connection_retry_delay(error: &ProviderError, retry: u8) -> Option<Duration> {
    if retry >= MAX_CONNECTION_RETRIES {
        return None;
    }
    let delay = Duration::from_secs(5_u64 << retry);
    match error.response_cause() {
        ProviderError::ServiceUnavailable { retry_after } => Some((*retry_after).max(delay)),
        error if error.failure_kind() == FailureKind::Transient => Some(delay),
        ProviderError::RateLimited { retry_after } => Some(retry_after.unwrap_or(delay).max(delay)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_safe_connection_failures_on_the_bounded_schedule() {
        assert_eq!(
            connection_retry_delay(&ProviderError::Transient, 0),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            connection_retry_delay(&ProviderError::Transient, 3),
            Some(Duration::from_secs(40))
        );
        assert_eq!(connection_retry_delay(&ProviderError::Transient, 4), None);
        assert_eq!(
            connection_retry_delay(&ProviderError::InvalidRequest, 0),
            None
        );
    }

    #[test]
    fn retry_after_never_shortens_the_connection_backoff() {
        assert_eq!(
            connection_retry_delay(
                &ProviderError::RateLimited {
                    retry_after: Some(Duration::from_secs(1)),
                },
                0,
            ),
            Some(Duration::from_secs(5))
        );
    }

    #[test]
    fn retry_after_survives_a_reported_response_wrapper() {
        let error = ProviderError::Reported {
            message: "busy".into(),
            source: Box::new(ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(60)),
            }),
        };
        assert_eq!(
            connection_retry_delay(&error, 0),
            Some(Duration::from_secs(60))
        );
        let unavailable = ProviderError::ServiceUnavailable {
            retry_after: Duration::from_secs(60),
        };
        assert_eq!(
            connection_retry_delay(&unavailable, 0),
            Some(Duration::from_secs(60))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn interrupted_output_retries_only_the_selected_route() {
        let mut recovery = RouteRecovery::default();
        let error = ProviderError::StreamEndedDuringToolCall;
        for activity_started in [true, false, false, false] {
            assert!(matches!(
                recovery.next(&error, activity_started),
                Recovery::Wait { .. }
            ));
        }
        assert!(matches!(recovery.next(&error, false), Recovery::Fail));
    }

    #[test]
    fn an_overload_after_output_retries_and_a_refused_sign_in_does_not() {
        let overload = ProviderError::Reported {
            message: "Overloaded".into(),
            source: Box::new(ProviderError::Transient),
        };
        assert!(matches!(
            RouteRecovery::default().next(&overload, true),
            Recovery::Wait { .. }
        ));
        assert!(matches!(
            RouteRecovery::default().next(&ProviderError::Authentication, false),
            Recovery::Fail
        ));
    }

    #[test]
    fn max_tokens_never_selects_another_route() {
        let mut recovery = RouteRecovery::default();
        assert!(matches!(
            recovery.next(
                &ProviderError::MaxTokens {
                    max_output_tokens: 1
                },
                false
            ),
            Recovery::Fail
        ));
    }
}
