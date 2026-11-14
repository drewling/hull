use super::{ProjectRuntimeContext, ProjectRuntimeContexts, Runtime, RuntimeError, StoreError};
use hull_core::{CommandId, ProjectId, Timestamp, WakeId};
use hull_runtime::{
    MAX_DUE_WAKE_PAGE_SIZE, WakeDispatchInput, WakeDispatchOutcome, WakeFailure, WakeRetryDecision,
};
use std::time::Duration;
use tokio::sync::oneshot;
pub(super) mod runtime_diagnostics;
#[cfg(test)]
mod tests;
use runtime_diagnostics::{
    Severity, report_runtime_error, report_wake_retry, report_wake_retry_persist_failed,
};

const WAKE_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct ScanReport {
    dispatched: usize,
}

enum ScanOutcome {
    Complete,
    Stopping,
    CursorStalled,
}

pub(super) async fn run(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    host_runtime: Runtime,
    host_route: Option<hull_runtime::RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    let (host_stop, host_receiver) = oneshot::channel();
    let host_task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(run_host_wakes(
        host_runtime,
        host_route,
        host_receiver,
    )));
    run_project_wakes(contexts, &mut stop).await;
    if host_stop.send(()).is_err() {
        tracing::debug!("host wake consumer already stopped");
    }
    if let Err(error) = host_task.await {
        tracing::error!(%error, "host wake consumer failed");
    }
}

async fn run_host_wakes(
    runtime: Runtime,
    route: Option<hull_runtime::RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    loop {
        if scan_host_wakes(&runtime, route.clone(), &mut stop).await {
            return;
        }
        tokio::select! {
            _ = &mut stop => return,
            () = tokio::time::sleep_until(tokio::time::Instant::now() + WAKE_POLL_INTERVAL) => {},
        }
    }
}

async fn run_project_wakes(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    stop: &mut oneshot::Receiver<()>,
) {
    loop {
        let changed = contexts.changed().notified();
        tokio::pin!(changed);
        let paused_projects = contexts.discover_due_projects().await;
        for context in contexts.opened().await {
            if shutdown_requested(stop) {
                return;
            }
            if !paused_projects.contains(&context.project)
                && scan_project_wakes(&context, stop).await
            {
                return;
            }
        }

        tokio::select! {
            _ = &mut *stop => return,
            () = tokio::time::sleep(WAKE_POLL_INTERVAL) => {},
            () = &mut changed => {},
        }
    }
}

async fn scan_project_wakes(
    context: &ProjectRuntimeContext,
    stop: &mut oneshot::Receiver<()>,
) -> bool {
    let project = context.project;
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
            return false;
        }
    };
    // Wake dispatch resolves the target seat's saved model selection in Runtime. The host route
    // snapshot is only a compatibility fallback, not a prerequisite or a source of request limits
    // for scheduled work.
    let scan_now = match context.runtime.scheduler_now() {
        Ok(now) => now,
        Err(error) => {
            report_runtime_error(Severity::Warning, Some(project), "wake_scan_clock", &error);
            return false;
        }
    };
    match scan_due_wakes(
        &context.runtime,
        Some(project),
        routes.default_route,
        scan_now,
        stop,
    )
    .await
    {
        Ok((ScanOutcome::Complete, report)) => {
            tracing::debug!(%project, dispatched = report.dispatched, "completed due-wake scan");
            false
        }
        Ok((ScanOutcome::Stopping, _)) => true,
        Ok((ScanOutcome::CursorStalled, report)) => {
            tracing::error!(%project, dispatched = report.dispatched, "wake scan cursor did not advance; remaining wakes are left pending");
            false
        }
        Err(error) => {
            report_runtime_error(Severity::Warning, Some(project), "wake_scan", &error);
            false
        }
    }
}

async fn scan_host_wakes(
    runtime: &Runtime,
    fallback_route: Option<hull_runtime::RouteId>,
    stop: &mut oneshot::Receiver<()>,
) -> bool {
    let route = match runtime.active_host_provider_route_settings() {
        Ok(Some(routes)) => routes.default_route,
        Ok(None) => fallback_route,
        Err(error) => {
            report_runtime_error(
                Severity::Warning,
                None,
                "active_provider_route_snapshot",
                &error,
            );
            return false;
        }
    };
    let now = match runtime.scheduler_now() {
        Ok(now) => now,
        Err(error) => {
            report_runtime_error(Severity::Warning, None, "wake_scan_clock", &error);
            return false;
        }
    };
    match scan_due_wakes(runtime, None, route, now, stop).await {
        Ok((ScanOutcome::Stopping, _)) => true,
        Ok((ScanOutcome::CursorStalled, _)) => {
            tracing::error!("host wake scan cursor did not advance");
            false
        }
        Err(error) => {
            report_runtime_error(Severity::Warning, None, "wake_scan", &error);
            false
        }
        Ok((ScanOutcome::Complete, _)) => false,
    }
}

