use hull_core::{ProjectId, RoutineId, Timestamp};
use hull_store::AdmitScheduledOccurrenceInput;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};

const PROJECT_PAGE_SIZE: usize = 100;
const ROUTINE_PAGE_SIZE: usize = 200;
const CLOCK_RESYNC_SECONDS: i64 = 60;
const LEARNING_RETRY_SECONDS: i64 = 1;
const LEARNING_PAGE_BUDGET: usize = 2;

/// Wall-clock source shared by routine scheduling and deterministic crate tests.
pub(crate) trait SchedulerClock: Send + Sync + 'static {
    /// Reads the current wall-clock instant used for due checks and occurrence timestamps.
    fn now(&self) -> Timestamp;

    /// Waits until the wall-clock deadline using a monotonic delay, then returns to recheck time.
    fn sleep_until<'a>(
        &'a self,
        wall_deadline: Timestamp,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

struct TokioSchedulerClock;

impl SchedulerClock for TokioSchedulerClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn sleep_until<'a>(
        &'a self,
        wall_deadline: Timestamp,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let delay = (wall_deadline.as_utc() - Timestamp::now().as_utc())
                .to_std()
                .unwrap_or(Duration::ZERO);
            tokio::time::sleep(delay).await;
        })
    }
}

impl crate::Runtime {
    /// Starts the single Runtime-owned scheduler on the current Tokio driver.
    ///
    /// Repeated calls are idempotent. Routine edits, shutdown, due deadlines, and the bounded
    /// wall-clock resynchronization all wake the same task.
    ///
    /// # Errors
    /// Returns an error if the Runtime scheduler state lock is poisoned or Tokio is not running.
    pub fn start_routine_scheduler(&self) -> Result<(), crate::RuntimeError> {
        self.start_routine_scheduler_with_clock(Arc::new(TokioSchedulerClock))
    }

    /// Starts the shared scheduler with a clock controlled by deterministic crate tests.
    ///
    /// # Errors
    /// Returns an error if the Runtime scheduler state lock is poisoned or Tokio is not running.
    pub(crate) fn start_routine_scheduler_with_clock(
        &self,
        clock: Arc<dyn SchedulerClock>,
    ) -> Result<(), crate::RuntimeError> {
        let admission = self
            .inner
            .active
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?;
        if self
            .inner
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(crate::RuntimeError::ShuttingDown);
        }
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
        *self
            .inner
            .routine_scheduler_clock
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)? = Some(Arc::clone(&clock));
        let weak = Arc::downgrade(&self.inner);
        let changed = Arc::clone(&self.inner.routine_scheduler_changed);
        *task = Some(self.inner.tasks.spawn_on(
            async move {
                scheduler_loop(weak, changed, clock).await;
            },
            &handle,
        ));
        drop(admission);
        Ok(())
    }

    pub(crate) async fn stop_routine_scheduler(&self) -> Result<(), crate::RuntimeError> {
        let task = self
            .inner
            .routine_scheduler_task
            .lock()
            .map_err(|_| crate::RuntimeError::StoreWorkerFailed)?
            .take();
        self.inner.routine_scheduler_changed.notify_waiters();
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
    clock: Arc<dyn SchedulerClock>,
) {
    let mut pending: HashMap<(ProjectId, RoutineId), AdmitScheduledOccurrenceInput> =
        HashMap::new();
    loop {
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let Some(inner) = runtime.upgrade() else {
            return;
        };
        if inner
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let host = crate::Runtime { inner };
        let now = clock.now();
        let mut learning_pending = false;
        let next_deadline =
            match scan_and_fire(&host, now, &mut pending, &mut learning_pending).await {
                Ok(deadline) => deadline,
                Err(_) => resync_deadline(now),
            };
        let next_deadline = if learning_pending {
            retry_deadline(now).into_iter().chain(next_deadline).min()
        } else {
            next_deadline
        };
        drop(host);

        if runtime.upgrade().is_none_or(|inner| {
            inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
        }) {
            return;
        }
        if let Some(deadline) = next_deadline {
            tokio::select! {
                () = clock.sleep_until(deadline) => {},
                () = &mut notified => {},
            }
        } else {
            notified.await;
        }
    }
}

async fn scan_and_fire(
    runtime: &crate::Runtime,
    now: Timestamp,
    pending: &mut HashMap<(ProjectId, RoutineId), AdmitScheduledOccurrenceInput>,
    learning_pending: &mut bool,
) -> Result<Option<Timestamp>, crate::RuntimeError> {
    let mut project_offset = 0;
    let mut enabled = false;
    let mut earliest = None;
    loop {
        let page = runtime
            .list_projects(project_offset, PROJECT_PAGE_SIZE)
            .await?;
        for project in page.projects {
            resume_project_learning(runtime, project.id, learning_pending).await?;
            if project.archived_at.is_some() {
                continue;
            }
            let mut after = None;
            loop {
                let page = runtime
                    .scheduler_routines(project.id, after, ROUTINE_PAGE_SIZE)
                    .await?;
                for item in page.routines {
                    let definition = item.definition;
                    if !definition.enabled {
                        continue;
                    }
                    enabled = true;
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

    if !enabled {
        return Ok(if *learning_pending {
            retry_deadline(now)
        } else {
            None
        });
    }
    // A host clock can reach the timestamp range boundary. Keep any representable due
    // deadline; otherwise wait for edits or shutdown rather than panicking or spinning.
    Ok(earliest
        .filter(|due| *due > now)
        .into_iter()
        .chain(resync_deadline(now))
        .min())
}

async fn resume_project_learning(
    runtime: &crate::Runtime,
    project: ProjectId,
    learning_pending: &mut bool,
) -> Result<(), crate::RuntimeError> {
    match runtime.project_event_head(project).await {
        Ok(head) => match runtime
            .resume_manual_answer_learning(project, head, LEARNING_PAGE_BUDGET)
            .await
        {
            Ok(Some(true) | None)
            | Err(crate::RuntimeError::Store(
                hull_store::StoreError::UserModelNotFound
                | hull_store::StoreError::UserBehaviorCursorMissing
                | hull_store::StoreError::UserModelNotAuthorized,
            )) => {}
            Err(crate::RuntimeError::ShuttingDown) => {
                return Err(crate::RuntimeError::ShuttingDown);
            }
            Ok(Some(false)) | Err(_) => *learning_pending = true,
        },
        Err(crate::RuntimeError::ShuttingDown) => {
            return Err(crate::RuntimeError::ShuttingDown);
        }
        Err(_) => *learning_pending = true,
    }
    Ok(())
}

fn retry_deadline(now: Timestamp) -> Option<Timestamp> {
    now.as_utc()
        .checked_add_signed(chrono::Duration::seconds(LEARNING_RETRY_SECONDS))
        .map(Timestamp::from_utc)
}

fn resync_deadline(now: Timestamp) -> Option<Timestamp> {
    now.as_utc()
        .checked_add_signed(chrono::Duration::seconds(CLOCK_RESYNC_SECONDS))
        .map(Timestamp::from_utc)
}
