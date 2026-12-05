use crate::{
    MAX_DUE_WAKE_PAGE_SIZE, ProjectRuntimeContexts, RouteId, Runtime, RuntimeError,
    RuntimeStoreErrorKind, WakeDispatchInput, WakeDispatchOutcome,
    wake_diagnostics::{
        Severity, report_runtime_error, report_wake_retry, report_wake_retry_persist_failed,
    },
};
use hull_core::{ProjectId, Timestamp, WakeFailure, WakeId, WakeIntent};
use jiff::SignedDuration;
use std::time::Duration;
use tokio::sync::oneshot;

#[cfg(test)]
mod tests;

pub(crate) const WAKE_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct ScanReport {
    dispatched: usize,
}

pub enum ScanOutcome {
    Complete,
    Stopping,
}

impl Runtime {
    /// Reads one bounded project-discovery page for the wake supervisor.
    ///
    /// # Errors
    /// Returns the project-list read error so the supervisor can restart the sweep.
    pub async fn wake_discovery_page(
        &self,
        offset: usize,
    ) -> Result<hull_core::ProjectListPage, RuntimeError> {
        let mut page = self.list_projects(offset, 100).await?;
        if page.next_offset.is_some_and(|next| next <= offset) {
            tracing::error!(
                offset,
                "project discovery pagination stalled; restarting the sweep"
            );
            page.next_offset = None;
        }
        Ok(page)
    }

    /// Checks one selected project's due work at the supervisor's scan cutoff.
    pub async fn project_has_due_wakes(&self, project: ProjectId, cutoff: Timestamp) -> bool {
        match self.pending_wakes_due_page(project, cutoff, None, 1).await {
            Ok(page) => !page.wakes.is_empty(),
            Err(error) => {
                report_runtime_error(
                    Severity::Warning,
                    Some(project),
                    "project_wake_due_query",
                    &error,
                );
                false
            }
        }
    }

    /// Polls host wakes independently of project discovery. On stop, any admitted
    /// dispatch drains before this future returns.
    pub(crate) async fn run_host_wakes(
        &self,
        fallback_route: Option<RouteId>,
        mut stop: oneshot::Receiver<()>,
    ) {
        loop {
            if self
                .scan_scheduled_wakes(None, fallback_route.clone(), &mut stop)
                .await
            {
                return;
            }
            tokio::select! {
                _ = &mut stop => return,
                () = tokio::time::sleep_until(tokio::time::Instant::now() + WAKE_POLL_INTERVAL) => {},
            }
        }
    }

    /// Runs a due-wake scan with a fixed cutoff, using the active route when available.
    /// Returns true when the caller requested a stop. An admitted dispatch is never interrupted
    /// by the stop receipt.
    pub async fn scan_scheduled_wakes(
        &self,
        project: Option<ProjectId>,
        fallback_route: Option<RouteId>,
        stop: &mut oneshot::Receiver<()>,
    ) -> bool {
        let route = match self.active_host_provider_route_settings() {
            Ok(Some(routes)) => routes.default_route,
            Ok(None) => fallback_route,
            Err(error) => {
                report_runtime_error(
                    Severity::Warning,
                    project,
                    "active_provider_route_snapshot",
                    &error,
                );
                return false;
            }
        };
        match scan_due_wakes(self, project, route, Timestamp::now(), stop).await {
            Ok((ScanOutcome::Stopping, _)) => true,
            Ok((ScanOutcome::Complete, report)) => {
                if let Some(project) = project {
                    tracing::debug!(%project, dispatched = report.dispatched, "completed due-wake scan");
                }
                false
            }
            Err(error) => {
                report_runtime_error(Severity::Warning, project, "wake_scan", &error);
                false
            }
        }
    }
}

pub async fn scan_due_wakes(
    runtime: &Runtime,
    project: Option<ProjectId>,
    route: Option<RouteId>,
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
        cursor = Some(next_cursor);
    }
}

