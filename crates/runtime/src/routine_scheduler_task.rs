use hull_core::AdmitScheduledOccurrenceInput;
use hull_core::{ProjectId, RoutineId, Timestamp};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const PROJECT_PAGE_SIZE: usize = 100;
const ROUTINE_PAGE_SIZE: usize = 200;
const CLOCK_RESYNC_SECONDS: i64 = 60;

impl crate::Runtime {
    /// Starts the single Runtime-owned scheduler on the current Tokio driver.
    ///
    /// Repeated calls are idempotent. Routine edits, shutdown, due deadlines, and the bounded
    /// wall-clock resynchronization all wake the same task.
    ///
    /// # Errors
    /// Returns an error if the Runtime scheduler state lock is poisoned or Tokio is not running.
    pub fn start_routine_scheduler(&self) -> Result<(), crate::RuntimeError> {
        let mut task = self
            .inner
            .routine_scheduler_task
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        if task.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return Ok(());
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        let weak = Arc::downgrade(&self.inner);
        let changed = Arc::clone(&self.inner.routine_scheduler_changed);
        let stop = self.inner.routine_scheduler_stop.clone();
        *task = Some(handle.spawn(async move {
            scheduler_loop(weak, changed, stop).await;
        }));
        Ok(())
    }

    pub(crate) async fn stop_routine_scheduler(&self) -> Result<(), crate::RuntimeError> {
        let task = self
            .inner
            .routine_scheduler_task
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?
            .take();
        self.inner.routine_scheduler_stop.cancel();
        if let Some(task) = task {
            task.await
                .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        }
        Ok(())
    }
}

async fn scheduler_loop(
    runtime: Weak<crate::RuntimeInner>,
    changed: Arc<tokio::sync::Notify>,
    stop: CancellationToken,
) {
    let mut pending: HashMap<(ProjectId, RoutineId), AdmitScheduledOccurrenceInput> =
        HashMap::new();
    let mut pending_deadline = None;
    loop {
        if pending_deadline.is_some_and(|deadline| deadline <= Timestamp::now()) {
            pending_deadline = None;
        }
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let Some(inner) = runtime.upgrade() else {
            return;
        };
        if stop.is_cancelled() {
            return;
        }
        let host = crate::Runtime { inner };
        host.rewrite_due_user_profile(&changed, &stop).await;
        let now = Timestamp::now();
        let scanned_deadline = match scan_and_fire(&host, now, &mut pending, &stop).await {
            Ok(deadline) => deadline,
            Err(_) => resync_deadline(now),
        };
        if let Some(deadline) = scanned_deadline {
            pending_deadline =
                Some(pending_deadline.map_or(deadline, |current: Timestamp| current.min(deadline)));
        }
        drop(host);

        if runtime.upgrade().is_none() || stop.is_cancelled() {
            return;
        }
        if let Some(deadline) = pending_deadline {
            let delay = Duration::try_from(deadline.as_utc() - Timestamp::now().as_utc())
                .unwrap_or(Duration::ZERO);
            let now = tokio::time::Instant::now();
            let deadline = now.checked_add(delay).unwrap_or(now);
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => pending_deadline = None,
                () = &mut notified => {},
                () = stop.cancelled() => return,
            }
        } else {
            tokio::select! {
                () = &mut notified => {},
                () = stop.cancelled() => return,
            }
        }
    }
}

