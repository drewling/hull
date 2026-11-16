use hull_core::{
    CommandId, CreateRoutineInput, MissedRunPolicy, OccurrenceDisposition, OccurrenceResolution,
    OccurrenceTiming, PinnedRoutineWork, ProjectId, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Scope, SeatId, SkipReason, Timestamp, ValidatedZone,
};
use hull_runtime::{Runtime, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    _directory: TempDir,
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
}

impl Fixture {
    async fn new() -> TestResult<Self> {
        let directory = TempDir::new()?;
        let runtime = Runtime::new(
            Store::open(directory.path().join("hull.sqlite3"))?,
            directory.path().join("artifacts"),
            vec![],
            vec![],
        )?;
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .create_project(
                CommandId::new(),
                project,
                "DST project".into(),
                directory.path().to_path_buf(),
            )
            .await?;
        runtime
            .create_seat(
                CommandId::new(),
                project,
                seat,
                "Worker".into(),
                "implementer".into(),
            )
            .await?;
        Ok(Self {
            _directory: directory,
            runtime,
            project,
            seat,
        })
    }

    async fn daily(
        &self,
        start: Timestamp,
        local_time: jiff::civil::Time,
    ) -> TestResult<RoutineId> {
        let payload = self
            .runtime
            .author_routine_input(self.project, "Review the release".into())
            .await?;
        let id = RoutineId::new();
        self.runtime
            .create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: start,
                definition: RoutineDefinition {
                    id,
                    revision: RoutineRevision::FIRST,
                    scope: Scope::new(self.project, None, None)?,
                    target: self.seat,
                    work: PinnedRoutineWork {
                        outcome: "Release reviewed".into(),
                        done_condition: "Review recorded".into(),
                        payload,
                    },
                    recurrence: Recurrence::Daily {
                        at_local: local_time,
                        zone: ValidatedZone::parse("America/New_York")?,
                    },
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                },
            })
            .await?;
        Ok(id)
    }
}

fn time(value: &str) -> Timestamp {
    Timestamp::from_utc(value.parse().unwrap()).unwrap()
}

#[tokio::test]
async fn spring_gap_is_recorded_without_work_and_advances_to_next_day() -> TestResult<()> {
    let fixture = Fixture::new().await?;
    let routine = fixture
        .daily(time("2024-03-10T06:00:00Z"), jiff::civil::time(2, 30, 0, 0))
        .await?;
    assert!(
        fixture
            .runtime
            .prepare_scheduled_occurrence(fixture.project, routine, time("2024-03-10T06:59:00Z"))
            .await?
            .is_none()
    );
    let now = time("2024-03-10T07:31:00Z");
    let candidate = fixture
        .runtime
        .prepare_scheduled_occurrence(fixture.project, routine, now)
        .await?
        .unwrap();
    let skipped = fixture
        .runtime
        .admit_scheduled_occurrence(fixture.project, candidate)
        .await?;
    assert!(matches!(
        skipped.timing,
        OccurrenceTiming::Scheduled {
            resolution: OccurrenceResolution::SkippedGap { .. }
        }
    ));
    assert_eq!(
        skipped.disposition,
        OccurrenceDisposition::Skipped {
            reason: SkipReason::DstGap
        }
    );
    assert!(skipped.task.is_none() && skipped.wake.is_none());
    assert!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, now, 10)
            .await?
            .is_empty()
    );
    let saved = fixture
        .runtime
        .routine(fixture.project, routine)
        .await?
        .unwrap();
    assert_eq!(
        saved.definition.next_due.unwrap().resolved_at,
        Some(time("2024-03-11T06:30:00Z"))
    );
    assert!(
        fixture
            .runtime
            .prepare_scheduled_occurrence(fixture.project, routine, now)
            .await?
            .is_none()
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}

#[tokio::test]
async fn autumn_fold_admits_earlier_instant_and_does_not_repeat_at_later_instant() -> TestResult<()>
{
    let fixture = Fixture::new().await?;
    let routine = fixture
        .daily(time("2024-11-03T04:00:00Z"), jiff::civil::time(1, 30, 0, 0))
        .await?;
    let earlier = time("2024-11-03T05:30:00Z");
    let candidate = fixture
        .runtime
        .prepare_scheduled_occurrence(fixture.project, routine, earlier)
        .await?
        .unwrap();
    let admitted = fixture
        .runtime
        .admit_scheduled_occurrence(fixture.project, candidate)
        .await?;
    assert!(
        matches!(admitted.timing, OccurrenceTiming::Scheduled { resolution: OccurrenceResolution::Resolved { scheduled_for, .. } } if scheduled_for == earlier)
    );
    assert_eq!(admitted.disposition, OccurrenceDisposition::Pending);
    assert!(admitted.task.is_some());
    let wake = admitted.wake.unwrap();
    let later = time("2024-11-03T06:30:00Z");
    assert!(
        fixture
            .runtime
            .prepare_scheduled_occurrence(fixture.project, routine, later)
            .await?
            .is_none()
    );
    let wakes = fixture
        .runtime
        .pending_wakes_due(fixture.project, later, 10)
        .await?;
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes.first().map(|item| item.id), Some(wake));
    let saved = fixture
        .runtime
        .routine(fixture.project, routine)
        .await?
        .unwrap();
    assert_eq!(
        saved.definition.next_due.unwrap().resolved_at,
        Some(time("2024-11-04T06:30:00Z"))
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await?;
    Ok(())
}
