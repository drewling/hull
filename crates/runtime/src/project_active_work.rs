use super::{
    PendingWorkObligations, ProjectActiveWorkPage, Runtime, RuntimeError, WorkCancellationRecord,
};
use hull_core::{
    EventCursor, ExecutionState, ProjectId, SeatId, SeatViewSnapshot, TaskId, Timestamp, ViewError,
};
use serde::{Deserialize, Serialize};

const ACTIVE_WORK_SEAT_LIMIT: usize = 500;

/// Cursor and observation time for the separately read seat projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActiveWorkSeatFreshness {
    pub cursor: EventCursor,
    pub observed_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkItem {
    pub task: TaskId,
    pub title: String,
    pub scope: Option<hull_core::Scope>,
    /// Persisted cancellation declaration, separate from execution and pending-obligation facts.
    pub cancellation: Option<WorkCancellationRecord>,
    /// Seats whose active execution is observed in this Runtime process.
    /// A non-empty list preserves positive observations even when other seats are unknown.
    pub observed_active_seat_ids: Result<Vec<SeatId>, ViewError>,
    /// Whether the observed-active seat list is complete for this task.
    pub observed_active_seat_ids_coverage: Result<(), ViewError>,
    /// Durable run rows associated with this task. These do not prove live execution.
    pub recorded_running_seat_ids: Result<Vec<SeatId>, ViewError>,
    /// Whether the recorded-run seat list is complete for this task.
    pub recorded_running_seat_ids_coverage: Result<(), ViewError>,
    /// Independent persisted Pending fact, unaffected by seat snapshot availability.
    pub pending_obligations: Result<PendingWorkObligations, ViewError>,
}

/// Project Home Active work. Work and seat freshness are separate because their reads are not atomic.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkSnapshot {
    pub project: ProjectId,
    pub items: Vec<ProjectActiveWorkItem>,
    /// More matching Active-work candidates exist beyond this projection.
    pub has_more: bool,
    /// Durable cursor captured with the task, scope, and pending-obligation reads.
    pub work_cursor: EventCursor,
    /// Freshness of the independent Runtime-backed seat snapshot.
    pub seat_snapshot: Result<ActiveWorkSeatFreshness, ViewError>,
}

impl Runtime {
    /// Reads the newest completed work with declared results for Project Home.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or Store cannot read the work.
    pub async fn project_completed_work(
        &self,
        project: ProjectId,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<super::WorkSnapshot>, RuntimeError> {
        if limit == 0 || limit > hull_store::PROJECT_COMPLETED_WORK_PAGE_SIZE {
            return Err(RuntimeError::Store(hull_store::StoreError::LimitExceeded));
        }
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_completed_work(project, limit, offset))
            .await
    }

    /// Reads the complete Project Home Active-work projection without claiming a cross-section
    /// snapshot. Task, scope, pending obligations, and `work_cursor` share one Store transaction;
    /// active-seat associations and their freshness come from a separate seat snapshot. If that
    /// read fails, the Store work remains available and seat-derived facts are marked unavailable.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down before the read starts or the Store work
    /// projection cannot be read. Seat snapshot failures are represented as unavailable facts.
    pub async fn project_active_work_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectActiveWorkSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let work = self
            .store_call(move |store| store.project_active_work(project))
            .await?;
        let seat_snapshot = match self
            .seat_view_snapshot(project, ACTIVE_WORK_SEAT_LIMIT)
            .await
        {
            Ok(snapshot) => Ok(snapshot),
            Err(_) => Err(ViewError::Unavailable),
        };
        Ok(project_active_work_snapshot(work, &seat_snapshot))
    }
}

fn project_active_work_snapshot(
    work: ProjectActiveWorkPage,
    seat_snapshot: &Result<SeatViewSnapshot, ViewError>,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = match seat_snapshot {
        Ok(snapshot) => SeatSnapshotSource::Available(snapshot),
        Err(ViewError::Unknown) => SeatSnapshotSource::Unknown,
        Err(ViewError::Unavailable) => SeatSnapshotSource::Unavailable,
        Err(ViewError::Unsupported) => SeatSnapshotSource::Unsupported,
    };
    project_active_work_snapshot_from_seat_source(work, seat_snapshot)
}

pub(super) fn project_active_work_snapshot_with_seat_view(
    work: ProjectActiveWorkPage,
    seat_snapshot: &SeatViewSnapshot,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = if seat_snapshot.project == work.project {
        SeatSnapshotSource::Available(seat_snapshot)
    } else {
        SeatSnapshotSource::Unknown
    };
    project_active_work_snapshot_from_seat_source(work, seat_snapshot)
}

#[derive(Clone, Copy)]
enum SeatSnapshotSource<'a> {
    Available(&'a SeatViewSnapshot),
    Unknown,
    Unavailable,
    Unsupported,
}

