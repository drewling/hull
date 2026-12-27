use crate::ProjectRuntimeContexts;
use hull_core::{ProjectId, Timestamp};
use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};
use tokio::sync::{Notify, futures::Notified};
use tokio_util::sync::CancellationToken;

const PROJECT_PAGE_SIZE: usize = 100;
const ROUTINE_PAGE_SIZE: usize = 200;
const CLOCK_RESYNC_SECONDS: i64 = 60;
const RESYNC: Duration = Duration::from_secs(CLOCK_RESYNC_SECONDS.unsigned_abs());

/// Wakes the scheduler, and remembers that a saved reply may be waiting for its next scan. Work
/// is not finished until that scan has admitted the reply or found that it cannot run now.
#[derive(Default)]
pub(crate) struct SchedulerSignal {
    changed: Notify,
    replies: Mutex<ReplyScan>,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum ReplyScan {
    /// No scheduler is running, so nothing here will send a saved reply.
    #[default]
    Off,
    Settled,
    Owed,
    Scanning,
}

impl SchedulerSignal {
    /// Scans again, for a change that leaves no turn waiting on it.
    pub(crate) fn notify_one(&self) {
        self.changed.notify_one();
    }

    /// Scans again because a turn may now be due: a result or answer was saved, or a seat was
    /// freed. Call it before whatever it follows stops counting as outstanding.
    pub(crate) fn owe_reply(&self) {
        {
            let mut replies = self.replies();
            if *replies != ReplyScan::Off {
                *replies = ReplyScan::Owed;
            }
        }
        self.notify_one();
    }

    pub(crate) fn owes_reply(&self) -> bool {
        matches!(*self.replies(), ReplyScan::Owed | ReplyScan::Scanning)
    }

    fn notified(&self) -> Notified<'_> {
        self.changed.notified()
    }

    fn set_running(&self, running: bool) {
        *self.replies() = if running {
            ReplyScan::Owed
        } else {
            ReplyScan::Off
        };
    }

    fn begin_scan(&self) {
        let mut replies = self.replies();
        if *replies == ReplyScan::Owed {
            *replies = ReplyScan::Scanning;
        }
    }

    /// Whether this scan settled what was owed. A reply owed since it began stays owed.
    fn end_scan(&self) -> bool {
        let mut replies = self.replies();
        let settled = *replies == ReplyScan::Scanning;
        if settled {
            *replies = ReplyScan::Settled;
        }
        settled
    }

    fn replies(&self) -> std::sync::MutexGuard<'_, ReplyScan> {
        self.replies.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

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
        if self.inner.shutdown.is_cancelled() {
            return Ok(());
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        let weak = Arc::downgrade(&self.inner);
        let changed = Arc::clone(&self.inner.routine_scheduler_changed);
        let stop = self.inner.shutdown.clone();
        // Results and answers saved before this launch are still owed their turns.
        changed.set_running(true);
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
        self.inner.routine_scheduler_changed.set_running(false);
        Ok(())
    }
}

async fn scheduler_loop(
    runtime: Weak<crate::RuntimeInner>,
    changed: Arc<SchedulerSignal>,
    stop: CancellationToken,
) {
    let mut pending_deadline = None;
    let mut profile_tasks = tokio::task::JoinSet::new();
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
                if let Err(error) = profile_host
                    .update_user_profile(crate::ProfileUpdate::WhenDue, profile_stop)
                    .await
                {
                    tracing::warn!(%error, "automatic profile rewrite failed");
                }
            });
        }
        let now = Timestamp::now();
        let contexts = host
            .inner
            .routine_scheduler_contexts
            .lock()
            .ok()
            .and_then(|contexts| contexts.as_ref().and_then(Weak::upgrade));
        changed.begin_scan();
        let mut retry_at = None;
        let scanned_deadline =
            match scan_and_fire(&host, contexts.as_deref(), now, &mut retry_at, &stop).await {
                Ok(deadline) => deadline,
                Err(_) => resync_deadline(now),
            };
        if changed.end_scan() {
            drop(host.inner.changes.send(crate::RuntimeChange::Settled));
        }
        if let Some(deadline) = scanned_deadline {
            pending_deadline =
                Some(pending_deadline.map_or(deadline, |current: Timestamp| current.min(deadline)));
        }
        drop(host);

        if runtime.upgrade().is_none() || stop.is_cancelled() {
            return;
        }
        let wake_at = pending_deadline.map(|deadline| {
            let delay = Duration::try_from(deadline.as_utc() - Timestamp::now().as_utc())
                .unwrap_or(Duration::ZERO);
            let now = tokio::time::Instant::now();
            now.checked_add(delay).unwrap_or(now)
        });
        let unset = tokio::time::Instant::now();
        tokio::select! {
            () = tokio::time::sleep_until(wake_at.unwrap_or(unset)), if wake_at.is_some() => {
                pending_deadline = None;
                profile_check = true;
            }
            () = tokio::time::sleep_until(retry_at.unwrap_or(unset)), if retry_at.is_some() => {
                profile_check = true;
            }
            () = &mut notified => profile_check = true,
            Some(result) = profile_tasks.join_next() => log_profile_task(result),
            () = stop.cancelled() => return,
        }
    }
}

