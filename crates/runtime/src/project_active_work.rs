use super::{
    PendingWorkObligations, ProjectActiveWorkPage, Runtime, RuntimeError, WorkCancellationRecord,
};
use hull_core::{
    ExecutionState, ProjectCompletedWorkItem, ProjectId, RunId, SeatId, SeatViewSnapshot, TaskId,
    Timestamp, ViewError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const ACTIVE_WORK_SEAT_LIMIT: usize = 500;
type ObservedRuns = HashMap<RunId, (SeatId, Option<TaskId>)>;

pub(crate) struct LocalActiveWorkPage {
    pub snapshot: ProjectActiveWorkSnapshot,
    pub item_metadata: Vec<(bool, bool)>,
    pub next_after: Option<(bool, TaskId)>,
}

/// Observation time for the separately read Store seat projection; Runtime registration is read afterward.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActiveWorkSeatFreshness {
    pub observed_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkItem {
    pub task: TaskId,
    pub title: String,
    pub scope: Option<hull_core::Scope>,
    /// Persisted cancellation declaration, separate from execution and pending-obligation facts.
    pub cancellation: Option<WorkCancellationRecord>,
    /// Seats with an unfinished Runtime registration matching the separately read seat projection.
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
    /// Freshness of the independent Runtime-backed seat snapshot.
    pub seat_snapshot: Result<ActiveWorkSeatFreshness, ViewError>,
}

/// Completed-work rows and their continuation for Project Home.
#[derive(Clone, Debug)]
pub struct ProjectCompletedWorkPage {
    pub items: Vec<ProjectCompletedWorkItem>,
    pub next_offset: Option<usize>,
}

impl Runtime {
    /// Reads a page of newest completed work without exposing the lookahead row.
    ///
    /// Full canonical outcome text and evidence are available through the paged outcome read.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or Store cannot read the work.
    pub async fn project_completed_work_page(
        &self,
        project: ProjectId,
        offset: usize,
    ) -> Result<ProjectCompletedWorkPage, RuntimeError> {
        const PAGE_SIZE: usize = hull_store::PROJECT_COMPLETED_WORK_PAGE_SIZE;
        let mut items = self
            .store_call(move |store| store.project_completed_work(project, PAGE_SIZE + 1, offset))
            .await?;
        let next_offset = (items.len() > PAGE_SIZE).then(|| offset.saturating_add(PAGE_SIZE));
        items.truncate(PAGE_SIZE);
        Ok(ProjectCompletedWorkPage { items, next_offset })
    }

    /// Reads the complete Project Home Active-work projection without claiming a cross-section
    /// snapshot. Task, scope and pending obligations share one Store transaction;
    /// active-seat associations and their freshness come from a separate seat snapshot. If that
    /// read fails, the Store work remains available and seat-derived facts are marked unavailable.
    ///
    /// # Errors
    /// Returns an error if the Store work projection cannot be read. Seat snapshot failures are
    /// represented as unavailable facts.
    pub async fn project_active_work_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectActiveWorkSnapshot, RuntimeError> {
        let work = self
            .store_call(move |store| store.project_active_work(project))
            .await?;
        let seat_snapshot = match self
            .store_call(move |store| store.seat_view_snapshot(project, ACTIVE_WORK_SEAT_LIMIT))
            .await
        {
            Ok(snapshot) => Ok(snapshot),
            Err(_) => Err(ViewError::Unavailable),
        };
        Ok(project_active_work_snapshot(
            work,
            &seat_snapshot,
            &self.observed_project_runs(project),
        ))
    }

    pub(crate) async fn project_active_work_page_admitted(
        &self,
        project: ProjectId,
        caller: (RunId, SeatId),
        after: Option<(bool, TaskId)>,
        limit: usize,
    ) -> Result<LocalActiveWorkPage, RuntimeError> {
        let page = self
            .store_call(move |store| {
                store.project_tool_active_work_page_for_run_owner(caller, project, after, limit)
            })
            .await?;
        let seat_snapshot = self
            .store_call(move |store| store.active_work_seats(project))
            .await;
        let source = match &seat_snapshot {
            Ok(snapshot) => SeatSnapshotSource::WorkOnly(snapshot),
            Err(_) => SeatSnapshotSource::Error(ViewError::Unavailable),
        };
        Ok(LocalActiveWorkPage {
            snapshot: project_active_work_snapshot_from_seat_source(
                page.work,
                source,
                &self.observed_project_runs(project),
            ),
            item_metadata: page.item_metadata,
            next_after: page.next_after,
        })
    }

    pub(super) fn observed_project_runs(
        &self,
        project: ProjectId,
    ) -> Result<ObservedRuns, ViewError> {
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| ViewError::Unavailable)?;
        Ok(active
            .iter()
            .filter(|(_, run)| run.project == Some(project) && !run.done.is_cancelled())
            .map(|(id, run)| (*id, (run.owner, run.task)))
            .collect())
    }
}

