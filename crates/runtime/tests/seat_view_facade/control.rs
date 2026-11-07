use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises public Runtime control replay and reopen against SQLite end to end."
)]
async fn runtime_seat_view_and_control_facade_reopen_and_replay_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let policy_command = CommandId::new();

    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;

    let before = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(before.availability, ViewAvailability::Available(()));
    assert_eq!(before.seats.len(), 1);
    assert_eq!(before.cursor, EventCursor::new(2));
    assert_eq!(before.seats[0].seat, seat);
    assert_eq!(
        before.seats[0].delivery.effective_guard,
        DeliveryGuardState::Unknown
    );
    assert_eq!(
        before.seats[0].delivery.quiescence,
        QuiescenceState::Unknown
    );
    assert_eq!(
        before.seats[0].delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );
    assert!(matches!(
        runtime.seat_view_snapshot(project, 0).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::LimitExceeded
        ))
    ));
    assert!(matches!(
        runtime.seat_view_snapshot(ProjectId::new(), 10).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));

    let policy_receipt = runtime
        .set_seat_delivery_policy(
            policy_command,
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .await
        .unwrap();
    let paused = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        paused.seats[0].delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Paused)
    );
    assert_eq!(
        paused.seats[0].delivery.control_revision,
        ViewAvailability::Available(1)
    );
    assert_eq!(
        paused.seats[0].delivery.effective_guard,
        DeliveryGuardState::Protected,
        "successful policy commit is observed by this Runtime instance"
    );
    assert_eq!(
        paused.seats[0].delivery.quiescence,
        QuiescenceState::Unknown
    );
    assert_eq!(paused.cursor, EventCursor::new(3));

    assert!(matches!(
        runtime
            .set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Automatic,
            )
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::RevisionConflict
        ))
    ));
    assert_eq!(
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .cursor,
        paused.cursor
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = make_runtime(&directory, &database);
    let reopened_view = reopened.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(reopened_view.project, paused.project);
    assert_eq!(reopened_view.cursor, paused.cursor);
    assert_eq!(reopened_view.seats[0].seat, paused.seats[0].seat);
    assert_eq!(
        reopened_view.seats[0].delivery.desired_policy,
        paused.seats[0].delivery.desired_policy
    );
    assert_eq!(
        reopened_view.seats[0].delivery.control_revision,
        paused.seats[0].delivery.control_revision
    );
    assert_eq!(
        reopened_view.seats[0].delivery.effective_guard,
        DeliveryGuardState::Unknown
    );
    assert_eq!(
        reopened
            .set_seat_delivery_policy(
                policy_command,
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Paused,
            )
            .await
            .unwrap(),
        policy_receipt
    );
    assert!(matches!(
        reopened
            .set_seat_delivery_policy(
                policy_command,
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Automatic,
            )
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises the public takeover capability across replay and SQLite reopen."
)]
async fn runtime_control_lease_replays_and_is_invalidated_by_restart() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let holder = ControlHolderId::new();
    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;

    let request_command = CommandId::new();
    let request_receipt = runtime
        .request_seat_control(request_command, project, seat, None, 0, Actor::User, holder)
        .await
        .unwrap();
    let pending = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        pending.seats[0].delivery.effective_guard,
        DeliveryGuardState::Protected
    );
    assert_eq!(
        pending.seats[0].delivery.quiescence,
        QuiescenceState::Pending
    );

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let request_id = events
        .events
        .iter()
        .find_map(|event| match &event.event {
            hull_core::DomainEvent::SeatControlChanged {
                request,
                outcome: SeatControlOutcome::Pending,
                ..
            } => Some(*request),
            _ => None,
        })
        .expect("request event records its stable request id");
    let acquire_command = CommandId::new();
    let acquired = runtime
        .acquire_seat_control(
            acquire_command,
            request_id,
            project,
            seat,
            None,
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(acquired.status.outcome, SeatControlOutcome::Acquired);
    let lease = acquired
        .lease
        .expect("successful acquire returns a private lease");
    assert_eq!(
        runtime.seat_view_snapshot(project, 10).await.unwrap().seats[0]
            .delivery
            .quiescence,
        QuiescenceState::Quiescent
    );

    let replay = runtime
        .acquire_seat_control(
            acquire_command,
            request_id,
            project,
            seat,
            None,
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(replay.status.receipt, acquired.status.receipt);
    let replayed_lease = replay
        .lease
        .expect("same Runtime replays the same capability");

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = make_runtime(&directory, &database);
    let restarted = reopened.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        restarted.seats[0].delivery.effective_guard,
        DeliveryGuardState::Unknown,
        "a new Runtime epoch has not yet revalidated effective control"
    );
    assert!(matches!(
        reopened
            .handback_seat_control(CommandId::new(), &lease, Actor::User)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::StaleFence
        ))
    ));

    assert_eq!(
        reopened
            .request_seat_control(request_command, project, seat, None, 0, Actor::User, holder,)
            .await
            .unwrap(),
        request_receipt,
        "request replay is stable across a Runtime epoch change"
    );

    let next_revision = acquired.status.control_revision;
    reopened
        .request_seat_control(
            CommandId::new(),
            project,
            seat,
            None,
            next_revision,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    let new_request = reopened
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let next_request_id = new_request
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.event {
            hull_core::DomainEvent::SeatControlChanged {
                request,
                outcome: SeatControlOutcome::Pending,
                ..
            } => Some(*request),
            _ => None,
        })
        .expect("restart request is persisted");
    let reacquired = reopened
        .acquire_seat_control(
            CommandId::new(),
            next_request_id,
            project,
            seat,
            None,
            next_revision + 1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(reacquired.status.outcome, SeatControlOutcome::Acquired);
    assert!(reacquired.lease.is_some());
    assert!(matches!(
        reopened
            .handback_seat_control(CommandId::new(), &replayed_lease, Actor::User)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::StaleFence
        ))
    ));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn expired_occupant_lease_can_be_revoked_and_control_reacquired_without_restart() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let holder = ControlHolderId::new();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;
    store
        .acquire_owner(
            project,
            seat,
            "short-lived-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1)),
        )
        .unwrap();

    let request = CommandId::new();
    runtime
        .request_seat_control(
            request,
            project,
            seat,
            Some(Generation::new(1).unwrap()),
            0,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    let acquired = runtime
        .acquire_seat_control(
            CommandId::new(),
            request,
            project,
            seat,
            Some(Generation::new(1).unwrap()),
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(acquired.status.outcome, SeatControlOutcome::Acquired);
    let stale_lease = acquired.lease.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

    assert!(matches!(
        runtime
            .handback_seat_control(CommandId::new(), &stale_lease, Actor::User)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::StaleFence
        ))
    ));
    let renewed_request = CommandId::new();
    runtime
        .request_seat_control(
            renewed_request,
            project,
            seat,
            None,
            acquired.status.control_revision,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    let renewed = runtime
        .acquire_seat_control(
            CommandId::new(),
            renewed_request,
            project,
            seat,
            None,
            acquired.status.control_revision + 1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(renewed.status.outcome, SeatControlOutcome::Acquired);
    assert!(renewed.lease.is_some());
    assert!(matches!(
        runtime
            .handback_seat_control(CommandId::new(), &stale_lease, Actor::User)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::StaleFence
        ))
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
