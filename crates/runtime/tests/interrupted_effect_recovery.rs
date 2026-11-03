use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentBlock, ContentHash, EffectId,
    ProjectId, ProjectRelativePath, QueueItemId, RunContext, RunId, RunState, Scope, SeatId,
    SourceRevision, TaskId, Timestamp, ToolCallId, ToolOutcome,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use rusqlite::{Connection, params};

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "The crash boundary, recovery, late receipt, and next-work assertions form one lifecycle regression."
)]
async fn startup_interrupts_a_turn_with_a_leftover_parallel_tool_effect() {
    let directory = tempfile::tempdir().unwrap();
    let database_path = directory.path().join("store.sqlite");
    let store = Store::open(&database_path).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();

    store
        .create_project(CommandId::new(), project, "Interrupted tool recovery")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Recovery seat", "worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Recover interrupted tool turn",
            QueueItemId::new(),
            seat,
        )
        .unwrap();

    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"recovery fixture"),
    );
    let operation = store.begin_project_operation(project).unwrap();
    let operation_ref = operation.as_ref();
    let fence = store
        .acquire_owner(
            seat,
            "hull-runtime:interrupted-effect-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            &operation_ref,
        )
        .unwrap()
        .fence;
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
            &operation_ref,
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
            &operation_ref,
        )
        .unwrap();
    store
        .mark_provider_dispatch_possible(CommandId::new(), run, attempt, fence, &operation_ref)
        .unwrap();

    let mut effects = Vec::new();
    for index in 0..3 {
        let effect = EffectId::new();
        let call = ToolCallId::new();
        let name = match index {
            0 => "project.create_mission",
            1 => "project.create_slice",
            _ => "project.create_own_routine",
        };
        store
            .record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                effect,
                call,
                name,
                ContentHash::sha256(index.to_string().as_bytes()),
                fence,
                &operation_ref,
            )
            .unwrap();
        store
            .mark_effect_dispatched(CommandId::new(), effect, fence, &operation_ref)
            .unwrap();
        if index < 2 {
            store
                .settle_effect(
                    CommandId::new(),
                    effect,
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text {
                            text: format!("tool {index} completed"),
                        }],
                    },
                    fence,
                )
                .unwrap();
        }
        effects.push(effect);
    }
    let leftover_effect = effects[2];
    drop(operation);

    // The process exited after dispatch admission, before the third tool result was committed.
    let database = Connection::open(&database_path).unwrap();
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    let updated = database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            params![expired_at, seat.to_string()],
        )
        .unwrap();
    assert_eq!(updated, 1);
    drop(database);

    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime.reconcile_startup(project, 128).await.unwrap();

    let snapshot = runtime.startup_snapshot(project, 128).await.unwrap();
    assert!(
        snapshot
            .runs
            .iter()
            .any(|record| { record.context.run == run && record.state == RunState::Interrupted })
    );
    assert!(snapshot.attempts.iter().any(|record| {
        record.run == run && record.attempt == attempt && record.state == AttemptState::Interrupted
    }));
    assert_eq!(snapshot.unsettled_effects, Vec::new());

    let events = runtime
        .events_after(project, hull_core::EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectSettled {
            effect,
            outcome: ToolOutcome::Unknown { .. },
        } if effect == leftover_effect
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::EffectDispatchAdmitted { .. }
            ))
            .count(),
        3,
        "startup does not admit any effect for redispatch"
    );

    // Recovery is a terminal unknown, not permission to discard a late receipt from the tool.
    store
        .settle_effect(
            CommandId::new(),
            leftover_effect,
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "late result".to_owned(),
                }],
            },
            fence,
        )
        .unwrap();
    let events_after_late_receipt = runtime
        .events_after(project, hull_core::EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events_after_late_receipt.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectSettled {
            effect,
            outcome: ToolOutcome::Success { .. },
        } if effect == leftover_effect
    )));

    // The interrupted effect does not prevent unrelated work for this seat.
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: TaskId::new(),
            title: "Next independent work".to_owned(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
