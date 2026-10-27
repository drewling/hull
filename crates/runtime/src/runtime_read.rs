//! Runtime read projections and durable project event access.

use super::{
    Actor, DecisionHistoryCursor, DecisionHistoryPage, DecisionId, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionOutboxCursor, DecisionOutboxPage,
    DecisionReadContext, EventCursor, EventPage, ProjectEventSubscription, ProjectId,
    ProjectListPage, ProjectMissionSnapshot, ProjectRoster, RunId, Runtime, RuntimeError, SeatId,
    SnapshotWithCursor,
};

impl Runtime {
    /// Returns the most recently inserted run for a seat in a project.
    ///
    /// This is a targeted lookup for consumers that need one run, not a replacement for the
    /// bounded startup snapshot or its recovery semantics.
    ///
    /// # Errors
    ///
    /// Returns a Runtime error if shutdown, Store worker admission, or the Store query fails.
    pub async fn latest_run_for_seat(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<RunId>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.latest_run_for_seat(project, seat))
            .await
    }

    /// Reads a bounded, coherent project roster through the blocking Store boundary.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the project is absent or the requested limit is invalid, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_roster(project, limit))
            .await
    }

    /// Reads a bounded page of projects, ordered by active status and explicit order.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the page limit or offset is invalid, and a Runtime error if
    /// shutdown or Store worker admission prevents the read.
    pub async fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.list_projects(offset, limit))
            .await
    }

    /// Reads one bounded decision inbox page for the host-authorized local-user context.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor or missing authorized project, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_inbox_page(
        &self,
        context: &DecisionReadContext,
        filter: DecisionInboxFilter,
        cursor: Option<DecisionInboxCursor>,
        limit: usize,
    ) -> Result<DecisionInboxPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_inbox_page(Actor::User, &projects, filter, cursor, limit)
        })
        .await
    }

    /// Reads one bounded, project-scoped decision event history page.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor, an unauthorized project, or a missing
    /// decision, and a Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_history_page(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        decision: DecisionId,
        cursor: Option<DecisionHistoryCursor>,
        limit: usize,
    ) -> Result<DecisionHistoryPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_history_page(Actor::User, &projects, project, decision, cursor, limit)
        })
        .await
    }

    /// Reads one bounded metadata-only notification page for the host-authorized local-user context.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor or missing authorized project, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_outbox_page(
        &self,
        context: &DecisionReadContext,
        cursor: Option<DecisionOutboxCursor>,
        limit: usize,
    ) -> Result<DecisionOutboxPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_outbox_page(Actor::User, &projects, cursor, limit)
        })
        .await
    }

    /// Returns the Store's coherent project task snapshot and durable cursor.
    ///
    /// Run/attempt lifecycle is represented by durable events and is not promoted to the full
    /// Slice04 `SeatViewSnapshot` contract by this initial Runtime API.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the project snapshot cannot be read.
    pub async fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.snapshot(project)).await
    }

    /// Returns the coherent mission and slice tree used by the project sidebar.
    /// Counts include only open decisions routed to the user at the returned project cursor.
    ///
    /// # Errors
    ///
    /// Returns a runtime error if the project is missing or its persisted snapshot cannot be read.
    pub async fn project_mission_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectMissionSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_mission_snapshot(project))
            .await
    }

    /// Reads a bounded page of durable events strictly after `cursor`.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the event page cannot be read.
    pub async fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
    ) -> Result<EventPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.events_after(project, cursor, 1_000))
            .await
    }

    /// Subscribes to durable project events strictly after a snapshot's cursor.
    ///
    /// The subscription polls the durable journal and returns ordered, project-scoped pages. It
    /// therefore catches up after missed notifications, reconnects, and Runtime restarts. Pages
    /// remain pending until the consumer acknowledges them after applying their events. Drop the
    /// subscription to stop waiting, and persist the last applied cursor with consumer state.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime no longer accepts public operations.
    pub fn subscribe_project_events(
        &self,
        project: ProjectId,
        after: EventCursor,
    ) -> Result<ProjectEventSubscription, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        Ok(ProjectEventSubscription::new(self.clone(), project, after))
    }
}
