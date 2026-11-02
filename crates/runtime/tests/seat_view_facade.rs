use futures_util::stream;
use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, CommandId, ContentBlock, ContentHash,
    ControlHolderId, DeliveryGuardState, DeliveryPolicy, EventCursor, Generation,
    HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason, HeldDeliveryRetirementReason,
    HeldDeliverySource, Message, MessageId, ProjectId, ProjectRelativePath, QueueItemId,
    QuiescenceState, Role, RunContext, RunId, Scope, SeatControlOutcome, SeatId, SourceRevision,
    TaskId, Timestamp, ViewAvailability,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    HeldDeliveryInput, ProviderRegistration, RetireHeldDeliveryInput, Runtime, RuntimeCommand,
    ShutdownMode, SubmitHeldDeliveryInput,
};
use hull_store::Store;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct CountingProvider(Arc<AtomicUsize>);

struct GatedProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl Provider for CountingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("accepted held input".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for GatedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            Ok(Box::pin(stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            })) as ProviderStream)
        })
    }
}

fn test_route() -> Route {
    Route::new(
        RouteId::from("held-submit-route"),
        ProviderId::from("held-submit-provider"),
        "https://example.invalid",
        "fixture-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([Capability::Streaming]),
            available: CapabilityAvailability::from_iter([Capability::Streaming]),
        },
    )
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises coherent transcript paging, reopen, and no-wake behavior through the public Runtime and SQLite Store."
)]
async fn runtime_transcript_page_freezes_high_water_and_reopens_without_waking() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;
    let task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Transcript page facade",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let operation = store.begin_project_operation(project).unwrap();
    let fence = store
        .acquire_owner(
            seat,
            "runtime-transcript-page-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
            &operation.as_ref(),
        )
        .unwrap()
        .fence;
    let run = RunId::new();
    let attempt = AttemptId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"runtime transcript instructions"),
    );
    store
        .begin_run(
            CommandId::new(),
            RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                vec![source_revision.clone()],
            ),
            &operation.as_ref(),
        )
        .unwrap();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision,
                credential_ref: None,
            },
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    operation.bind_generation(run, attempt).unwrap();
    let artifact = |sequence| {
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("transcript message {sequence}"),
            }],
        );
        let bytes = serde_json::to_vec(&message).unwrap();
        let path = ProjectRelativePath::new(format!("transcript/{sequence}.json")).unwrap();
        let full_path = directory.path().join("artifacts").join(path.as_str());
        std::fs::create_dir_all(full_path.parent().unwrap()).unwrap();
        std::fs::write(&full_path, &bytes).unwrap();
        ArtifactRef {
            path,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".into()),
        }
    };
    for sequence in 0..2 {
        store
            .commit_transcript(
                CommandId::new(),
                run,
                artifact(sequence),
                sequence,
                fence,
                &operation.as_ref(),
            )
            .unwrap();
    }
    let events_before_read = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();

    let first = runtime
        .transcript_page(project, run, None, 1, 4096)
        .await
        .unwrap();
    assert_eq!(first.high_water_sequence, Some(1));
    assert_eq!(
        first
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![0]
    );
    let continuation = first
        .next_cursor
        .expect("second committed record has a next page");
    let content_first = runtime
        .transcript_content_page(project, run, None, 1, 4096)
        .await
        .unwrap();
    assert_eq!(content_first.blocks.len(), 1);
    assert_eq!(content_first.blocks[0].sequence, 0);
    assert!(matches!(
        content_first.blocks[0].message.content(),
        [ContentBlock::Text { text }] if text == "transcript message 0"
    ));
    store
        .commit_transcript(
            CommandId::new(),
            run,
            artifact(2),
            2,
            fence,
            &operation.as_ref(),
        )
        .unwrap();

    let second = runtime
        .transcript_page(project, run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(second.snapshot_cursor, first.snapshot_cursor);
    assert_eq!(second.high_water_sequence, Some(1));
    assert_eq!(
        second
            .records
            .iter()
            .map(|record| record.sequence)
            .collect::<Vec<_>>(),
        vec![1]
    );
    assert!(second.next_cursor.is_none());
    let content_second = runtime
        .transcript_content_page(project, run, content_first.next_cursor, 1, 4096)
        .await
        .unwrap();
    assert_eq!(content_second.high_water_sequence, Some(1));
    assert_eq!(content_second.blocks[0].sequence, 1);
    assert!(content_second.next_cursor.is_none());
    let events_after_read = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events_after_read.events.len(),
        events_before_read.events.len() + 1
    );
    assert!(matches!(
        runtime
            .transcript_page(ProjectId::new(), run, None, 1, 4096)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ProjectNotFound
        ))
    ));
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .transition_run(
            CommandId::new(),
            run,
            hull_core::RunState::Completed,
            fence,
            &operation.as_ref(),
        )
        .unwrap();
    store
        .release_owner(fence, "runtime-transcript-page-test", &operation.as_ref())
        .unwrap();
    operation.complete_generation(&store).unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store);

    let reopened = make_runtime(&directory, &database);
    let after_reopen = reopened
        .transcript_page(project, run, Some(continuation), 1, 4096)
        .await
        .unwrap();
    assert_eq!(after_reopen, second);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
            root: Some(std::env::temp_dir()),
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
    let operation = store.begin_project_operation(project).unwrap();
    store
        .acquire_owner(
            seat,
            "short-lived-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1)),
            &operation.as_ref(),
        )
        .unwrap();
    operation.complete_without_generation(&store).unwrap();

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
    assert_eq!(
        runtime
            .held_delivery_page(project, seat, None, 1)
            .await
            .unwrap()
            .records,
        Vec::new()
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
    assert_eq!(
        reopened
            .held_delivery_page(project, seat, None, 1)
            .await
            .unwrap()
            .records,
        Vec::new()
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

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This exercises held-submit admission, explicit handback, replay and provider dispatch end to end."
)]
async fn runtime_held_submit_requires_handback_and_replays_without_redispatch() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let artifact_root = directory.path().join("artifacts");
    let artifact_path = artifact_root.join("held/input.json");
    std::fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    let held_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "explicitly selected after handback".into(),
        }],
    );
    let artifact_bytes = serde_json::to_vec(&held_message).unwrap();
    std::fs::write(&artifact_path, &artifact_bytes).unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("held/input.json").unwrap(),
        content_hash: ContentHash::sha256(&artifact_bytes),
        media_type: Some("application/json".into()),
    };
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let delivery = HeldDeliveryId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let store = Store::open(&database).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        &artifact_root,
        vec![test_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("held-submit-provider"),
            name: "held-submit-fixture".into(),
            adapter: Arc::new(CountingProvider(calls.clone())),
        }],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "held delivery".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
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
    runtime
        .record_held_delivery(
            CommandId::new(),
            HeldDeliveryInput {
                id: delivery,
                project,
                seat,
                expected_generation: None,
                source: HeldDeliverySource {
                    actor: Actor::User,
                    command: CommandId::new(),
                },
                payload: artifact,
                reason: HeldDeliveryReason::DeliveryPaused,
                expected_control_revision: 1,
            },
        )
        .await
        .unwrap();

    let request = CommandId::new();
    let holder = ControlHolderId::new();
    runtime
        .request_seat_control(request, project, seat, None, 1, Actor::User, holder)
        .await
        .unwrap();
    let acquired = runtime
        .acquire_seat_control(
            CommandId::new(),
            request,
            project,
            seat,
            None,
            2,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(acquired.status.outcome, SeatControlOutcome::Acquired);
    let lease = acquired
        .lease
        .expect("successful acquisition returns a lease");
    let submit_command = CommandId::new();
    let submit = SubmitHeldDeliveryInput {
        command_id: submit_command,
        delivery,
        seat,
        expected_delivery_revision: 1,
        expected_generation: None,
        expected_control_revision: acquired.status.control_revision,
        actor: Actor::User,
        run: RunId::new(),
        attempt: AttemptId::new(),
        task,
        scope: Scope::new(project, None, None).unwrap(),
        route: RouteId::from("held-submit-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/held-submit.toml").unwrap(),
            ContentHash::sha256(b"held-submit route fixture"),
        ),
        max_output_tokens: Some(32),
    };
    assert!(matches!(
        runtime.submit_held_delivery(submit.clone()).await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ControlBlocked
        ))
    ));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "controlled submit never dispatches"
    );
    assert!(matches!(
        runtime
            .transcript_page(project, submit.run, None, 1, 4096)
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::RunNotFound
        ))
    ));
    assert!(matches!(
        store
            .held_delivery(project, seat, delivery)
            .unwrap()
            .disposition,
        HeldDeliveryDisposition::Held
    ));

    let handback = runtime
        .handback_seat_control(CommandId::new(), &lease, Actor::User)
        .await
        .unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "handback does not auto-flush held input"
    );
    let submit = SubmitHeldDeliveryInput {
        expected_control_revision: handback.control_revision,
        ..submit
    };
    let receipt = runtime.submit_held_delivery(submit.clone()).await.unwrap();
    assert_eq!(receipt.command_id, submit_command);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        store.held_delivery(project, seat, delivery).unwrap().disposition,
        HeldDeliveryDisposition::Submitted { new_command, .. } if new_command == submit_command
    ));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events.events.iter().filter(|event| matches!(
            event.event,
            hull_core::DomainEvent::HeldDeliverySubmitted { delivery: event_delivery, command, .. }
                if event_delivery == delivery && command == submit_command
        )).count(),
        1,
        "Generate and Submitted are recorded once in one durable admission"
    );
    std::fs::remove_file(&artifact_path).unwrap();
    assert!(matches!(
        runtime
            .submit_held_delivery(SubmitHeldDeliveryInput {
                max_output_tokens: Some(33),
                ..submit.clone()
            })
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    assert_eq!(
        runtime.submit_held_delivery(submit.clone()).await.unwrap(),
        receipt
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "exact replay does not redispatch"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store);

    let reopened_store = Store::open(&database).unwrap();
    let reopened_runtime = Runtime::new(
        reopened_store.clone(),
        &artifact_root,
        vec![test_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("held-submit-provider"),
            name: "held-submit-fixture".into(),
            adapter: Arc::new(CountingProvider(calls.clone())),
        }],
    )
    .unwrap();
    assert_eq!(
        reopened_runtime.submit_held_delivery(submit).await.unwrap(),
        receipt
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "reopen replay does not redispatch"
    );
    assert!(matches!(
        reopened_store.held_delivery(project, seat, delivery).unwrap().disposition,
        HeldDeliveryDisposition::Submitted { new_command, .. } if new_command == submit_command
    ));
    reopened_runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}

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
    let blocked = runtime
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