async fn scan_due_wakes(
    runtime: &Runtime,
    project: Option<ProjectId>,
    route: Option<hull_runtime::RouteId>,
    scan_now: Timestamp,
    stop: &mut oneshot::Receiver<()>,
) -> Result<(ScanOutcome, ScanReport), RuntimeError> {
    let mut cursor: Option<WakeId> = None;
    let mut report = ScanReport::default();
    loop {
        if shutdown_requested(stop) {
            return Ok((ScanOutcome::Stopping, report));
        }
        let page = if let Some(project) = project {
            runtime
                .pending_wakes_due_page(project, scan_now, cursor, MAX_DUE_WAKE_PAGE_SIZE)
                .await?
        } else {
            runtime
                .pending_host_wakes_due_page(scan_now, cursor, MAX_DUE_WAKE_PAGE_SIZE)
                .await?
        };
        for wake in page.wakes {
            if shutdown_requested(stop) {
                return Ok((ScanOutcome::Stopping, report));
            }
            match runtime
                .dispatch_wake(WakeDispatchInput {
                    project,
                    wake: wake.clone(),
                    generate_command_id: CommandId::new(),
                    route: route.clone(),
                    effort: None,
                    max_output_tokens: None,
                })
                .await
            {
                Ok(WakeDispatchOutcome::Dispatched { wake, .. }) => {
                    tracing::debug!(?project, %wake, "host dispatched due wake");
                    report.dispatched += 1;
                }
                Ok(WakeDispatchOutcome::Stopped { .. }) => {}
                Ok(WakeDispatchOutcome::Unavailable { wake, reason }) => {
                    tracing::debug!(?project, %wake, ?reason, "wake remains pending until dispatch prerequisites are available");
                }
                Err(error) => {
                    if let Some(project) = project {
                        handle_dispatch_error(runtime, project, &wake, &error).await;
                    } else {
                        defer_host_dispatch_error(runtime, &wake, &error).await;
                    }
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

async fn defer_host_dispatch_error(
    runtime: &Runtime,
    attempted: &hull_runtime::WakeIntent,
    error: &RuntimeError,
) {
    if matches!(
        error,
        RuntimeError::Store(StoreError::OwnerBusy | StoreError::WakeNotEligible)
    ) {
        return;
    }
    report_runtime_error(Severity::Warning, None, "host_wake_dispatch", error);
    let now = runtime.scheduler_now().unwrap_or_else(|_| Timestamp::now());
    let mut cursor = None;
    loop {
        let page = match runtime
            .pending_host_wakes_due_page(now, cursor, MAX_DUE_WAKE_PAGE_SIZE)
            .await
        {
            Ok(page) => page,
            Err(read_error) => {
                report_runtime_error(Severity::Warning, None, "host_wake_retry_read", &read_error);
                return;
            }
        };
        if let Some(pending) = page.wakes.into_iter().find(|wake| wake.id == attempted.id) {
            // A concurrent claim or retry must not be overwritten by this failed attempt.
            if pending.revision != attempted.revision {
                return;
            }
            match runtime
                .defer_wake_failure(pending, WakeFailure::Transient, now)
                .await
            {
                Ok(WakeRetryDecision::RetryAt(retry_at)) => {
                    tracing::warn!(wake = %attempted.id, %retry_at, "host wake retry deferred");
                }
                Ok(WakeRetryDecision::Stop) => {
                    tracing::error!(wake = %attempted.id, "host wake retries exhausted");
                }
                Err(defer_error) => report_runtime_error(
                    Severity::Warning,
                    None,
                    "host_wake_retry_persist",
                    &defer_error,
                ),
            }
            return;
        }
        let Some(next) = page.next_cursor else {
            return;
        };
        if cursor == Some(next) {
            tracing::error!("host wake retry cursor did not advance");
            return;
        }
        cursor = Some(next);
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
            StoreError::OwnerBusy
                | StoreError::WakeNotEligible
                | StoreError::WorkBlocked
                | StoreError::ProjectArchived
        )
    ) {
        tracing::debug!(project = %project, wake = %wake.id, "wake could not be dispatched in its current state and remains available for a later scan");
        return;
    }

    let failed_at = runtime.scheduler_now().unwrap_or_else(|_| Timestamp::now());
    match runtime
        .defer_wake_failure(wake.clone(), WakeFailure::Transient, failed_at)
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