fn project_active_work_snapshot_from_seat_source(
    work: ProjectActiveWorkPage,
    seat_snapshot: SeatSnapshotSource<'_>,
) -> ProjectActiveWorkSnapshot {
    let seat_freshness = match seat_snapshot {
        SeatSnapshotSource::Available(snapshot) => match &snapshot.availability {
            Ok(()) => Ok(ActiveWorkSeatFreshness {
                cursor: snapshot.cursor,
                observed_at: snapshot.observed_at,
            }),
            Err(ViewError::Unknown) => Err(ViewError::Unknown),
            Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
            Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
        },
        SeatSnapshotSource::Unknown => Err(ViewError::Unknown),
        SeatSnapshotSource::Unavailable => Err(ViewError::Unavailable),
        SeatSnapshotSource::Unsupported => Err(ViewError::Unsupported),
    };
    let items = work
        .items
        .into_iter()
        .map(|candidate| {
            let observed_active =
                active_seats_for_task(work.project, seat_snapshot, candidate.task);
            let recorded_running =
                recorded_seats_for_task(work.project, seat_snapshot, candidate.task);
            ProjectActiveWorkItem {
                task: candidate.task,
                title: candidate.title,
                scope: candidate.scope,
                cancellation: candidate.cancellation,
                observed_active_seat_ids: observed_active.seat_ids,
                observed_active_seat_ids_coverage: observed_active.coverage,
                recorded_running_seat_ids: recorded_running.seat_ids,
                recorded_running_seat_ids_coverage: recorded_running.coverage,
                pending_obligations: candidate.pending_obligations,
            }
        })
        .collect();
    ProjectActiveWorkSnapshot {
        project: work.project,
        items,
        has_more: work.has_more,
        work_cursor: work.work_cursor,
        seat_snapshot: seat_freshness,
    }
}

fn active_seats_for_task(
    project: ProjectId,
    snapshot: SeatSnapshotSource<'_>,
    task: TaskId,
) -> TaskSeatIds {
    project_seats_for_task(project, snapshot, task, false)
}

fn recorded_seats_for_task(
    project: ProjectId,
    snapshot: SeatSnapshotSource<'_>,
    task: TaskId,
) -> TaskSeatIds {
    project_seats_for_task(project, snapshot, task, true)
}

struct TaskSeatIds {
    seat_ids: Result<Vec<SeatId>, ViewError>,
    coverage: Result<(), ViewError>,
}

impl TaskSeatIds {
    fn unavailable(availability: Result<(), ViewError>) -> Self {
        let seat_ids = match &availability {
            Ok(()) => Ok(Vec::new()),
            Err(ViewError::Unknown) => Err(ViewError::Unknown),
            Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
            Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
        };
        Self {
            seat_ids,
            coverage: availability,
        }
    }
}