async fn scan_and_fire(
    runtime: &crate::Runtime,
    now: Timestamp,
    pending: &mut HashMap<(ProjectId, RoutineId), AdmitScheduledOccurrenceInput>,
    stop: &CancellationToken,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    if stop.is_cancelled() {
        return Ok(None);
    }
    let mut project_offset = 0;
    let mut earliest = None;
    let mut active_projects = Vec::new();
    loop {
        if stop.is_cancelled() {
            return Ok(None);
        }
        let page = runtime
            .list_projects(project_offset, PROJECT_PAGE_SIZE)
            .await?;
        for project in page.projects {
            if stop.is_cancelled() {
                return Ok(None);
            }
            if project.archived_at.is_some() {
                continue;
            }
            active_projects.push(project.id);
            let mut after = None;
            loop {
                let page = {
                    let _operation = runtime.begin_public_operation()?;
                    let project = project.id;
                    runtime
                        .store_call(move |store| {
                            store.scheduler_routines(project, after, ROUTINE_PAGE_SIZE)
                        })
                        .await?
                };
                for item in page.routines {
                    if stop.is_cancelled() {
                        return Ok(None);
                    }
                    let definition = item.definition;
                    if !definition.enabled {
                        continue;
                    }
                    let routine = definition.id;
                    if let Some(due) = definition.next_due.as_ref().and_then(|due| due.resolved_at)
                        && due > now
                    {
                        earliest =
                            Some(earliest.map_or(due, |current: Timestamp| current.min(due)));
                    }
                    let candidate_key = (project.id, routine);
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        pending.entry(candidate_key)
                        && let Some(candidate) = runtime
                            .prepare_scheduled_occurrence(project.id, routine, now)
                            .await?
                    {
                        entry.insert(candidate);
                    }
                }
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
        }
        let Some(next) = page.next_offset else {
            break;
        };
        project_offset = next;
    }

    for (key, candidate) in std::mem::take(pending) {
        if stop.is_cancelled() {
            pending.insert(key, candidate);
            return Ok(None);
        }
        match runtime
            .admit_scheduled_occurrence(key.0, candidate.clone())
            .await
        {
            Ok(_)
            | Err(crate::RuntimeError::Store(
                hull_store::StoreError::RevisionConflict | hull_store::StoreError::RoutineNotFound,
            )) => {}
            Err(crate::RuntimeError::Store(error))
                if error.is_kind(&hull_store::StoreError::InvalidRoutine) => {}
            Err(_) => {
                pending.insert(key, candidate);
            }
        }
    }

    let fallback_route = runtime
        .active_host_provider_route_settings()?
        .and_then(|settings| settings.default_route);
    for project in active_projects {
        if stop.is_cancelled() {
            return Ok(None);
        }
        if let Some(retry_at) =
            dispatch_due_wakes(runtime, Some(project), fallback_route.clone(), now, stop).await?
        {
            earliest = Some(earliest.map_or(retry_at, |current| current.min(retry_at)));
        }
    }
    if let Some(retry_at) = dispatch_due_wakes(runtime, None, fallback_route, now, stop).await? {
        earliest = Some(earliest.map_or(retry_at, |current| current.min(retry_at)));
    }

    // The bounded resync also discovers retry deadlines persisted before this Runtime started.
    Ok(earliest
        .filter(|due| *due > now)
        .into_iter()
        .chain(resync_deadline(now))
        .min())
}

async fn dispatch_due_wakes(
    runtime: &crate::Runtime,
    project: Option<ProjectId>,
    route: Option<crate::RouteId>,
    now: Timestamp,
    stop: &CancellationToken,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    let mut cursor = None;
    let mut earliest_retry = None;
    loop {
        if stop.is_cancelled() {
            break;
        }
        let page = if let Some(project) = project {
            runtime
                .pending_wakes_due_page(project, now, cursor, crate::MAX_DUE_WAKE_PAGE_SIZE)
                .await?
        } else {
            runtime
                .pending_host_wakes_due_page(now, cursor, crate::MAX_DUE_WAKE_PAGE_SIZE)
                .await?
        };
        for wake in page.wakes {
            if stop.is_cancelled() {
                return Ok(earliest_retry);
            }
            if let Some(retry_at) = dispatch_due_wake(runtime, project, route.clone(), wake).await?
            {
                earliest_retry =
                    Some(earliest_retry.map_or(retry_at, |current| current.min(retry_at)));
            }
        }
        let Some(next_cursor) = page.next_cursor else {
            break;
        };
        if cursor == Some(next_cursor) {
            tracing::error!(
                ?project,
                "wake page cursor did not advance; remaining wakes stay pending"
            );
            break;
        }
        cursor = Some(next_cursor);
    }
    Ok(earliest_retry)
}

async fn dispatch_due_wake(
    runtime: &crate::Runtime,
    project: Option<ProjectId>,
    route: Option<crate::RouteId>,
    wake: crate::WakeIntent,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    if let Some(project) = project {
        let context_registered = runtime
            .inner
            .project_host_contexts
            .read()
            .is_ok_and(|contexts| contexts.contains_key(&project));
        if !context_registered {
            tracing::debug!(project = %project, wake = %wake.id, "scheduled project wake remains pending until its host context is registered");
            return Ok(None);
        }
        if runtime.bound_project_root(project).await.is_err() {
            tracing::debug!(project = %project, wake = %wake.id, "scheduled project wake remains pending while its project root is unavailable");
            return Ok(None);
        }
    }
    match runtime
        .dispatch_wake_until_admitted(crate::WakeDispatchInput {
            project,
            wake: wake.clone(),
            route,
            effort: None,
            max_output_tokens: None,
        })
        .await
    {
        Ok(crate::WakeDispatchStart::Dispatched { wake, delivery }) => {
            trace_wake_completion(wake, delivery);
            Ok(None)
        }
        Ok(crate::WakeDispatchStart::Unavailable { wake, reason }) => {
            tracing::debug!(?project, %wake, ?reason, "scheduled wake remains pending until prerequisites are available");
            Ok(None)
        }
        Ok(crate::WakeDispatchStart::Stopped { .. }) => Ok(None),
        Err(error) => defer_scheduled_wake_failure(runtime, &wake, &error).await,
    }
}

async fn defer_scheduled_wake_failure(
    runtime: &crate::Runtime,
    wake: &crate::WakeIntent,
    error: &crate::RuntimeError,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    if matches!(
        error,
        crate::RuntimeError::ShuttingDown | crate::RuntimeError::StoreWorkerAdmissionFailed
    ) || error.is_project_archived()
        || matches!(
            error.store_error_kind(),
            Some(
                crate::RuntimeStoreErrorKind::OwnerBusy
                    | crate::RuntimeStoreErrorKind::WakeNotEligible
                    | crate::RuntimeStoreErrorKind::WorkBlocked
            )
        )
    {
        tracing::debug!(wake = %wake.id, "scheduled wake remains pending for a later scan");
        return Ok(None);
    }
    tracing::warn!(wake = %wake.id, %error, "scheduled wake admission failed");
    match runtime
        .defer_wake_failure(
            wake.clone(),
            crate::WakeFailure::Transient,
            Timestamp::now(),
        )
        .await
    {
        Ok(crate::WakeRetryDecision::RetryAt(retry_at)) => Ok(Some(retry_at)),
        Ok(crate::WakeRetryDecision::Stop) => {
            tracing::error!(wake = %wake.id, "scheduled wake retries exhausted");
            Ok(None)
        }
        Err(defer_error)
            if defer_error.is_revision_conflict()
                || matches!(
                    defer_error.store_error_kind(),
                    Some(crate::RuntimeStoreErrorKind::WakeNotEligible)
                ) =>
        {
            Ok(None)
        }
        Err(defer_error) => {
            tracing::warn!(wake = %wake.id, %defer_error, "could not persist scheduled wake retry");
            Ok(None)
        }
    }
}

fn trace_wake_completion(wake: crate::WakeId, delivery: crate::WakeDispatchDelivery) {
    let run = delivery.admitted.run;
    let completion = delivery.completion;
    drop(tokio::spawn(async move {
        match completion.await {
            Ok(Ok(())) => tracing::debug!(%wake, %run, "scheduled wake run completed"),
            Ok(Err(error)) => tracing::warn!(%wake, %run, %error, "scheduled wake run failed"),
            Err(_) => tracing::warn!(%wake, %run, "scheduled wake completion observer closed"),
        }
    }));
}

fn resync_deadline(now: Timestamp) -> Option<Timestamp> {
    now.as_utc()
        .checked_add(jiff::SignedDuration::from_secs(CLOCK_RESYNC_SECONDS))
        .ok()
        .and_then(Timestamp::from_utc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn draining_started_scheduler_releases_runtime() {
        let root = tempfile::tempdir().unwrap();
        let runtime = crate::Runtime::new(
            hull_store::Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime.start_routine_scheduler().unwrap();
        runtime.start_routine_scheduler().unwrap();
        let weak = Arc::downgrade(&runtime.inner);
        tokio::time::timeout(
            Duration::from_secs(10),
            runtime.shutdown(crate::ShutdownMode::Drain),
        )
        .await
        .expect("Drain must stop the scheduler")
        .unwrap();
        drop(runtime);
        assert!(weak.upgrade().is_none());
    }

    #[tokio::test]
    async fn parked_scheduler_stops_when_shutdown_cancels_it() {
        let root = tempfile::tempdir().unwrap();
        let runtime = crate::Runtime::new(
            hull_store::Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let stop = CancellationToken::new();
        let scheduler = tokio::spawn(scheduler_loop(
            Arc::downgrade(&runtime.inner),
            Arc::clone(&runtime.inner.routine_scheduler_changed),
            stop.clone(),
        ));
        // The loop holds a strong reference only while it scans, so a count of one after it has
        // started means it finished that scan and is parked waiting for an edit or shutdown.
        tokio::time::timeout(Duration::from_secs(10), async {
            while Arc::strong_count(&runtime.inner) == 1 {
                tokio::task::yield_now().await;
            }
            while Arc::strong_count(&runtime.inner) > 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the scheduler must scan once and then park");
        stop.cancel();
        tokio::time::timeout(Duration::from_secs(10), scheduler)
            .await
            .expect("a parked scheduler must stop when it is cancelled")
            .unwrap();
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