pub async fn defer_host_dispatch_error(
    runtime: &Runtime,
    attempted: &WakeIntent,
    error: &RuntimeError,
) {
    if matches!(
        error.store_error_kind(),
        Some(RuntimeStoreErrorKind::OwnerBusy | RuntimeStoreErrorKind::WakeNotEligible)
    ) {
        return;
    }
    report_runtime_error(Severity::Warning, None, "host_wake_dispatch", error);
    // Store atomically rejects a wake already claimed or changed since this scan.
    match runtime
        .defer_wake_failure(attempted.clone(), WakeFailure::Transient, Timestamp::now())
        .await
    {
        Ok(Some(retry_at)) => {
            tracing::warn!(wake = %attempted.id, %retry_at, "host wake retry deferred");
        }
        Ok(None) => {
            tracing::error!(wake = %attempted.id, "host wake retries exhausted");
        }
        Err(error)
            if error.is_revision_conflict()
                || matches!(
                    error.store_error_kind(),
                    Some(RuntimeStoreErrorKind::WakeNotEligible)
                ) => {}
        Err(defer_error) => report_runtime_error(
            Severity::Warning,
            None,
            "host_wake_retry_persist",
            &defer_error,
        ),
    }
}

pub async fn handle_dispatch_error(
    runtime: &Runtime,
    project: ProjectId,
    wake: &WakeIntent,
    error: &RuntimeError,
) {
    if error.is_project_archived()
        || matches!(
            error.store_error_kind(),
            Some(
                RuntimeStoreErrorKind::OwnerBusy
                    | RuntimeStoreErrorKind::WakeNotEligible
                    | RuntimeStoreErrorKind::WorkBlocked
            )
        )
    {
        tracing::debug!(project = %project, wake = %wake.id, "wake could not be dispatched in its current state and remains available for a later scan");
        return;
    }

    let failed_at = Timestamp::now();
    match runtime
        .defer_wake_failure(wake.clone(), WakeFailure::Transient, failed_at)
        .await
    {
        Ok(Some(next_attempt_at)) => report_wake_retry(
            Severity::Warning,
            project,
            wake.id,
            "wake_dispatch_deferred",
            error,
            Some(next_attempt_at),
        ),
        Ok(None) => report_wake_retry(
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

#[cfg(test)]
mod backoff_tests {
    use super::*;
    fn now() -> Timestamp {
        Timestamp::from_utc(jiff::Timestamp::new(1_800_000_000, 0).unwrap()).unwrap()
    }

    fn shift(timestamp: Timestamp, by: SignedDuration) -> Timestamp {
        Timestamp::from_utc(timestamp.as_utc().checked_add(by).unwrap()).unwrap()
    }

    #[test]
    fn default_wake_backoff_is_bounded_and_stops_after_eight_failures() {
        let now = now();
        let expected_seconds = [5, 10, 20, 40, 80, 160, 300];
        for (attempt, seconds) in (1_u32..=7).zip(expected_seconds) {
            assert_eq!(
                decide_wake_retry(now, attempt, true),
                Some(shift(now, SignedDuration::from_secs(seconds)))
            );
        }
        assert_eq!(decide_wake_retry(now, 8, true), None);
        assert_eq!(decide_wake_retry(now, 1, false), None);
    }
}

/// Supervises independent host and project wake scans until the host signals stop.
/// Admitted dispatches drain before returning.
pub async fn run_wake_consumer(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    host_runtime: Runtime,
    host_route: Option<RouteId>,
    mut stop: oneshot::Receiver<()>,
) {
    let (host_stop, host_receiver) = oneshot::channel();
    let host_task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn({
        let runtime = host_runtime.clone();
        async move { runtime.run_host_wakes(host_route, host_receiver).await }
    }));
    run_project_wakes(contexts, &host_runtime, &mut stop).await;
    if host_stop.send(()).is_err() {
        tracing::debug!("host wake consumer already stopped");
    }
    if let Err(error) = host_task.await {
        tracing::error!(%error, "host wake consumer failed");
    }
}

async fn run_project_wakes(
    contexts: std::sync::Arc<ProjectRuntimeContexts>,
    runtime: &Runtime,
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
                && runtime
                    .scan_scheduled_wakes(
                        Some(context.project),
                        context.route_settings.default_route,
                        stop,
                    )
                    .await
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
