use super::{ProjectRuntimeContexts, Runtime, RuntimeError, StoreError};
use hull_core::{CommandId, ProjectId, Timestamp, WakeId};
use hull_runtime::{
    CommitReceipt, MAX_DUE_WAKE_PAGE_SIZE, WakeBackoffPolicy, WakeDispatchInput,
    WakeDispatchOutcome, WakeFailure, WakeRetryDecision,
};
use std::time::Duration;
use tokio::sync::oneshot;
#[path = "runtime_diagnostics.rs"]
pub(super) mod runtime_diagnostics;
use runtime_diagnostics::{
    Severity, report_runtime_error, report_wake_retry, report_wake_retry_persist_failed,
};

const WAKE_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct ScanReport {
    receipts: Vec<CommitReceipt>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScanOutcome {
    Complete,
    Stopping,
    CursorStalled,
}

pub(super) async fn run(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    holder: String,
    mut stop: oneshot::Receiver<()>,
) {
    loop {
        let changed = contexts.changed().notified();
        tokio::pin!(changed);
        let paused_projects = contexts.discover_due_projects().await;
        for context in contexts.opened().await {
            if shutdown_requested(&mut stop) {
                return;
            }
            let project = context.project;
            if paused_projects.contains(&project) {
                continue;
            }
            let routes = match context.runtime.active_host_provider_route_settings() {
                Ok(Some(routes)) => routes,
                Ok(None) => context.route_settings.clone(),
                Err(error) => {
                    report_runtime_error(
                        Severity::Warning,
                        Some(project),
                        "active_provider_route_snapshot",
                        &error,
                    );
                    continue;
                }
            };
            let (Some(route), Some(route_source)) = (routes.default_route, routes.route_source)
            else {
                tracing::warn!(%project, "automatic wake delivery is paused because no host route is configured");
                continue;
            };
            let defaults = routes
                .request_defaults
                .iter()
                .find(|(configured_route, _)| configured_route == &route)
                .map(|(_, defaults)| *defaults);
            let scan_now = match context.runtime.scheduler_now() {
                Ok(now) => now,
                Err(error) => {
                    report_runtime_error(
                        Severity::Warning,
                        Some(project),
                        "wake_scan_clock",
                        &error,
                    );
                    continue;
                }
            };
            match scan_due_wakes(
                &context.runtime,
                project,
                &holder,
                route,
                route_source,
                defaults,
                scan_now,
                MAX_DUE_WAKE_PAGE_SIZE,
                &mut stop,
            )
            .await
            {
                Ok((ScanOutcome::Complete, report)) => {
                    tracing::debug!(%project, dispatched = report.receipts.len(), "completed due-wake scan");
                }
                Ok((ScanOutcome::Stopping, _)) => return,
                Ok((ScanOutcome::CursorStalled, report)) => {
                    tracing::error!(%project, dispatched = report.receipts.len(), "wake scan cursor did not advance; remaining wakes are left pending");
                }
                Err(error) => {
                    report_runtime_error(Severity::Warning, Some(project), "wake_scan", &error);
                }
            }
        }

        tokio::select! {
            _ = &mut stop => return,
            () = tokio::time::sleep(WAKE_POLL_INTERVAL) => {},
            () = &mut changed => {},
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn scan_due_wakes(
    runtime: &Runtime,
    project: ProjectId,
    holder: &str,
    route: hull_runtime::RouteId,
    route_source: hull_core::SourceRevision,
    defaults: Option<hull_runtime::ProviderRequestDefaults>,
    scan_now: Timestamp,
    limit: usize,
    stop: &mut oneshot::Receiver<()>,
) -> Result<(ScanOutcome, ScanReport), RuntimeError> {
    let mut cursor: Option<WakeId> = None;
    let mut report = ScanReport::default();
    loop {
        if shutdown_requested(stop) {
            return Ok((ScanOutcome::Stopping, report));
        }
        let page = runtime
            .pending_wakes_due_page(project, scan_now, cursor, limit)
            .await?;
        for wake in page.wakes {
            if shutdown_requested(stop) {
                return Ok((ScanOutcome::Stopping, report));
            }
            let dispatch_now = runtime.scheduler_now()?;
            let expires_at = Timestamp::from_utc(
                dispatch_now.as_utc()
                    + chrono::Duration::seconds(hull_runtime::WAKE_OWNER_LEASE_SECONDS),
            );
            match runtime
                .dispatch_wake(WakeDispatchInput {
                    project,
                    wake: wake.clone(),
                    claim_command_id: CommandId::new(),
                    generate_command_id: CommandId::new(),
                    holder: holder.to_owned(),
                    now: dispatch_now,
                    expires_at,
                    route: route.clone(),
                    route_source: route_source.clone(),
                    effort: defaults.and_then(|value| value.effort),
                    max_output_tokens: defaults.and_then(|value| value.max_output_tokens),
                })
                .await
            {
                Ok(WakeDispatchOutcome::Dispatched { wake, receipt }) => {
                    tracing::debug!(%project, %wake, "host dispatched due wake");
                    report.receipts.push(receipt);
                }
                Ok(WakeDispatchOutcome::Unavailable { wake, reason }) => {
                    tracing::debug!(%project, %wake, ?reason, "wake remains pending until dispatch prerequisites are available");
                }
                Err(error) => {
                    handle_dispatch_error(runtime, project, &wake, &error).await;
                }
            }
        }
        let Some(next_cursor) = page.next_cursor else {
            return Ok((ScanOutcome::Complete, report));
        };
        if cursor == Some(next_cursor) {
            return Ok((ScanOutcome::CursorStalled, report));
        }
        cursor = Some(next_cursor);
    }
}

async fn handle_dispatch_error(
    runtime: &Runtime,
    project: ProjectId,
    wake: &hull_runtime::WakeIntent,
    error: &RuntimeError,
) {
    if matches!(
        error,
        RuntimeError::Store(
            StoreError::WakeAlreadyClaimed
                | StoreError::ControlBlocked
                | StoreError::HumanControlActive
                | StoreError::WakeNotEligible
                | StoreError::WorkBlocked
                | StoreError::ProjectArchived
        )
    ) {
        tracing::debug!(project = %project, wake = %wake.id, "wake was not claimed by this host and remains available for a later scan");
        return;
    }

    let failed_at = runtime.scheduler_now().unwrap_or_else(|_| Timestamp::now());
    match runtime
        .defer_wake_failure(
            CommandId::new(),
            wake.clone(),
            WakeFailure::Transient,
            failed_at,
            WakeBackoffPolicy::default(),
        )
        .await
    {
        Ok(WakeRetryDecision::RetryAt(next_attempt_at)) => report_wake_retry(
            Severity::Warning,
            project,
            wake.id,
            "wake_dispatch_deferred",
            error,
            Some(next_attempt_at),
        ),
        Ok(WakeRetryDecision::Stop) => report_wake_retry(
            Severity::Error,
            project,
            wake.id,
            "wake_retries_exhausted",
            error,
            None,
        ),
        Err(defer_error) => report_wake_retry_persist_failed(project, wake.id, error, &defer_error),
    }
}

fn shutdown_requested(stop: &mut oneshot::Receiver<()>) -> bool {
    matches!(
        stop.try_recv(),
        Ok(()) | Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    )
}

#[cfg(test)]
#[path = "wake_consumer/tests.rs"]
mod tests;
