use super::{
    PendingWorkObligations, ProjectActiveWorkPage, Runtime, RuntimeError, WorkCancellationRecord,
};
use hull_core::{
    EventCursor, ExecutionState, ProjectId, SeatId, SeatViewSnapshot, TaskId, Timestamp,
    ViewAvailability,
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
    pub scope: ViewAvailability<hull_core::Scope>,
    /// Persisted cancellation declaration, separate from execution and pending-obligation facts.
    #[serde(default)]
    pub cancellation: Option<WorkCancellationRecord>,
    /// Seats whose active execution is observed in this Runtime process.
    /// A non-empty list preserves positive observations even when other seats are unknown.
    pub observed_active_seat_ids: ViewAvailability<Vec<SeatId>>,
    /// Whether the observed-active seat list is complete for this task.
    pub observed_active_seat_ids_coverage: ViewAvailability<()>,
    /// Durable run rows associated with this task. These do not prove live execution.
    pub recorded_running_seat_ids: ViewAvailability<Vec<SeatId>>,
    /// Whether the recorded-run seat list is complete for this task.
    pub recorded_running_seat_ids_coverage: ViewAvailability<()>,
    /// Independent persisted Pending fact, unaffected by seat snapshot availability.
    pub pending_obligations: ViewAvailability<PendingWorkObligations>,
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
    pub seat_snapshot: ViewAvailability<ActiveWorkSeatFreshness>,
}

impl Runtime {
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
            Ok(snapshot) => ViewAvailability::Available(snapshot),
            Err(_) => ViewAvailability::Unavailable,
        };
        Ok(project_active_work_snapshot(work, &seat_snapshot))
    }
}

fn project_active_work_snapshot(
    work: ProjectActiveWorkPage,
    seat_snapshot: &ViewAvailability<SeatViewSnapshot>,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = match seat_snapshot {
        ViewAvailability::Available(snapshot) => SeatSnapshotSource::Available(snapshot),
        ViewAvailability::Unknown => SeatSnapshotSource::Unknown,
        ViewAvailability::Unavailable => SeatSnapshotSource::Unavailable,
        ViewAvailability::Unsupported => SeatSnapshotSource::Unsupported,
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
            ViewAvailability::Available(()) => {
                ViewAvailability::Available(ActiveWorkSeatFreshness {
                    cursor: snapshot.cursor,
                    observed_at: snapshot.observed_at,
                })
            }
            ViewAvailability::Unknown => ViewAvailability::Unknown,
            ViewAvailability::Unavailable => ViewAvailability::Unavailable,
            ViewAvailability::Unsupported => ViewAvailability::Unsupported,
        },
        SeatSnapshotSource::Unknown => ViewAvailability::Unknown,
        SeatSnapshotSource::Unavailable => ViewAvailability::Unavailable,
        SeatSnapshotSource::Unsupported => ViewAvailability::Unsupported,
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
    seat_ids: ViewAvailability<Vec<SeatId>>,
    coverage: ViewAvailability<()>,
}