fn project_active_work_snapshot(
    work: ProjectActiveWorkPage,
    seat_snapshot: &Result<SeatViewSnapshot, ViewError>,
    observed_runs: &Result<ObservedRuns, ViewError>,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = match seat_snapshot {
        Ok(snapshot) => SeatSnapshotSource::Available(snapshot),
        Err(error) => SeatSnapshotSource::Error(*error),
    };
    project_active_work_snapshot_from_seat_source(work, seat_snapshot, observed_runs)
}

pub(super) fn project_active_work_snapshot_with_seat_view(
    work: ProjectActiveWorkPage,
    seat_snapshot: &SeatViewSnapshot,
    observed_runs: &Result<ObservedRuns, ViewError>,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = if seat_snapshot.project == work.project {
        SeatSnapshotSource::Available(seat_snapshot)
    } else {
        SeatSnapshotSource::Error(ViewError::Unknown)
    };
    project_active_work_snapshot_from_seat_source(work, seat_snapshot, observed_runs)
}

#[derive(Clone, Copy)]
enum SeatSnapshotSource<'a> {
    Available(&'a SeatViewSnapshot),
    WorkOnly(&'a hull_store::ActiveWorkSeatSnapshot),
    Error(ViewError),
}

struct WorkSeat {
    seat: SeatId,
    execution: ExecutionState,
    current_task: Result<Option<TaskId>, ViewError>,
    current_run: Result<Option<RunId>, ViewError>,
}

struct WorkSeatSnapshot {
    observed_at: Timestamp,
    seats: Vec<WorkSeat>,
}

impl SeatSnapshotSource<'_> {
    fn for_project(self, project: ProjectId) -> Result<WorkSeatSnapshot, ViewError> {
        match self {
            Self::Available(snapshot) if snapshot.project == project => {
                snapshot.availability?;
                Ok(WorkSeatSnapshot {
                    observed_at: snapshot.observed_at,
                    seats: snapshot
                        .seats
                        .iter()
                        .map(|seat| WorkSeat {
                            seat: seat.seat,
                            execution: seat.execution,
                            current_task: seat
                                .current_task
                                .as_ref()
                                .map(|task| task.as_ref().map(|task| task.id))
                                .map_err(|error| *error),
                            current_run: seat.current_run,
                        })
                        .collect(),
                })
            }
            Self::WorkOnly(snapshot) if snapshot.project == project => Ok(WorkSeatSnapshot {
                observed_at: snapshot.observed_at,
                seats: snapshot
                    .seats
                    .iter()
                    .map(|seat| WorkSeat {
                        seat: seat.seat,
                        execution: if seat.running.is_some() {
                            ExecutionState::Running
                        } else {
                            ExecutionState::Idle
                        },
                        current_task: Ok(seat.running.map(|(_, task)| task)),
                        current_run: Ok(seat.running.map(|(run, _)| run)),
                    })
                    .collect(),
            }),
            Self::Available(_) | Self::WorkOnly(_) => Err(ViewError::Unknown),
            Self::Error(error) => Err(error),
        }
    }
}