fn project_seats_for_task(
    project: ProjectId,
    snapshot: SeatSnapshotSource<'_>,
    task: TaskId,
    recorded: bool,
) -> TaskSeatIds {
    let snapshot = match snapshot {
        SeatSnapshotSource::Available(snapshot) => snapshot,
        SeatSnapshotSource::Unknown => {
            return TaskSeatIds::unavailable(Err(ViewError::Unknown));
        }
        SeatSnapshotSource::Unavailable => {
            return TaskSeatIds::unavailable(Err(ViewError::Unavailable));
        }
        SeatSnapshotSource::Unsupported => {
            return TaskSeatIds::unavailable(Err(ViewError::Unsupported));
        }
    };
    if snapshot.project != project {
        return TaskSeatIds::unavailable(Err(ViewError::Unknown));
    }
    if snapshot.availability != Ok(()) {
        return TaskSeatIds::unavailable(snapshot.availability);
    }
    let mut active_seats = Vec::new();
    let mut unknown = false;
    let mut unavailable = false;
    let mut unsupported = false;
    for seat in &snapshot.seats {
        match &seat.current_task {
            Ok(Some(current)) if current.id == task => {
                if (recorded && matches!(&seat.current_run, Ok(Some(_))))
                    || (!recorded && seat.execution == ExecutionState::Running)
                {
                    active_seats.push(seat.seat);
                } else if recorded {
                    match &seat.current_run {
                        Err(ViewError::Unknown) => unknown = true,
                        Err(ViewError::Unavailable) => unavailable = true,
                        Err(ViewError::Unsupported) => unsupported = true,
                        Ok(None | Some(_)) => {}
                    }
                } else if matches!(&seat.current_run, Ok(Some(_))) {
                    unknown = true;
                }
            }
            Err(ViewError::Unknown) => unknown = true,
            Err(ViewError::Unavailable) => unavailable = true,
            Err(ViewError::Unsupported) => unsupported = true,
            Ok(None) if !recorded && seat.execution == ExecutionState::Running => {
                unknown = true;
            }
            Ok(None | Some(_)) => {}
        }
    }
    let coverage = if unknown {
        Err(ViewError::Unknown)
    } else if unavailable {
        Err(ViewError::Unavailable)
    } else if unsupported {
        Err(ViewError::Unsupported)
    } else {
        Ok(())
    };
    let seat_ids = if active_seats.is_empty() {
        match &coverage {
            Ok(()) => Ok(active_seats),
            Err(ViewError::Unknown) => Err(ViewError::Unknown),
            Err(ViewError::Unavailable) => Err(ViewError::Unavailable),
            Err(ViewError::Unsupported) => Err(ViewError::Unsupported),
        }
    } else {
        Ok(active_seats)
    };
    TaskSeatIds { seat_ids, coverage }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, ProjectId, TaskId};
    use hull_store::{ProjectActiveWorkCandidate, Store};

    #[test]
    fn unavailable_seat_snapshot_preserves_store_work_and_pending_facts() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let owner = SeatId::new();
        let snapshot = project_active_work_snapshot(
            ProjectActiveWorkPage {
                project,
                items: vec![ProjectActiveWorkCandidate {
                    task,
                    title: "Ship feature".to_owned(),
                    scope: None,
                    cancellation: None,
                    pending_obligations: Ok(PendingWorkObligations {
                        count: 1,
                        owner_seat_ids: vec![owner],
                    }),
                }],
                has_more: false,
                work_cursor: EventCursor::new(3),
            },
            &Err(ViewError::Unavailable),
        );

        assert_eq!(snapshot.work_cursor, EventCursor::new(3));
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.seat_snapshot, Err(ViewError::Unavailable));
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids,
            Err(ViewError::Unavailable)
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids_coverage,
            Err(ViewError::Unavailable)
        );
        assert_eq!(
            snapshot.items[0].pending_obligations,
            Ok(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![owner],
            })
        );
    }

    #[tokio::test]
    async fn runtime_reads_complete_project_active_work_from_store() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        runtime
            .create_project(
                CommandId::new(),
                project,
                "Active work".to_owned(),
                std::env::temp_dir(),
            )
            .await
            .unwrap();
        runtime
            .create_seat(
                CommandId::new(),
                project,
                seat,
                "Builder".to_owned(),
                "implementer".to_owned(),
            )
            .await
            .unwrap();
        runtime
            .create_task(
                CommandId::new(),
                project,
                task,
                "Ship feature".to_owned(),
                seat,
            )
            .await
            .unwrap();

        let seat_view = runtime
            .seat_view_snapshot(project, ACTIVE_WORK_SEAT_LIMIT)
            .await
            .unwrap();
        let snapshot = runtime
            .project_active_work_snapshot_with_seat_view(project, &seat_view)
            .await
            .unwrap();

        assert_eq!(snapshot.project, project);
        assert_eq!(snapshot.items.len(), 1);
        assert!(!snapshot.has_more);
        assert_eq!(snapshot.items[0].scope, None);
        assert_eq!(
            snapshot.items[0].pending_obligations,
            Ok(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
        );
        assert_eq!(snapshot.items[0].observed_active_seat_ids, Ok(Vec::new()));
        assert_eq!(snapshot.items[0].observed_active_seat_ids_coverage, Ok(()));
        assert_eq!(
            snapshot.seat_snapshot,
            Ok(ActiveWorkSeatFreshness {
                cursor: seat_view.cursor,
                observed_at: seat_view.observed_at,
            })
        );
        runtime
            .shutdown(super::super::ShutdownMode::Drain)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn oversized_seat_roster_does_not_hide_active_work() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let store = Store::open(root.path().join("store.sqlite")).unwrap();
        store
            .create_project(
                CommandId::new(),
                project,
                "Active work",
                std::path::Path::new("/project"),
            )
            .unwrap();
        let owner = SeatId::new();
        for index in 0..=ACTIVE_WORK_SEAT_LIMIT {
            let seat = if index == 0 { owner } else { SeatId::new() };
            store
                .create_seat(
                    CommandId::new(),
                    project,
                    seat,
                    &format!("Builder {index}"),
                    "implementer",
                )
                .unwrap();
        }
        let task = TaskId::new();
        store
            .create_task(CommandId::new(), project, task, "Ship feature", owner)
            .unwrap();
        let runtime =
            Runtime::new(store, root.path().join("artifacts"), Vec::new(), Vec::new()).unwrap();

        let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();

        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.items[0].task, task);
        assert_eq!(
            snapshot.items[0].pending_obligations,
            Ok(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![owner],
            })
        );
        assert_eq!(snapshot.seat_snapshot, Err(ViewError::Unavailable));
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids,
            Err(ViewError::Unavailable)
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids_coverage,
            Err(ViewError::Unavailable)
        );
        runtime
            .shutdown(super::super::ShutdownMode::Drain)
            .await
            .unwrap();
    }
}
