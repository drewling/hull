use crate::{
    ProjectRuntimeContexts,
    wake_diagnostics::{Severity, report_wake_retry, report_wake_retry_persist_failed},
};
use hull_core::{ProjectId, Timestamp};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const PROJECT_PAGE_SIZE: usize = 100;
const ROUTINE_PAGE_SIZE: usize = 200;
const CLOCK_RESYNC_SECONDS: i64 = 60;

impl crate::Runtime {
    /// Starts the single Runtime-owned scheduler on the current Tokio driver. With `contexts`,
    /// it opens the context of any project that has due work before dispatching it.
    ///
    /// Repeated calls are idempotent. Routine edits, shutdown, due deadlines, and the bounded
    /// wall-clock resynchronization all wake the same task.
    ///
    /// # Errors
    /// Returns an error if the Runtime scheduler state lock is poisoned or Tokio is not running.
    pub fn start_routine_scheduler(
        &self,
        contexts: Option<&Arc<ProjectRuntimeContexts>>,
    ) -> Result<(), crate::RuntimeError> {
        let mut task = self
            .inner
            .routine_scheduler_task
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        if let Some(contexts) = contexts {
            *self
                .inner
                .routine_scheduler_contexts
                .lock()
                .map_err(|_| crate::RuntimeError::StoreWorkerFailed)? =
                Some(Arc::downgrade(contexts));
        }
        if task.as_ref().is_some_and(|handle| !handle.is_finished()) {
            self.inner.routine_scheduler_changed.notify_one();
            return Ok(());
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        let weak = Arc::downgrade(&self.inner);
        let changed = Arc::clone(&self.inner.routine_scheduler_changed);
        let stop = self.inner.shutdown.clone();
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
        self.inner.shutdown.cancel();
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
    let mut pending_deadline = None;
    let mut profile_tasks = tokio::task::JoinSet::new();
    let mut attempted_revision = None;
    let mut profile_check = true;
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
        if profile_check && profile_tasks.is_empty() {
            profile_check = false;
            let profile_host = host.clone();
            let profile_stop = stop.clone();
            profile_tasks.spawn(async move {
                profile_host
                    .rewrite_due_user_profile(&profile_stop, attempted_revision)
                    .await
            });
        }
        let now = Timestamp::now();
        let contexts = host
            .inner
            .routine_scheduler_contexts
            .lock()
            .ok()
            .and_then(|contexts| contexts.as_ref().and_then(Weak::upgrade));
        let scanned_deadline = match scan_and_fire(&host, contexts.as_deref(), now, &stop).await {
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
                () = tokio::time::sleep_until(deadline) => { pending_deadline = None; profile_check = true; },
                () = &mut notified => profile_check = true,
                Some(result) = profile_tasks.join_next() => {
                    attempted_revision = profile_attempt(result, attempted_revision);
                },
                () = stop.cancelled() => return,
            }
        } else {
            tokio::select! {
                () = &mut notified => profile_check = true,
                Some(result) = profile_tasks.join_next() => {
                    attempted_revision = profile_attempt(result, attempted_revision);
                },
                () = stop.cancelled() => return,
            }
        }
    }
}

/// The profile revision the finished rewrite attempted. A rewrite that failed is retried only
/// once the revision changes, the user asks or Hull restarts.
fn profile_attempt(
    result: Result<Option<u64>, tokio::task::JoinError>,
    previous: Option<u64>,
) -> Option<u64> {
    result.unwrap_or_else(|error| {
        tracing::warn!(%error, "automatic profile rewrite task ended unexpectedly");
        previous
    })
}

