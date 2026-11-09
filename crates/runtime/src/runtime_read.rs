//! Runtime read projections and durable project event access.

use super::{
    Actor, DecisionHistoryCursor, DecisionHistoryPage, DecisionId, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionOutboxCursor, DecisionOutboxPage,
    DecisionReadContext, EventCursor, EventPage, ProjectEventSubscription, ProjectId,
    ProjectListPage, ProjectMissionSnapshot, ProjectRoster, ProjectSeatCursor, ProjectSeatPage,
    RunId, Runtime, RuntimeError, SeatId, SnapshotWithCursor, StoreError, TaskId,
};
use hull_core::DecisionSnapshot;
use std::path::PathBuf;

/// A review-link target revalidated for an explicit user action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReviewLinkActivation {
    ExternalUrl(url::Url),
    FinderReveal {
        path: PathBuf,
        device: u64,
        inode: u64,
    },
    Unavailable(ReviewLinkUnavailableReason),
}

/// Safe reasons the current review-link target cannot be revealed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewLinkUnavailableReason {
    FileNotFound,
    OutsideProject,
    CouldNotOpen,
}

impl Runtime {
    /// Reads recorded mission usage, including work in its slices.
    ///
    /// # Errors
    /// Returns an error if the mission is absent or the Store cannot read its usage.
    pub async fn mission_usage(
        &self,
        project: ProjectId,
        mission: hull_core::MissionId,
    ) -> Result<hull_core::SeatUsage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.mission_usage(project, mission))
            .await
    }
    /// Reads one run by its exact ID without loading project history.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store cannot read or decode the run.
    pub async fn run_record(
        &self,
        project: ProjectId,
        run: RunId,
    ) -> Result<Option<hull_store::RunRecord>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.run_record(project, run))
            .await
    }

    /// Reads the latest run for each requested task from one bounded Store snapshot.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down, the task set is too large, or Store cannot
    /// read or decode the requested records.
    pub async fn latest_runs_for_tasks(
        &self,
        project: ProjectId,
        tasks: Vec<TaskId>,
    ) -> Result<Vec<hull_store::RunRecord>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.latest_runs_for_tasks(project, &tasks))
            .await
    }

    /// Reads the latest run for one task without loading project history.
    ///
    /// # Errors
    /// Returns an error when Runtime is shutting down or Store cannot read or decode the run.
    pub async fn latest_run_for_task(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<hull_store::RunRecord>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.latest_run_for_task(project, task))
            .await
    }

    /// Reads the latest run for a task in the current project after checking the caller's live
    /// project-lead run in the same Store snapshot.
    ///
    /// # Errors
    /// Returns a Store error if the supplied run is not authorized as the designated project Lead,
    /// or if the run projection cannot be read.
    pub async fn latest_task_run_for_project_lead(
        &self,
        run: RunId,
        owner: SeatId,
        project: ProjectId,
        task: TaskId,
    ) -> Result<Option<hull_store::RunRecord>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.latest_task_run_for_project_lead(run, owner, project, task)
        })
        .await
    }

    /// Reads the complete bounded set of current seat lifecycle rows without materializing the
    /// project's historical startup snapshot.
    ///
    /// # Errors
    /// Returns a Store error when the roster exceeds the supplied bound or cannot be decoded.
    pub async fn seat_lifecycle_records(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<hull_store::SeatLifecycleRecord>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.seat_lifecycle_records(project, max_records))
            .await
    }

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

    /// Reads one bounded page from the project's initial seat set.
    ///
    /// # Errors
    /// Returns a Store error if the project, limit, or continuation cursor is invalid, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn project_seat_page(
        &self,
        project: ProjectId,
        after: Option<ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_seat_page(project, after.as_ref(), limit))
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

    /// Reads the current snapshot for one decision in a host-authorized project set.
    ///
    /// `Ok(None)` means the decision is missing or the project is outside the authorized set.
    /// Other Store, worker-admission, and shutdown failures remain errors so callers can keep the
    /// prior snapshot and report that its status is unknown.
    ///
    /// # Errors
    ///
    /// Returns a Runtime or Store error if the read cannot be completed.
    pub async fn get_decision(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        decision: DecisionId,
    ) -> Result<Option<DecisionSnapshot>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            match store.get_decision(Actor::User, &projects, project, decision) {
                Ok(record) => Ok(Some(record.snapshot)),
                Err(StoreError::DecisionNotFound) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// Revalidates the exact selected review link against the current authorized decision.
    ///
    /// File targets are opened through the descriptor-relative no-follow path and returned as a
    /// Finder reveal path plus the descriptor's device/inode identity. File contents are not read.
    /// Missing, unauthorized, or stale decisions return `Ok(None)`. Missing and out-of-scope file
    /// targets return a safe unavailable reason without exposing the path or filesystem error.
    ///
    /// # Errors
    /// Returns a Runtime or Store error if the current decision cannot be read.
    pub async fn authorized_review_link_activation(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        decision: DecisionId,
        selected: &hull_core::ReviewLink,
    ) -> Result<Option<ReviewLinkActivation>, RuntimeError> {
        let Some(snapshot) = self.get_decision(context, project, decision).await? else {
            return Ok(None);
        };
        if !snapshot
            .request
            .review_links
            .iter()
            .any(|current| current == selected)
        {
            return Ok(None);
        }

        match selected {
            hull_core::ReviewLink::Url { .. } => {
                Ok(Some(safe_review_link_url(selected).map_or_else(
                    || ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen),
                    ReviewLinkActivation::ExternalUrl,
                )))
            }
            hull_core::ReviewLink::ProjectFile { target, .. } => {
                let roster = self.project_roster(project, 1).await?;
                let Some(root) = roster.project.root else {
                    return Ok(Some(ReviewLinkActivation::Unavailable(
                        ReviewLinkUnavailableReason::CouldNotOpen,
                    )));
                };
                let target = target.clone();
                self.blocking_call(move || Ok(Some(review_file_activation(&root, &target))))
                    .await
            }
            hull_core::ReviewLink::Artifact { target, .. } => {
                if let Some(run) = snapshot.source_run {
                    let records = self
                        .store_call(move |store| store.transcripts_for_run(run))
                        .await?;
                    let messages = records
                        .into_iter()
                        .map(|record| record.message)
                        .collect::<Vec<_>>();
                    let is_run_artifact = crate::transcript_artifacts::image_artifacts(&messages)
                        .iter()
                        .any(|artifact| {
                            artifact.path == target.path
                                && artifact.content_hash == target.content_hash
                        });
                    if !is_run_artifact {
                        return Ok(Some(ReviewLinkActivation::Unavailable(
                            ReviewLinkUnavailableReason::CouldNotOpen,
                        )));
                    }
                } else if target
                    .path
                    .as_str()
                    .split_once('/')
                    .is_none_or(|(namespace, _)| namespace != project.to_string())
                {
                    return Ok(Some(ReviewLinkActivation::Unavailable(
                        ReviewLinkUnavailableReason::OutsideProject,
                    )));
                }
                let root = self.inner.artifact_root.clone();
                let target = target.path.clone();
                self.blocking_call(move || Ok(Some(review_file_activation(&root, &target))))
                    .await
            }
        }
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

fn safe_review_link_url(link: &hull_core::ReviewLink) -> Option<url::Url> {
    const MAX_REVIEW_LINK_TARGET_BYTES: usize = 2_048;

    let hull_core::ReviewLink::Url { target, .. } = link else {
        return None;
    };
    if target.len() > MAX_REVIEW_LINK_TARGET_BYTES
        || target.bytes().any(|byte| byte.is_ascii_control())
    {
        return None;
    }
    let url = url::Url::parse(target).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

#[cfg(target_os = "macos")]
fn review_file_activation(
    root: &std::path::Path,
    relative: &hull_core::ProjectRelativePath,
) -> ReviewLinkActivation {
    use std::{
        ffi::OsStr,
        os::{
            fd::AsRawFd,
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
    };

    let file = match crate::project_file_read::open_project_file_for_review(root, relative) {
        Ok(file) => file,
        Err(crate::project_file_read::ReviewFileOpenFailure::MissingTarget) => {
            return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::FileNotFound);
        }
        Err(crate::project_file_read::ReviewFileOpenFailure::CouldNotOpen) => {
            return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
        }
    };
    let Ok(metadata) = file.metadata() else {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    };
    if !metadata.is_file() {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    }

    let mut path_buffer = vec![0_u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path into the initialized PATH_MAX buffer.
    let result = unsafe {
        libc::fcntl(
            file.as_raw_fd(),
            libc::F_GETPATH,
            path_buffer.as_mut_ptr().cast::<libc::c_char>(),
        )
    };
    if result == -1 {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    }
    let Some(path_len) = path_buffer.iter().position(|byte| *byte == 0) else {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    };
    if path_len == 0 {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    }
    let path = PathBuf::from(OsStr::from_bytes(&path_buffer[..path_len]));
    if !path.is_absolute() {
        return ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen);
    }

    ReviewLinkActivation::FinderReveal {
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

#[cfg(not(target_os = "macos"))]
fn review_file_activation(
    _root: &std::path::Path,
    _relative: &hull_core::ProjectRelativePath,
) -> ReviewLinkActivation {
    ReviewLinkActivation::Unavailable(ReviewLinkUnavailableReason::CouldNotOpen)
}
