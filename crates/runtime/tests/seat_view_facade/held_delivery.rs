use super::*;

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
