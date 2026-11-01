use super::*;
use hull_core::{MissionId, SliceId, UsageCoverage};
use hull_store::{CreateMissionInput, CreateSliceInput, CreateWorkInput};

fn scoped_attempt(
    store: &Store,
    scope: Scope,
    seat: SeatId,
    fence: OwnerFence,
) -> (RunId, AttemptId, hull_store::ProjectOperationPermit) {
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope,
            title: "Usage".into(),
            outcome: "Done".into(),
            done_condition: "Verified".into(),
            first_obligation: QueueItemId::new(),
            owner: seat,
            source_revision: None,
        })
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"test"),
    );
    let run = RunId::new();
    let operation = store.begin_project_operation(scope.project()).unwrap();
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(run, task, scope, fence, vec![source.clone()]),
            &operation.as_ref(),
        )
        .unwrap();
    let attempt = AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "anthropic".into(),
                route: "fixture".into(),
                model: "fixture-model".into(),
                source_revision: source,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    (run, attempt, operation)
}

#[allow(clippy::too_many_arguments)]
fn report(
    store: &Store,
    scope: Scope,
    seat: SeatId,
    fence: OwnerFence,
    run: RunId,
    attempt: AttemptId,
    operation: &hull_store::ProjectOperationPermit,
    currency: &str,
    micros: u64,
) {
    let record = UsageRecord {
        report_key: "provider-attempt".into(),
        run,
        attempt,
        scope,
        seat,
        route: UsageRoute {
            provider: "anthropic".into(),
            model: "fixture-model".into(),
            price_catalog_revision: Some("catalog".into()),
        },
        tokens: None,
        cost: Some(CostAmount {
            micros,
            currency: CurrencyCode::new(currency).unwrap(),
        }),
        status: UsageStatus::ProviderReported,
        terminal_reason: TerminalReason::Completed,
    };
    store
        .record_usage(CommandId::new(), record.clone(), fence, &operation.as_ref())
        .unwrap();
    store
        .record_usage(CommandId::new(), record, fence, &operation.as_ref())
        .unwrap();
}

#[test]
fn mission_usage_includes_slices_once_and_reports_missing_attempts() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    super::create_roster(&store, project, &[seat]);
    let fence = super::super::test_acquire_owner(
        &store,
        project,
        seat,
        "mission-usage",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
    )
    .unwrap()
    .fence;
    let mission = MissionId::new();
    let other = MissionId::new();
    for id in [mission, other] {
        store
            .create_mission(CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission: id,
                name: "Mission".into(),
            })
            .unwrap();
    }
    let slice = SliceId::new();
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(mission), None).unwrap(),
            slice,
            name: "Slice".into(),
        })
        .unwrap();
    let empty = store.mission_usage(project, mission).unwrap();
    assert_eq!(empty.cost_coverage, UsageCoverage::Unknown);
    assert_eq!(empty.costs, Vec::<CostAmount>::new());
    let mut operations = Vec::new();
    for (scope, currency, amount) in [
        (
            Scope::new(project, Some(mission), None).unwrap(),
            "USD",
            100,
        ),
        (
            Scope::new(project, Some(mission), Some(slice)).unwrap(),
            "EUR",
            70,
        ),
        (
            Scope::new(project, Some(mission), Some(slice)).unwrap(),
            "USD",
            25,
        ),
        (Scope::new(project, Some(other), None).unwrap(), "USD", 999),
        (Scope::new(project, None, None).unwrap(), "USD", 999),
    ] {
        let (run, attempt, operation) = scoped_attempt(&store, scope, seat, fence);
        report(
            &store, scope, seat, fence, run, attempt, &operation, currency, amount,
        );
        operations.push(operation);
    }
    let complete = store.mission_usage(project, mission).unwrap();
    assert_eq!(complete.cost_coverage, UsageCoverage::Complete);
    assert_eq!(
        complete.costs,
        vec![
            CostAmount {
                currency: CurrencyCode::new("EUR").unwrap(),
                micros: 70
            },
            CostAmount {
                currency: CurrencyCode::new("USD").unwrap(),
                micros: 125
            }
        ]
    );
    let (_, _, missing) = scoped_attempt(
        &store,
        Scope::new(project, Some(mission), Some(slice)).unwrap(),
        seat,
        fence,
    );
    operations.push(missing);
    let partial = store.mission_usage(project, mission).unwrap();
    assert_eq!(partial.cost_coverage, UsageCoverage::Partial);
    assert_eq!(partial.costs, complete.costs);
    assert!(matches!(
        store.mission_usage(ProjectId::new(), mission),
        Err(StoreError::MissionNotFound)
    ));
    drop(operations);
}