impl TaskSeatIds {
    fn unavailable(availability: ViewAvailability<()>) -> Self {
        let seat_ids = match &availability {
            ViewAvailability::Available(()) => ViewAvailability::Available(Vec::new()),
            ViewAvailability::Unknown => ViewAvailability::Unknown,
            ViewAvailability::Unavailable => ViewAvailability::Unavailable,
            ViewAvailability::Unsupported => ViewAvailability::Unsupported,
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
            return TaskSeatIds::unavailable(ViewAvailability::Unknown);
        }
        SeatSnapshotSource::Unavailable => {
            return TaskSeatIds::unavailable(ViewAvailability::Unavailable);
        }
        SeatSnapshotSource::Unsupported => {
            return TaskSeatIds::unavailable(ViewAvailability::Unsupported);
        }
    };
    if snapshot.project != project {
        return TaskSeatIds::unavailable(ViewAvailability::Unknown);
    }
    if snapshot.availability != ViewAvailability::Available(()) {
        return TaskSeatIds::unavailable(snapshot.availability.clone());
    }
    let mut active_seats = Vec::new();
    let mut unknown = false;
    let mut unavailable = false;
    let mut unsupported = false;
    for seat in &snapshot.seats {
        match &seat.current_task {
            ViewAvailability::Available(Some(current)) if current.id == task => {
                if (recorded && matches!(&seat.current_run, ViewAvailability::Available(Some(_))))
                    || (!recorded && seat.delivery.execution == ExecutionState::Active)
                {
                    active_seats.push(seat.seat);
                } else if recorded {
                    match &seat.current_run {
                        ViewAvailability::Unknown => unknown = true,
                        ViewAvailability::Unavailable => unavailable = true,
                        ViewAvailability::Unsupported => unsupported = true,
                        ViewAvailability::Available(None | Some(_)) => {}
                    }
                } else if matches!(&seat.current_run, ViewAvailability::Available(Some(_)))
                    || matches!(
                        seat.delivery.execution,
                        ExecutionState::Unknown | ExecutionState::Stopping
                    )
                {
                    // Without a positive local active observation, absence is not proof
                    // that execution stopped, even if no durable run row is available.
                    unknown = true;
                }
            }
            ViewAvailability::Unknown => unknown = true,
            ViewAvailability::Unavailable => unavailable = true,
            ViewAvailability::Unsupported => unsupported = true,
            ViewAvailability::Available(None)
                if !recorded && seat.delivery.execution == ExecutionState::Active =>
            {
                unknown = true;
            }
            ViewAvailability::Available(None | Some(_)) => {}
        }
    }
    let coverage = if unknown {
        ViewAvailability::Unknown
    } else if unavailable {
        ViewAvailability::Unavailable
    } else if unsupported {
        ViewAvailability::Unsupported
    } else {
        ViewAvailability::Available(())
    };
    let seat_ids = if active_seats.is_empty() {
        match &coverage {
            ViewAvailability::Available(()) => ViewAvailability::Available(active_seats),
            ViewAvailability::Unknown => ViewAvailability::Unknown,
            ViewAvailability::Unavailable => ViewAvailability::Unavailable,
            ViewAvailability::Unsupported => ViewAvailability::Unsupported,
        }
    } else {
        ViewAvailability::Available(active_seats)
    };
    TaskSeatIds { seat_ids, coverage }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        CommandId, DeliveryGuardState, DeliveryPolicy, LastActivity, ProjectId, QueueItemId, Scope,
        SeatAttention, SeatDeliveryControl, SeatLifecycleState, SeatTaskSummary,
    };
    use hull_store::{ProjectActiveWorkCandidate, Store};

    fn seat_view(
        project: ProjectId,
        seat: SeatId,
        task: ViewAvailability<Option<SeatTaskSummary>>,
    ) -> hull_core::SeatView {
        hull_core::SeatView {
            project,
            seat,
            pod: ViewAvailability::Unknown,
            generation: ViewAvailability::Unknown,
            display_name: "Builder".to_owned(),
            lifecycle: ViewAvailability::Available(SeatLifecycleState::Awake),
            attention: SeatAttention::None,
            current_task: task,
            current_run: ViewAvailability::Available(Some(hull_core::RunId::new())),
            route_label: ViewAvailability::Unknown,
            last_activity: LastActivity::NeverActive,
            usage: ViewAvailability::Unknown,
            delivery: SeatDeliveryControl {
                desired_policy: ViewAvailability::Available(DeliveryPolicy::Automatic),
                effective_guard: DeliveryGuardState::Open,
                execution: ExecutionState::Active,
                quiescence: hull_core::QuiescenceState::Quiescent,
                control_revision: ViewAvailability::Available(0),
                held_delivery_count: ViewAvailability::Available(0),
                reason: None,
            },
        }
    }

    #[test]
    fn active_work_keeps_running_and_pending_facts_separate() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let seat = SeatId::new();
        let page = ProjectActiveWorkPage {
            project,
            items: vec![ProjectActiveWorkCandidate {
                task,
                title: "Ship feature".to_owned(),
                scope: ViewAvailability::Available(Scope::new(project, None, None).unwrap()),
                cancellation: None,
                pending_obligations: ViewAvailability::Available(PendingWorkObligations {
                    count: 1,
                    owner_seat_ids: vec![seat],
                }),
            }],
            has_more: false,
            work_cursor: EventCursor::new(12),
        };
        let observed_at = Timestamp::now();
        let seat_snapshot = SeatViewSnapshot {
            project,
            cursor: EventCursor::new(10),
            observed_at,
            availability: ViewAvailability::Available(()),
            seats: vec![seat_view(
                project,
                seat,
                ViewAvailability::Available(Some(SeatTaskSummary {
                    id: task,
                    title: "Ship feature".to_owned(),
                })),
            )],
        };

        let existing_api = project_active_work_snapshot(
            page.clone(),
            &ViewAvailability::Available(seat_snapshot.clone()),
        );
        let snapshot = project_active_work_snapshot_with_seat_view(page, &seat_snapshot);
        assert_eq!(snapshot, existing_api);
        assert_eq!(snapshot.work_cursor, EventCursor::new(12));
        assert_eq!(
            snapshot.seat_snapshot,
            ViewAvailability::Available(ActiveWorkSeatFreshness {
                cursor: EventCursor::new(10),
                observed_at,
            })
        );
        let item = &snapshot.items[0];
        assert_eq!(
            item.observed_active_seat_ids,
            ViewAvailability::Available(vec![seat])
        );
        assert_eq!(
            item.observed_active_seat_ids_coverage,
            ViewAvailability::Available(())
        );
        assert_eq!(
            item.recorded_running_seat_ids,
            ViewAvailability::Available(vec![seat])
        );
        assert_eq!(
            item.recorded_running_seat_ids_coverage,
            ViewAvailability::Available(())
        );
        assert_eq!(
            item.pending_obligations,
            ViewAvailability::Available(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
        );
    }

    #[test]
    fn persisted_running_row_is_recorded_without_claiming_local_execution() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let seat = SeatId::new();
        let page = ProjectActiveWorkPage {
            project,
            items: vec![ProjectActiveWorkCandidate {
                task,
                title: "Ship feature".to_owned(),
                scope: ViewAvailability::Unknown,
                cancellation: None,
                pending_obligations: ViewAvailability::Available(PendingWorkObligations {
                    count: 1,
                    owner_seat_ids: vec![seat],
                }),
            }],
            has_more: false,
            work_cursor: EventCursor::new(3),
        };
        let mut seat = seat_view(
            project,
            seat,
            ViewAvailability::Available(Some(SeatTaskSummary {
                id: task,
                title: "Ship feature".to_owned(),
            })),
        );
        let seat_id = seat.seat;
        seat.delivery.execution = ExecutionState::Unknown;
        let snapshot = SeatViewSnapshot {
            project,
            cursor: EventCursor::new(4),
            observed_at: Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![seat],
        };

        let item = &project_active_work_snapshot_with_seat_view(page, &snapshot).items[0];

        assert_eq!(item.observed_active_seat_ids, ViewAvailability::Unknown);
        assert_eq!(
            item.observed_active_seat_ids_coverage,
            ViewAvailability::Unknown
        );
        assert_eq!(
            item.recorded_running_seat_ids,
            ViewAvailability::Available(vec![seat_id])
        );
        assert_eq!(
            item.recorded_running_seat_ids_coverage,
            ViewAvailability::Available(())
        );
    }

    #[test]
    fn positive_active_seats_survive_incomplete_task_membership() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let local_seat = SeatId::new();
        let recorded_seat = SeatId::new();
        let unknown_seat = SeatId::new();
        let mut recorded_only = seat_view(
            project,
            recorded_seat,
            ViewAvailability::Available(Some(SeatTaskSummary {
                id: task,
                title: "Ship feature".to_owned(),
            })),
        );
        recorded_only.delivery.execution = ExecutionState::Unknown;
        let mut unknown_association = seat_view(project, unknown_seat, ViewAvailability::Unknown);
        unknown_association.delivery.execution = ExecutionState::Unknown;
        let snapshot = SeatViewSnapshot {
            project,
            cursor: EventCursor::new(4),
            observed_at: Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![
                seat_view(
                    project,
                    local_seat,
                    ViewAvailability::Available(Some(SeatTaskSummary {
                        id: task,
                        title: "Ship feature".to_owned(),
                    })),
                ),
                recorded_only,
                unknown_association,
            ],
        };
        let page = ProjectActiveWorkPage {
            project,
            items: vec![ProjectActiveWorkCandidate {
                task,
                title: "Ship feature".to_owned(),
                scope: ViewAvailability::Unknown,
                cancellation: None,
                pending_obligations: ViewAvailability::Available(PendingWorkObligations {
                    count: 1,
                    owner_seat_ids: vec![local_seat],
                }),
            }],
            has_more: false,
            work_cursor: EventCursor::new(3),
        };

        let item = &project_active_work_snapshot_with_seat_view(page, &snapshot).items[0];

        assert_eq!(
            item.observed_active_seat_ids,
            ViewAvailability::Available(vec![local_seat])
        );
        assert_eq!(
            item.observed_active_seat_ids_coverage,
            ViewAvailability::Unknown
        );
        assert_eq!(
            item.recorded_running_seat_ids,
            ViewAvailability::Available(vec![local_seat, recorded_seat])
        );
        assert_eq!(
            item.recorded_running_seat_ids_coverage,
            ViewAvailability::Unknown
        );
    }

    #[test]
    fn reused_seat_snapshot_from_another_project_is_not_trusted() {
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let seat_snapshot = SeatViewSnapshot {
            project: other_project,
            cursor: EventCursor::new(10),
            observed_at: Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: Vec::new(),
        };
        let work = ProjectActiveWorkPage {
            project,
            items: Vec::new(),
            has_more: false,
            work_cursor: EventCursor::new(12),
        };

        let snapshot = project_active_work_snapshot_with_seat_view(work, &seat_snapshot);

        assert_eq!(snapshot.work_cursor, EventCursor::new(12));
        assert_eq!(snapshot.seat_snapshot, ViewAvailability::Unknown);
    }

    #[test]
    fn active_seats_remain_unknown_when_task_association_is_unavailable() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let seat = SeatId::new();
        let snapshot = SeatViewSnapshot {
            project,
            cursor: EventCursor::new(4),
            observed_at: Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![seat_view(project, seat, ViewAvailability::Unknown)],
        };

        let active_work = project_active_work_snapshot(
            ProjectActiveWorkPage {
                project,
                items: vec![ProjectActiveWorkCandidate {
                    task,
                    title: "Ship feature".to_owned(),
                    scope: ViewAvailability::Unavailable,
                    cancellation: None,
                    pending_obligations: ViewAvailability::Available(PendingWorkObligations {
                        count: 1,
                        owner_seat_ids: vec![seat],
                    }),
                }],
                has_more: false,
                work_cursor: EventCursor::new(3),
            },
            &ViewAvailability::Available(snapshot),
        );

        assert_eq!(
            active_work.items[0].observed_active_seat_ids,
            ViewAvailability::Unknown
        );
        assert_eq!(
            active_work.items[0].pending_obligations,
            ViewAvailability::Available(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
        );
    }

    #[test]
    fn active_execution_without_task_association_keeps_running_unknown() {
        let project = ProjectId::new();
        let task = TaskId::new();
        let seat = SeatId::new();
        let mut seat = seat_view(project, seat, ViewAvailability::Available(None));
        seat.delivery.execution = ExecutionState::Active;
        let snapshot = SeatViewSnapshot {
            project,
            cursor: EventCursor::new(4),
            observed_at: Timestamp::now(),
            availability: ViewAvailability::Available(()),
            seats: vec![seat],
        };

        assert_eq!(
            active_seats_for_task(project, SeatSnapshotSource::Available(&snapshot), task).seat_ids,
            ViewAvailability::Unknown
        );
    }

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
                    scope: ViewAvailability::Unavailable,
                    cancellation: None,
                    pending_obligations: ViewAvailability::Available(PendingWorkObligations {
                        count: 1,
                        owner_seat_ids: vec![owner],
                    }),
                }],
                has_more: false,
                work_cursor: EventCursor::new(3),
            },
            &ViewAvailability::Unavailable,
        );

        assert_eq!(snapshot.work_cursor, EventCursor::new(3));
        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.seat_snapshot, ViewAvailability::Unavailable);
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids,
            ViewAvailability::Unavailable
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids_coverage,
            ViewAvailability::Unavailable
        );
        assert_eq!(
            snapshot.items[0].pending_obligations,
            ViewAvailability::Available(PendingWorkObligations {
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
            .submit(super::super::RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Active work".to_owned(),
                root: None,
            })
            .await
            .unwrap();
        runtime
            .submit(super::super::RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".to_owned(),
                role: "implementer".to_owned(),
            })
            .await
            .unwrap();
        runtime
            .submit(super::super::RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "Ship feature".to_owned(),
                queue_item: QueueItemId::new(),
                owner: seat,
            })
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
        assert_eq!(snapshot.items[0].scope, ViewAvailability::Unavailable);
        assert_eq!(
            snapshot.items[0].pending_obligations,
            ViewAvailability::Available(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![seat],
            })
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids,
            ViewAvailability::Available(Vec::new())
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids_coverage,
            ViewAvailability::Available(())
        );
        assert_eq!(
            snapshot.seat_snapshot,
            ViewAvailability::Available(ActiveWorkSeatFreshness {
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
            .create_project(CommandId::new(), project, "Active work")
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
            .create_task(
                CommandId::new(),
                project,
                task,
                "Ship feature",
                QueueItemId::new(),
                owner,
            )
            .unwrap();
        let runtime =
            Runtime::new(store, root.path().join("artifacts"), Vec::new(), Vec::new()).unwrap();

        let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();

        assert_eq!(snapshot.items.len(), 1);
        assert_eq!(snapshot.items[0].task, task);
        assert_eq!(
            snapshot.items[0].pending_obligations,
            ViewAvailability::Available(PendingWorkObligations {
                count: 1,
                owner_seat_ids: vec![owner],
            })
        );
        assert_eq!(snapshot.seat_snapshot, ViewAvailability::Unavailable);
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids,
            ViewAvailability::Unavailable
        );
        assert_eq!(
            snapshot.items[0].observed_active_seat_ids_coverage,
            ViewAvailability::Unavailable
        );
        runtime
            .shutdown(super::super::ShutdownMode::Drain)
            .await
            .unwrap();
    }
}
