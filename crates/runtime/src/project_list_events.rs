use crate::{EventCursor, Runtime, RuntimeError};
use hull_store::{MAX_PROJECT_LIST_CHANGE_PAGE_SIZE, ProjectListChangePage, ProjectListSnapshot};
use std::time::Duration;

const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A durable replayable cursor over the shared journal for project-list mutations.
///
/// Pages include a bounded scan cursor and only the IDs of projects whose create, rename,
/// archive, or reorder events were observed. Pages remain pending until acknowledged after the
/// consumer has applied a cursor-covering project-list snapshot.
pub struct ProjectListEventSubscription {
    runtime: Runtime,
    cursor: EventCursor,
    high_water: Option<EventCursor>,
    pending_page: Option<ProjectListChangePage>,
}

impl ProjectListEventSubscription {
    fn new(runtime: Runtime, cursor: EventCursor) -> Self {
        Self {
            runtime,
            cursor,
            high_water: None,
            pending_page: None,
        }
    }

    /// Returns the last acknowledged shared-journal cursor.
    #[must_use]
    pub const fn cursor(&self) -> EventCursor {
        self.cursor
    }

    /// Waits for the next bounded journal scan page.
    ///
    /// Pages include project-list, decision, and seat-name invalidations. When `has_more` is true,
    /// subsequent pages retain the same finite `high_water`; repeated calls before acknowledgement
    /// return the same page.
    ///
    /// # Errors
    ///
    /// Returns a Runtime or Store error if shutdown, worker admission, or journal reading fails.
    pub async fn next_page(&mut self) -> Result<ProjectListChangePage, RuntimeError> {
        if let Some(page) = &self.pending_page {
            return Ok(page.clone());
        }
        loop {
            let page = if let Some(high_water) = self.high_water {
                self.runtime
                    .project_list_changes_through(self.cursor, high_water)
                    .await?
            } else {
                self.runtime.project_list_changes_after(self.cursor).await?
            };
            if page.next_cursor > self.cursor {
                self.pending_page = Some(page.clone());
                return Ok(page);
            }
            tokio::time::sleep(EVENT_POLL_INTERVAL).await;
        }
    }

    /// Acknowledges a delivered journal scan page after its projection effects are applied.
    ///
    /// Returns `false` if `cursor` does not match the pending page.
    pub fn acknowledge(&mut self, cursor: EventCursor) -> bool {
        if self
            .pending_page
            .as_ref()
            .is_some_and(|page| page.next_cursor == cursor)
        {
            self.high_water = self
                .pending_page
                .as_ref()
                .filter(|page| page.has_more)
                .map(|page| page.high_water);
            self.cursor = cursor;
            self.pending_page = None;
            true
        } else {
            false
        }
    }
}

impl Runtime {
    /// Reads one bounded project-list page with its shared-journal cursor observed atomically.
    ///
    /// Use the returned cursor to subscribe without missing project mutations committed between
    /// the snapshot and subscription.
    ///
    /// # Errors
    ///
    /// Returns a Store error for invalid paging bounds or missing/corrupt data, or a Runtime error
    /// if shutdown or Store worker admission prevents the read.
    pub async fn project_list_snapshot(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let started = std::time::Instant::now();
        tracing::debug!(offset, limit, "project list Store call dispatched");
        let result = self
            .store_call(move |store| store.project_list_snapshot(offset, limit))
            .await;
        tracing::debug!(
            offset,
            limit,
            elapsed_ms = started.elapsed().as_millis(),
            succeeded = result.is_ok(),
            "project list Store call completed"
        );
        result
    }

    /// Starts a bounded scan of the shared journal and captures its finite high-water cursor.
    ///
    /// # Errors
    ///
    /// Returns a Store or Runtime error if the scan cannot be completed.
    pub async fn project_list_changes_after(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectListChangePage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.project_list_changes_after(cursor, MAX_PROJECT_LIST_CHANGE_PAGE_SIZE)
        })
        .await
    }

    /// Continues scanning through the high-water returned by an earlier change page.
    ///
    /// Keep the same `high_water` until the returned page has `has_more == false`.
    ///
    /// # Errors
    ///
    /// Returns a Store or Runtime error if the cursor is invalid or the scan cannot be completed.
    pub async fn project_list_changes_through(
        &self,
        cursor: EventCursor,
        high_water: EventCursor,
    ) -> Result<ProjectListChangePage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.project_list_changes_through(
                cursor,
                high_water,
                MAX_PROJECT_LIST_CHANGE_PAGE_SIZE,
            )
        })
        .await
    }

    /// Subscribes to journal changes strictly after the supplied coherent project-list snapshot.
    ///
    /// The consumer must acknowledge each bounded page only after applying its effects. Dropping
    /// the subscription cancels the wait; recreating it with the last acknowledged cursor replays
    /// any unacknowledged scan pages.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime no longer accepts public operations.
    pub fn subscribe_project_list_events(
        &self,
        after: EventCursor,
    ) -> Result<ProjectListEventSubscription, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        Ok(ProjectListEventSubscription::new(self.clone(), after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandId, ProjectId, RuntimeCommand, ShutdownMode, Store};
    use hull_core::SeatId;
    use std::time::Duration;
    use tempfile::TempDir;

    #[tokio::test]
    async fn project_list_subscription_replays_unacknowledged_changes_from_snapshot_cursor() {
        let root = TempDir::new().expect("temporary directory");
        let store = Store::open(root.path().join("store.sqlite3")).expect("Store opens");
        let initial_project = ProjectId::new();
        store
            .create_project(CommandId::new(), initial_project, "Initial")
            .expect("initial project creates");
        let runtime = Runtime::new(store, root.path().join("artifacts"), Vec::new(), Vec::new())
            .expect("Runtime opens");
        let snapshot = runtime
            .project_list_snapshot(0, 10)
            .await
            .expect("project list and journal cursor read together");

        let added_project = ProjectId::new();
        runtime
            .submit_store_command(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project: added_project,
                name: "Added after snapshot".to_owned(),
                root: None,
            })
            .await
            .expect("project creates after the snapshot");
        runtime
            .submit_store_command(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project: initial_project,
                seat: SeatId::new(),
                name: "Unrelated seat event".to_owned(),
                role: "worker".to_owned(),
            })
            .await
            .expect("unrelated event commits after the project change");

        let mut subscription = runtime
            .subscribe_project_list_events(snapshot.cursor)
            .expect("subscription starts after snapshot cursor");
        let page = tokio::time::timeout(Duration::from_secs(2), subscription.next_page())
            .await
            .expect("durable journal changes are observed")
            .expect("project-list change page reads");
        assert_eq!(page.changed_projects, vec![added_project]);
        assert_eq!(page.changed_seat_name_projects, vec![initial_project]);
        assert!(page.next_cursor > snapshot.cursor);
        assert_eq!(subscription.next_page().await.unwrap(), page);
        assert!(!subscription.acknowledge(snapshot.cursor));
        assert!(subscription.acknowledge(page.next_cursor));
        assert_eq!(subscription.cursor(), page.next_cursor);

        runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .expect("Runtime drains");
    }
}
