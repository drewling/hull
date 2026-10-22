use hull_core::{
    Actor, ArtifactRef, CommandId, ContentHash, DeliveryGuardState, DeliveryPolicy, EventCursor,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRetirementReason,
    HeldDeliverySource, ProjectId, ProjectRelativePath, QuiescenceState, SeatId, ViewAvailability,
};
use hull_runtime::{
    HeldDeliveryInput, RetireHeldDeliveryInput, Runtime, RuntimeCommand, ShutdownMode,
};
use hull_store::Store;
use tempfile::TempDir;

fn make_runtime(directory: &TempDir, database: &std::path::Path) -> Runtime {
    Runtime::new(
        Store::open(database).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap()
}

async fn create_project_and_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Seat view acceptance".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
}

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
        ViewAvailability::Unknown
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
        DeliveryGuardState::Unknown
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
    assert_eq!(reopened_view.seats, paused.seats);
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
    reason = "This exercises held-delivery metadata, paging, actor audit, and receipt replay across reopen."
)]
async fn runtime_held_delivery_facade_preserves_page_and_real_retirement_actor() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let actor_seat = SeatId::new();
    let record_command = CommandId::new();
    let source_command = CommandId::new();
    let retire_command = CommandId::new();
    let delivery = HeldDeliveryId::new();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("held/input.json").unwrap(),
        content_hash: ContentHash::sha256(b"held input"),
        media_type: Some("application/json".into()),
    };

    let runtime = make_runtime(&directory, &database);
    create_project_and_seat(&runtime, project, seat).await;
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            0,
            DeliveryPolicy::Paused,
        )
        .await
        .unwrap();
    let record_receipt = runtime
        .record_held_delivery(
            record_command,
            HeldDeliveryInput {
                id: delivery,
                project,
                seat,
                expected_generation: None,
                source: HeldDeliverySource {
                    actor: Actor::System,
                    command: source_command,
                },
                payload: artifact,
                reason: HeldDeliveryReason::DeliveryPaused,
                expected_control_revision: 1,
            },
        )
        .await
        .unwrap();

    let first_page = runtime
        .held_delivery_page(project, seat, None, 1)
        .await
        .unwrap();
    assert_eq!(first_page.records.len(), 1);
    assert_eq!(first_page.records[0].id, delivery);
    assert_eq!(
        first_page.records[0].disposition,
        HeldDeliveryDisposition::Held
    );
    assert!(first_page.next_cursor.is_none());

    let retire_receipt = runtime
        .retire_held_delivery(RetireHeldDeliveryInput {
            command_id: retire_command,
            project,
            seat,
            delivery,
            expected_revision: 1,
            actor: Actor::Seat(actor_seat),
            reason: HeldDeliveryRetirementReason::Superseded,
        })
        .await
        .unwrap();
    assert!(
        runtime
            .held_delivery_page(project, seat, None, 1)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let retirement = events
        .events
        .iter()
        .find(|event| event.correlation == retire_command)
        .unwrap();
    assert_eq!(retirement.actor, Actor::Seat(actor_seat));
    assert_eq!(
        events.events.len(),
        5,
        "retirement must not auto-submit or wake work"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = make_runtime(&directory, &database);
    assert!(
        reopened
            .held_delivery_page(project, seat, None, 1)
            .await
            .unwrap()
            .records
            .is_empty()
    );
    assert_eq!(
        reopened
            .record_held_delivery(
                record_command,
                HeldDeliveryInput {
                    id: delivery,
                    project,
                    seat,
                    expected_generation: None,
                    source: HeldDeliverySource {
                        actor: Actor::System,
                        command: source_command,
                    },
                    payload: ArtifactRef {
                        path: ProjectRelativePath::new("held/input.json").unwrap(),
                        content_hash: ContentHash::sha256(b"held input"),
                        media_type: Some("application/json".into()),
                    },
                    reason: HeldDeliveryReason::DeliveryPaused,
                    expected_control_revision: 1,
                },
            )
            .await
            .unwrap(),
        record_receipt
    );
    assert_eq!(
        reopened
            .retire_held_delivery(RetireHeldDeliveryInput {
                command_id: retire_command,
                project,
                seat,
                delivery,
                expected_revision: 1,
                actor: Actor::Seat(actor_seat),
                reason: HeldDeliveryRetirementReason::Superseded,
            },)
            .await
            .unwrap(),
        retire_receipt
    );
    assert!(matches!(
        reopened
            .retire_held_delivery(RetireHeldDeliveryInput {
                command_id: retire_command,
                project,
                seat,
                delivery,
                expected_revision: 1,
                actor: Actor::User,
                reason: HeldDeliveryRetirementReason::Superseded,
            },)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