#[tokio::test]
async fn runtime_takeover_records_and_replays_blocked_for_non_generation_store_permit() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    create_project_and_seat(&runtime, project, seat).await;

    let holder = ControlHolderId::new();
    let request = CommandId::new();
    runtime
        .request_seat_control(request, project, seat, None, 0, Actor::User, holder)
        .await
        .unwrap();

    // This permit is deliberately outside Runtime's active Generate map, like routine and other
    // non-generation Store operations that still make a quiescent takeover unsafe.
    let permit = store.begin_project_operation(project).unwrap();
    let command = CommandId::new();
    let blocked = runtime
        .acquire_seat_control(
            command,
            request,
            project,
            seat,
            None,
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
    assert!(blocked.lease.is_none());
    let blocked_view = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        blocked_view.seats[0].delivery.execution,
        hull_core::ExecutionState::Unknown
    );
    assert_eq!(
        blocked_view.seats[0].delivery.quiescence,
        QuiescenceState::Blocked
    );
    assert_eq!(
        blocked_view.seats[0].delivery.reason,
        Some(hull_core::SeatControlReason::ExecutionInFlight)
    );

    // The blocked receipt remains authoritative after the permit drains. Retrying the same
    // command cannot turn the earlier conservative result into a lease.
    drop(permit);
    let replay = runtime
        .acquire_seat_control(
            command,
            request,
            project,
            seat,
            None,
            1,
            Actor::User,
            holder,
        )
        .await
        .unwrap();
    assert_eq!(replay.status, blocked.status);
    assert!(replay.lease.is_none());

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
