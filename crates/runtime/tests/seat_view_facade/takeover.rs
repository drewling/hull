use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This proves the public takeover protocol waits for a real provider run to drain."
)]
async fn runtime_takeover_does_not_issue_lease_until_active_generate_drains() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let route = test_route();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("held-submit-provider"),
            name: "gated-provider".into(),
            adapter: Arc::new(GatedProvider {
                started: started.clone(),
                release: release.clone(),
            }),
        }],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "active takeover blocker".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
                    attempt: AttemptId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    owner: seat,
                    route: RouteId::from("held-submit-route"),
                    route_source: SourceRevision::new(
                        ProjectRelativePath::new("routes/active-takeover.toml").unwrap(),
                        ContentHash::sha256(b"active takeover route"),
                    ),
                    messages: Vec::new(),
                    effort: None,
                    max_output_tokens: Some(8),
                })
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), started.notified())
        .await
        .expect("provider has started and is held open");

    let holder = ControlHolderId::new();
    let request = CommandId::new();
    let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
    let ViewAvailability::Available(Some(active_generation)) = snapshot.seats[0].generation else {
        panic!("active run should have a generation token");
    };
    runtime
        .request_seat_control(
            request,
            project,
            seat,
            Some(active_generation),
            0,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    let blocked = runtime
        .acquire_seat_control(
            CommandId::new(),
            request,
            project,
            seat,
            Some(active_generation),
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(blocked.status.outcome, SeatControlOutcome::Blocked);
    assert_eq!(
        blocked.status.reason,
        Some(hull_core::SeatControlReason::ExecutionInFlight)
    );
    assert!(
        blocked.lease.is_none(),
        "live provider execution cannot yield a lease"
    );
    let during_block = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        during_block.seats[0].delivery.execution,
        hull_core::ExecutionState::Active,
        "the local active registry is positive evidence of this process's execution"
    );
    assert_eq!(
        during_block.seats[0].delivery.quiescence,
        QuiescenceState::Pending,
        "the active run remains non-quiescent while takeover is denied"
    );

    release.notify_one();
    generation.await.unwrap().unwrap();

    let next_request = CommandId::new();
    runtime
        .request_seat_control(
            next_request,
            project,
            seat,
            None,
            blocked.status.control_revision,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    let pending = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let request_id = pending
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.event {
            hull_core::DomainEvent::SeatControlChanged {
                request,
                outcome: SeatControlOutcome::Pending,
                ..
            } if *request == next_request => Some(*request),
            _ => None,
        })
        .unwrap();
    let acquired = runtime
        .acquire_seat_control(
            CommandId::new(),
            request_id,
            project,
            seat,
            None,
            blocked.status.control_revision + 1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(acquired.status.outcome, SeatControlOutcome::Acquired);
    assert!(acquired.lease.is_some());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
