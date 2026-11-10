use crate::{EventPage, Runtime, RuntimeError};
use hull_core::{EventCursor, ProjectId};
use std::time::Duration;

const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A cancellable, durable feed of project-scoped journal pages.
///
/// The feed retains one acknowledged cursor and catches up from the journal on every read. It does
/// not carry renderer state, so consumers apply each page idempotently and acknowledge the cursor
/// only after the whole page has been applied and any consumer-owned state has been persisted.
pub struct ProjectEventSubscription {
    runtime: Runtime,
    project: ProjectId,
    cursor: EventCursor,
    pending_page: Option<EventPage>,
}

impl ProjectEventSubscription {
    pub(crate) fn new(runtime: Runtime, project: ProjectId, cursor: EventCursor) -> Self {
        Self {
            runtime,
            project,
            cursor,
            pending_page: None,
        }
    }

    /// Returns the cursor after the last page acknowledged by the consumer.
    #[must_use]
    pub const fn cursor(&self) -> EventCursor {
        self.cursor
    }

    /// Waits for the next non-empty durable page. Until acknowledged, repeated calls return the
    /// same page, so a consumer cannot accidentally skip it after an application failure.
    ///
    /// Dropping this future cancels the wait. A later subscription created with the last
    /// acknowledged cursor replays any events not yet applied by the consumer.
    ///
    /// # Errors
    ///
    /// Returns a Runtime or Store error if the journal cannot be read or Runtime is shutting down.
    pub async fn next_page(&mut self) -> Result<EventPage, RuntimeError> {
        if let Some(page) = &self.pending_page {
            return Ok(page.clone());
        }
        loop {
            let page = self.runtime.events_after(self.project, self.cursor).await?;
            if !page.events.is_empty() {
                self.pending_page = Some(page.clone());
                return Ok(page);
            }
            tokio::time::sleep(EVENT_POLL_INTERVAL).await;
        }
    }

    /// Acknowledges a delivered page after the consumer has applied it. Returns `false` if the
    /// cursor does not match the currently pending page. Persist this cursor only with the applied
    /// projection state.
    pub fn acknowledge(&mut self, cursor: EventCursor) -> bool {
        if self
            .pending_page
            .as_ref()
            .is_some_and(|page| page.next_cursor == cursor)
        {
            self.cursor = cursor;
            self.pending_page = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, DomainEvent, QueueItemId, SeatId, TaskId};
    use hull_store::Store;
    use std::{path::Path, time::Duration};
    use tempfile::TempDir;

    fn open_runtime(store: Store, root: &Path) -> Runtime {
        Runtime::new(store, root.join("artifacts"), Vec::new(), Vec::new()).expect("Runtime opens")
    }

    fn seed_project(store: &Store, project: ProjectId, seat: SeatId) {
        store
            .create_project(
                CommandId::new(),
                project,
                "Event feed",
                std::path::Path::new("/project"),
            )
            .expect("project creates");
        store
            .create_seat(CommandId::new(), project, seat, "Builder", "builder")
            .expect("seat creates");
    }

    fn create_task(store: &Store, project: ProjectId, seat: SeatId) -> TaskId {
        let task = TaskId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Review changes",
                QueueItemId::new(),
                seat,
            )
            .expect("task creates");
        task
    }

    async fn create_task_in_runtime(runtime: &Runtime, project: ProjectId, seat: SeatId) -> TaskId {
        let task = TaskId::new();
        runtime
            .store_call(move |store| {
                store.create_task(
                    CommandId::new(),
                    project,
                    task,
                    "Review changes",
                    QueueItemId::new(),
                    seat,
                )
            })
            .await
            .expect("task creates through Runtime");
        task
    }

    fn assert_task_created(page: &EventPage, task: TaskId) {
        assert!(matches!(
            page.events.first().map(|event| &event.event),
            Some(DomainEvent::TaskCreated { task: actual, .. }) if *actual == task
        ));
        assert_eq!(
            page.events.last().map(|event| event.cursor),
            Some(page.next_cursor)
        );
        assert!(
            page.events
                .windows(2)
                .all(|pair| pair[0].cursor < pair[1].cursor)
        );
    }

    #[tokio::test]
    async fn project_event_feed_replays_until_acknowledged_and_catches_up_after_reopen() {
        let root = TempDir::new().expect("temporary directory");
        let database = root.path().join("store.sqlite");
        let project = ProjectId::new();
        let seat = SeatId::new();
        let store = Store::open(&database).expect("Store opens");
        seed_project(&store, project, seat);
        let cursor = store.snapshot(project).expect("initial snapshot").cursor;
        let runtime = open_runtime(store, root.path());
        let mut feed = runtime
            .subscribe_project_events(project, cursor)
            .expect("subscription starts");

        let first_task = create_task_in_runtime(&runtime, project, seat).await;
        let first_page = tokio::time::timeout(Duration::from_secs(2), feed.next_page())
            .await
            .expect("new event arrives")
            .expect("event page reads");
        assert_task_created(&first_page, first_task);
        assert_eq!(feed.cursor(), cursor);
        assert_eq!(feed.next_page().await.unwrap(), first_page);
        assert!(!feed.acknowledge(cursor));
        assert!(feed.acknowledge(first_page.next_cursor));
        let resume_cursor = feed.cursor();

        runtime
            .shutdown(crate::ShutdownMode::Drain)
            .await
            .expect("Runtime shuts down");
        drop(feed);
        drop(runtime);

        let writer = Store::open(&database).expect("writer opens after Runtime shutdown");
        let second_task = create_task(&writer, project, seat);
        drop(writer);
        let reopened_store = Store::open(&database).expect("Store reopens");
        let reopened_runtime = open_runtime(reopened_store, root.path());
        let mut resumed = reopened_runtime
            .subscribe_project_events(project, resume_cursor)
            .expect("reopened subscription starts");
        let resumed_page = tokio::time::timeout(Duration::from_secs(2), resumed.next_page())
            .await
            .expect("persisted event replays")
            .expect("replayed event page reads");
        assert_task_created(&resumed_page, second_task);
        assert!(resumed.acknowledge(resumed_page.next_cursor));
        reopened_runtime
            .shutdown(crate::ShutdownMode::Drain)
            .await
            .expect("reopened Runtime shuts down");
    }
}