async fn scan_and_fire(
    runtime: &crate::Runtime,
    contexts: Option<&ProjectRuntimeContexts>,
    now: Timestamp,
    stop: &CancellationToken,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    if stop.is_cancelled() {
        return Ok(None);
    }
    // A Mac that woke itself for a moment sleeps again before a run can finish. What falls due
    // then waits for a full wake, where the missed-run rule runs it once.
    if in_brief_automatic_wake() {
        return Ok(resync_deadline(now));
    }
    runtime.save_unsaved_shell_completions().await;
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
                let project_id = project.id;
                let page = runtime
                    .store_call(move |store| {
                        store.scheduler_routines(project_id, after, ROUTINE_PAGE_SIZE)
                    })
                    .await?;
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
                    if let Some(candidate) =
                        crate::routines::prepare_scheduled_input(&definition, now)
                        && let Err(error) = runtime
                            .admit_scheduled_occurrence(project.id, candidate)
                            .await
                    {
                        tracing::debug!(%error, %routine, "scheduled routine was not admitted");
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

    let mut due_project_cursor = None;
    loop {
        let due_projects = runtime
            .pending_wake_projects_due_page(now, due_project_cursor, crate::MAX_DUE_WAKE_PAGE_SIZE)
            .await?;
        for project in due_projects.projects {
            if !active_projects.contains(&project) {
                continue;
            }
            if stop.is_cancelled() {
                return Ok(None);
            }
            if let Some(retry_at) =
                dispatch_due_wakes(runtime, contexts, Some(project), now, stop).await?
            {
                earliest = Some(earliest.map_or(retry_at, |current| current.min(retry_at)));
            }
        }
        let Some(next) = due_projects.next_cursor else {
            break;
        };
        due_project_cursor = Some(next);
    }
    if let Some(retry_at) = dispatch_due_wakes(runtime, contexts, None, now, stop).await? {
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
    contexts: Option<&ProjectRuntimeContexts>,
    project: Option<ProjectId>,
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
        if let (Some(project), Some(contexts), false) = (project, contexts, page.wakes.is_empty())
            && !contexts.open_for_due_work(project).await
        {
            return Ok(earliest_retry);
        }
        for wake in page.wakes {
            if stop.is_cancelled() {
                return Ok(earliest_retry);
            }
            if let Some(retry_at) = dispatch_due_wake(runtime, project, wake).await? {
                earliest_retry =
                    Some(earliest_retry.map_or(retry_at, |current| current.min(retry_at)));
            }
        }
        let Some(next_cursor) = page.next_cursor else {
            break;
        };
        cursor = Some(next_cursor);
    }
    Ok(earliest_retry)
}

async fn dispatch_due_wake(
    runtime: &crate::Runtime,
    project: Option<ProjectId>,
    wake: crate::WakeIntent,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    if let Some(project) = project {
        if !runtime.has_project_context(project) {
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
        Err(error) => defer_scheduled_wake_failure(runtime, project, &wake, &error).await,
    }
}

async fn defer_scheduled_wake_failure(
    runtime: &crate::Runtime,
    project: Option<ProjectId>,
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
    match runtime
        .defer_wake_failure(
            wake.clone(),
            crate::WakeFailure::Transient,
            Timestamp::now(),
        )
        .await
    {
        Ok(Some(retry_at)) => {
            report_wake_retry(
                Severity::Warning,
                project,
                wake.id,
                "wake_dispatch_deferred",
                error,
                Some(retry_at),
            );
            Ok(Some(retry_at))
        }
        Ok(None) => {
            report_wake_retry(
                Severity::Error,
                project,
                wake.id,
                "wake_retries_exhausted",
                error,
                None,
            );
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
            report_wake_retry_persist_failed(project, wake.id, error, &defer_error);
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
            // A provider's own message stays out of the log.
            Ok(Err(crate::RuntimeError::Provider(error))) => tracing::warn!(
                %wake,
                %run,
                failure_class = crate::provider_error_class::provider_error_class(&error),
                "scheduled wake run failed"
            ),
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

/// Whether the Mac is running without its graphics, as in a Power Nap or other "dark wake". A
/// display that has merely gone to sleep does not count.
#[cfg(target_os = "macos")]
fn in_brief_automatic_wake() -> bool {
    use core_foundation::{
        base::{CFAllocatorRef, CFType, CFTypeRef, TCFType as _, kCFAllocatorDefault},
        number::CFNumber,
        string::{CFString, CFStringRef},
    };
    use std::ffi::{c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: CFStringRef,
            allocator: CFAllocatorRef,
            options: u32,
        ) -> CFTypeRef;
        fn IOObjectRelease(object: u32) -> i32;
    }
    /// `kIOPMSystemCapabilityGraphics` in XNU's power management.
    const GRAPHICS: i64 = 0x2;

    let key = CFString::from_static_string("System Capabilities");
    // SAFETY: the name is NUL-terminated; the lookup consumes the matching dictionary and accepts
    // a null one. The property is owned by this call (Create rule) and released by `CFType`.
    let capabilities = unsafe {
        let domain = IOServiceGetMatchingService(0, IOServiceMatching(c"IOPMrootDomain".as_ptr()));
        if domain == 0 {
            return false;
        }
        let value = IORegistryEntryCreateCFProperty(
            domain,
            key.as_concrete_TypeRef(),
            kCFAllocatorDefault,
            0,
        );
        IOObjectRelease(domain);
        (!value.is_null()).then(|| CFType::wrap_under_create_rule(value))
    };
    // A Mac that does not say is treated as awake, so routines still run.
    capabilities
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|number| number.to_i64())
        .is_some_and(|capabilities| capabilities & GRAPHICS == 0)
}

#[cfg(not(target_os = "macos"))]
fn in_brief_automatic_wake() -> bool {
    false
}