fn project_active_work_snapshot_from_seat_source(
    work: ProjectActiveWorkPage,
    seat_snapshot: SeatSnapshotSource<'_>,
    observed_runs: &Result<ObservedRuns, ViewError>,
) -> ProjectActiveWorkSnapshot {
    let seat_snapshot = seat_snapshot.for_project(work.project);
    let seat_freshness = seat_snapshot
        .as_ref()
        .map(|snapshot| ActiveWorkSeatFreshness {
            observed_at: snapshot.observed_at,
        })
        .map_err(|error| *error);
    let unaligned = match (&seat_snapshot, observed_runs) {
        (Ok(snapshot), Ok(runs)) => runs.iter().any(|(run, (owner, task))| {
            !snapshot.seats.iter().any(|seat| {
                seat.seat == *owner
                    && seat.current_run == Ok(Some(*run))
                    && task.is_some_and(|task| seat.current_task == Ok(Some(task)))
            })
        }),
        _ => false,
    };
    let items = work
        .items
        .into_iter()
        .map(|candidate| {
            let observed_active =
                active_seats_for_task(&seat_snapshot, candidate.task, observed_runs, unaligned);
            let recorded_running = recorded_seats_for_task(&seat_snapshot, candidate.task);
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
        seat_snapshot: seat_freshness,
    }
}

fn active_seats_for_task(
    snapshot: &Result<WorkSeatSnapshot, ViewError>,
    task: TaskId,
    observed_runs: &Result<ObservedRuns, ViewError>,
    unaligned: bool,
) -> TaskSeatIds {
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(error) => return TaskSeatIds::unavailable(Err(*error)),
    };
    let observed_runs = match observed_runs {
        Ok(runs) => runs,
        Err(error) => return TaskSeatIds::unavailable(Err(*error)),
    };
    let mut unknown = unaligned;
    let mut unavailable = false;
    let mut unsupported = false;
    let mut seats = Vec::new();
    for seat in &snapshot.seats {
        match (&seat.current_task, &seat.current_run) {
            (Ok(Some(current)), Ok(Some(run))) if *current == task => {
                if observed_runs.get(run) == Some(&(seat.seat, Some(task)))
                    && seat.execution == ExecutionState::Running
                {
                    seats.push(seat.seat);
                } else {
                    unknown = true;
                }
            }
            (Err(ViewError::Unknown), _) | (_, Err(ViewError::Unknown)) => unknown = true,
            (Err(ViewError::Unavailable), _) | (_, Err(ViewError::Unavailable)) => {
                unavailable = true
            }
            (Err(ViewError::Unsupported), _) | (_, Err(ViewError::Unsupported)) => {
                unsupported = true
            }
            (Ok(None), Ok(Some(_))) => unknown = true,
            (Ok(Some(current)), Ok(None)) if *current == task => unknown = true,
            (Ok(None), Ok(None)) if seat.execution == ExecutionState::Running => unknown = true,
            _ => {}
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
    TaskSeatIds::from_coverage(seats, coverage)
}

struct TaskSeatIds {
    seat_ids: Result<Vec<SeatId>, ViewError>,
    coverage: Result<(), ViewError>,
}

impl TaskSeatIds {
    fn from_coverage(seats: Vec<SeatId>, coverage: Result<(), ViewError>) -> Self {
        let seat_ids = if seats.is_empty() {
            coverage.map(|()| seats)
        } else {
            Ok(seats)
        };
        Self { seat_ids, coverage }
    }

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

fn recorded_seats_for_task(
    snapshot: &Result<WorkSeatSnapshot, ViewError>,
    task: TaskId,
) -> TaskSeatIds {
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(error) => return TaskSeatIds::unavailable(Err(*error)),
    };
    let mut active_seats = Vec::new();
    let mut unknown = false;
    let mut unavailable = false;
    let mut unsupported = false;
    for seat in &snapshot.seats {
        match &seat.current_task {
            Ok(Some(current)) if *current == task => match &seat.current_run {
                Ok(Some(_)) => active_seats.push(seat.seat),
                Err(ViewError::Unknown) => unknown = true,
                Err(ViewError::Unavailable) => unavailable = true,
                Err(ViewError::Unsupported) => unsupported = true,
                Ok(None) => {}
            },
            Err(ViewError::Unknown) => unknown = true,
            Err(ViewError::Unavailable) => unavailable = true,
            Err(ViewError::Unsupported) => unsupported = true,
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
    TaskSeatIds::from_coverage(active_seats, coverage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::ProjectActiveWorkCandidate;
    use hull_core::{ProjectId, TaskId};
    use hull_store::Store;

    #[tokio::test]
    async fn persisted_running_without_a_runtime_execution_is_not_observed_active() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open_local(directory.path()).await.unwrap();
        let (project, seat, task, run) = (
            ProjectId::new(),
            SeatId::new(),
            TaskId::new(),
            hull_core::RunId::new(),
        );
        let root = directory.path().canonicalize().unwrap();
        // Opening Store after seeding would interrupt the run. Record it on Runtime's
        // existing coordinator without registering a live execution.
        runtime
            .store_call(move |store| {
                store.create_project(project, "Scratch", &root)?;
                store.create_seat(project, seat, "Builder", "worker")?;
                store.create_task(project, task, "Work", seat)?;
                store.begin_run(&hull_store::NewRun {
                    id: run,
                    target: hull_core::RunTarget::Project { project, task },
                    seat,
                    route_id: "route".into(),
                    model: "fixture".into(),
                })
            })
            .await
            .unwrap();
        let snapshot = runtime.project_active_work_snapshot(project).await.unwrap();
        let item = snapshot
            .items
            .iter()
            .find(|item| item.task == task)
            .unwrap();
        assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
        assert_eq!(
            item.observed_active_seat_ids,
            Err(hull_core::ViewError::Unknown)
        );
        assert_eq!(
            item.observed_active_seat_ids_coverage,
            Err(hull_core::ViewError::Unknown)
        );
        let view = runtime.seat_view_snapshot(project, 500).await.unwrap();
        let supplied = runtime
            .project_active_work_snapshot_with_seat_view(project, &view)
            .await
            .unwrap();
        let item = supplied
            .items
            .iter()
            .find(|item| item.task == task)
            .unwrap();
        assert_eq!(item.recorded_running_seat_ids, Ok(vec![seat]));
        assert_eq!(
            item.observed_active_seat_ids,
            Err(hull_core::ViewError::Unknown)
        );
        assert_eq!(
            item.observed_active_seat_ids_coverage,
            Err(hull_core::ViewError::Unknown)
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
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
                    scope: None,
                    cancellation: None,
                    pending_obligations: Ok(PendingWorkObligations {
                        count: 1,
                        owner_seat_ids: vec![owner],
                    }),
                }],
                has_more: false,
            },
            &Err(ViewError::Unavailable),
            &Ok(HashMap::new()),
        );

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
        let runtime = crate::tests::test_runtime(root.path());
        crate::tests::create_project_and_task(&runtime, project, seat, task).await;

        let home = runtime
            .project_home_snapshot(project, ACTIVE_WORK_SEAT_LIMIT, false)
            .await;
        let snapshot = home.active_work.unwrap();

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
                observed_at: home.seat_view.unwrap().observed_at,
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
            .create_project(project, "Active work", std::path::Path::new("/project"))
            .unwrap();
        let owner = SeatId::new();
        for index in 0..=ACTIVE_WORK_SEAT_LIMIT {
            let seat = if index == 0 { owner } else { SeatId::new() };
            store
                .create_seat(project, seat, &format!("Builder {index}"), "implementer")
                .unwrap();
        }
        let task = TaskId::new();
        store
            .create_task(project, task, "Ship feature", owner)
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
