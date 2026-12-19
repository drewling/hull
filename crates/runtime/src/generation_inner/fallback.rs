use crate::{ProviderRegistration, ProviderRequestDefaults, Route, Runtime, RuntimeError};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};
use hull_providers::{CredentialRef, FailureKind, ProviderError};
use std::{collections::HashSet, time::Duration};
use tokio::time::Instant;

const MAX_CONNECTION_RETRIES: u8 = 4;
const MAX_RECOVERY_TIME: Duration = Duration::from_secs(180);
/// Route switches stop once a run's attempt number reaches this.
const MAX_ROUTE_ATTEMPTS: u32 = 3;

type Fallback = (Route, ProviderRegistration, ProviderRequestDefaults);

pub(super) enum Recovery {
    /// Retry the same route after the delay; `retry` counts from 1.
    Wait {
        retry: u8,
        delay: Duration,
    },
    Switch(Box<Fallback>),
    Fail,
}

/// Recovery from provider failures that happened before any output, reset by a successful turn.
#[derive(Default)]
pub(super) struct RouteRecovery {
    retries: u8,
    started: Option<Instant>,
    failed_connections: HashSet<(String, Option<CredentialRef>)>,
}

impl RouteRecovery {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Waits on the same connection while that fits the recovery budget, otherwise moves to
    /// an independent route.
    pub(super) fn next(
        &mut self,
        error: &ProviderError,
        route: &Route,
        attempt: AttemptId,
        fallbacks: &mut impl Iterator<Item = Fallback>,
    ) -> Recovery {
        if let Some(delay) = connection_retry_delay(error, self.retries) {
            let started = *self.started.get_or_insert_with(Instant::now);
            if started.elapsed().saturating_add(delay) <= MAX_RECOVERY_TIME {
                self.retries += 1;
                return Recovery::Wait {
                    retry: self.retries,
                    delay,
                };
            }
            if matches!(
                error.response_cause(),
                ProviderError::RateLimited {
                    retry_after: Some(_)
                } | ProviderError::ServiceUnavailable { .. }
            ) {
                return Recovery::Fail;
            }
        }
        let out_of_tokens = matches!(error, ProviderError::MaxTokens { .. });
        if !(out_of_tokens
            || matches!(
                error.failure_kind(),
                FailureKind::RateLimited | FailureKind::Transient
            ))
            || attempt.get() >= MAX_ROUTE_ATTEMPTS
            || self
                .started
                .is_some_and(|started| started.elapsed() >= MAX_RECOVERY_TIME)
        {
            return Recovery::Fail;
        }
        let next = if out_of_tokens {
            fallbacks.next()
        } else {
            self.failed_connections.insert(connection(route));
            fallbacks
                .find(|(candidate, _, _)| !self.failed_connections.contains(&connection(candidate)))
        };
        match next {
            Some(next) => {
                self.started.get_or_insert_with(Instant::now);
                Recovery::Switch(Box::new(next))
            }
            None => Recovery::Fail,
        }
    }
}

// Each model alias has its own provider ID, even when it shares a connection.
fn connection(route: &Route) -> (String, Option<CredentialRef>) {
    (
        route.endpoint().trim_end_matches('/').to_owned(),
        route.credential.clone(),
    )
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

pub(super) async fn advance(
    runtime: &Runtime,
    run: RunId,
    previous: &Route,
    next: &Route,
    failure: &str,
) -> Result<AttemptId, RuntimeError> {
    let notice = Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: format!(
                "Hull couldn't get a response from {} ({failure}). It will try {} instead.",
                previous.model, next.model,
            ),
        }],
    );
    let route_id = next.id.as_str().to_owned();
    let model = next.model.clone();
    let attempt = runtime
        .store_call(move |store| store.switch_route(run, &route_id, &model, &notice))
        .await?;
    runtime.inner.tool_activity.set_attempt(run, attempt);
    Ok(attempt)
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
}