fn log_profile_task(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        tracing::warn!(%error, "automatic profile rewrite task ended unexpectedly");
    }
}

async fn scan_and_fire(
    runtime: &crate::Runtime,
    contexts: Option<&ProjectRuntimeContexts>,
    now: Timestamp,
    retry_at: &mut Option<tokio::time::Instant>,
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

    *retry_at = deliver_ready_continuations(runtime, contexts, &active_projects, stop).await?;

    Ok(earliest
        .filter(|due| *due > now)
        .into_iter()
        .chain(resync_deadline(now))
        .min())
}

/// Hands each finished command's result, answer and routine run to its seat. One that cannot start
/// stays saved and is tried again no sooner than a resync later, so a persistent error never loops.
/// Returns when the first one tried or held back is next due.
async fn deliver_ready_continuations(
    runtime: &crate::Runtime,
    contexts: Option<&ProjectRuntimeContexts>,
    active_projects: &[ProjectId],
    stop: &CancellationToken,
) -> Result<Option<tokio::time::Instant>, crate::RuntimeError> {
    // The monotonic clock both times a retry and says when it is due: the wall clock drifts from
    // it, across a sleep by hours, and a wait mixing the two can spin.
    let mut retry_at: Option<tokio::time::Instant> = None;
    let ready = runtime
        .store_call(|store| store.ready_continuations())
        .await?;
    if !ready.is_empty() {
        let now = tokio::time::Instant::now();
        runtime
            .inner
            .handed_over
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?
            .retain(|_, handed_over| now.duration_since(*handed_over) < RESYNC);
    }
    for message in ready {
        if stop.is_cancelled() {
            break;
        }
        let project = message.work.map(|(project, _)| project);
        if let Some(project) = project {
            if !active_projects.contains(&project) {
                continue;
            }
            if let Some(contexts) = contexts
                && !contexts.open_for_due_work(project).await
            {
                continue;
            }
            if !runtime.has_project_context(project)
                || runtime.bound_project_root(project).await.is_err()
            {
                continue;
            }
        }
        // Each run's end scans again, so a start that keeps failing must wait out the resync.
        {
            let mut handed_over = runtime
                .inner
                .handed_over
                .lock()
                .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
            let now = tokio::time::Instant::now();
            let held = handed_over
                .get(&message.id)
                .map(|last| *last + RESYNC)
                .filter(|due| *due > now);
            let due = held.unwrap_or(now + RESYNC);
            retry_at = Some(retry_at.map_or(due, |first| first.min(due)));
            if held.is_some() {
                continue;
            }
            handed_over.insert(message.id, now);
        }
        match runtime.start_delivery(message).await {
            Ok(started) => runtime.observe_delivery(started),
            Err(crate::RuntimeError::RunSteered) => (),
            Err(error) => {
                tracing::warn!(%error, "saved result could not start its seat's turn");
                // A seat without a usable model shows that on its card.
                drop(runtime.inner.changes.send(crate::RuntimeChange::Data {
                    project,
                    decision: None,
                }));
            }
        }
    }
    Ok(retry_at)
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
