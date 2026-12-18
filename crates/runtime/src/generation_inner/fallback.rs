use crate::{Route, Runtime, RuntimeError};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunId};
use hull_providers::{FailureKind, ProviderError};
use std::time::Duration;

pub(super) const MAX_CONNECTION_RETRIES: u8 = 4;
pub(super) const MAX_RECOVERY_TIME: Duration = Duration::from_secs(180);

// Each model alias has its own provider ID, even when it shares a connection.
pub(super) fn connection(route: &Route) -> (String, Option<hull_providers::CredentialRef>) {
    (
        route.endpoint().trim_end_matches('/').to_owned(),
        route.credential.clone(),
    )
}

/// The request has not produced output, so retrying it cannot repeat a tool or reply.
pub(super) fn connection_retry_delay(error: &ProviderError, retry: u8) -> Option<Duration> {
    if retry >= MAX_CONNECTION_RETRIES {
        return None;
    }
    let delay = Duration::from_secs(5_u64 << retry);
    match error.response_cause() {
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
                    retry_after: Some(Duration::from_secs(60)),
                },
                0,
            ),
            Some(Duration::from_secs(60))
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
    }
}
