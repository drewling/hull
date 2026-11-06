use hull_core::{
    AttemptId, CommandId, ContentHash, EffectId, EventCursor, Generation, HostRunContext,
    OwnerFence, ProjectId, ProjectRelativePath, QueueItemCloseReason, QueueItemId, RunContext,
    RunId, Scope, SeatId, SourceRevision, TaskId, Timestamp, ToolActivityCategory, ToolCallId,
    ToolCallNoDispatchOutcome,
};
use hull_store::{OwnerLease, RecordToolCallNotDispatchedInput, Store, StoreError};
use std::time::Duration;
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

#[test]
fn fixed_lead_host_run_is_project_free_and_separate_from_legacy_chat() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60));
    let owner = store
        .acquire_hull_lead_owner("host-run-test", expires_at)
        .unwrap();
    let renewed_expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(120));
    let owner = store
        .renew_hull_lead_owner(owner.fence, "host-run-test", renewed_expiry)
        .unwrap();
    assert_eq!(owner.fence.seat, SeatId::HULL_LEAD);
    assert_eq!(owner.expires_at, renewed_expiry);

    let unrelated_fence = OwnerFence::new(SeatId::new(), Generation::new(1).unwrap());
    assert!(matches!(
        store.begin_host_run(
            CommandId::new(),
            HostRunContext::new(RunId::new(), unrelated_fence, Vec::new()),
        ),
        Err(StoreError::WrongOwner)
    ));
    let stale_fence = OwnerFence::new(
        SeatId::HULL_LEAD,
        Generation::new(owner.fence.generation.get().checked_add(1).unwrap()).unwrap(),
    );
    assert!(matches!(
        store.begin_host_run(
            CommandId::new(),
            HostRunContext::new(RunId::new(), stale_fence, Vec::new()),
        ),
        Err(StoreError::StaleFence)
    ));

    let (legacy_turn, inserted) = store
        .begin_host_conversation_turn(CommandId::new(), "legacy host turn")
        .unwrap();
    assert!(inserted);
    let command_id = CommandId::new();
    let run = RunId::new();
    let context = HostRunContext::new(run, owner.fence, Vec::new());
    let receipt = store.begin_host_run(command_id, context.clone()).unwrap();
    assert_eq!(receipt.task, None);
    assert_eq!(
        store.begin_host_run(command_id, context.clone()).unwrap(),
        receipt
    );
    assert_eq!(store.load_host_run_context(run).unwrap(), context);

    let stored = serde_json::to_value(context).unwrap();
    assert_eq!(stored["task"], serde_json::Value::Null);
    assert_eq!(stored["scope"]["kind"], "host");
    assert!(stored["scope"].get("project").is_none());
    assert_eq!(
        store.host_conversation_history().unwrap(),
        vec![legacy_turn]
    );
}

fn create_project(store: &Store) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Transaction project")
        .expect("project should be created");
    project
}

fn acquire_owner(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    holder: &str,
    expires_at: Timestamp,
) -> OwnerLease {
    super::ensure_test_seat(store, project, seat).unwrap();
    store
        .acquire_owner(project, seat, holder, expires_at)
        .unwrap()
}

fn create_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, OwnerFence, RunContext) {
    let task = TaskId::new();
    super::ensure_test_seat(store, project, owner).unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Recovery task",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let lease = store
        .acquire_owner(
            project,
            owner,
            "recovery-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    let context = RunContext::new(
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        )],
    );
    (task, lease.fence, context)
}

#[test]
fn staged_write_install_is_recorded_once_across_store_reopen() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let target = project_root.join("checkpoint.md");
    std::fs::write(&target, b"old checkpoint").unwrap();
    let old_hash = ContentHash::sha256(b"old checkpoint");
    let new_bytes = b"new checkpoint";
    let new_hash = ContentHash::sha256(new_bytes);
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let command = CommandId::new();
    let path = ProjectRelativePath::new("checkpoint.md").unwrap();

    let receipt = store
        .prepare_staged_write(
            command,
            &project_root,
            project,
            run,
            path.clone(),
            Some(old_hash),
            new_bytes,
            fence,
        )
        .unwrap();
    assert_eq!(receipt.command_id, command);
    assert_eq!(receipt.new_hash, new_hash);
    let installed = store
        .install_staged_write(&project_root, command, fence)
        .unwrap();
    assert_eq!(installed.status, hull_core::FileWriteStatus::Installed);
    assert_eq!(installed.new_hash, new_hash);
    assert_eq!(installed.observed_hash, Some(new_hash.clone()));
    assert_eq!(std::fs::read(&target).unwrap(), new_bytes);

    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert!(events.events.iter().any(|envelope| matches!(
        &envelope.event,
        hull_core::DomainEvent::FileWriteSettled {
            command: event_command,
            new_hash: event_hash,
            status: hull_core::FileWriteStatus::Installed,
            observed_hash: Some(observed),
            ..
        } if *event_command == command && *event_hash == new_hash && *observed == new_hash
    )));
    drop(store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(
        reopened
            .startup_snapshot(project, 100)
            .unwrap()
            .staged_writes
            .len(),
        0
    );
    assert_eq!(
        reopened
            .events_after(project, EventCursor::ZERO, 100)
            .unwrap()
            .events
            .iter()
            .filter(|envelope| matches!(
                envelope.event,
                hull_core::DomainEvent::FileWriteSettled { command: id, .. } if id == command
            ))
            .count(),
        1
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction test verifies monotonic usage upgrades against revision and attempt authority."
)]
fn usage_reports_upgrade_monotonically_with_revision_and_attempt_authority() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let source_revision = context.sources[0].clone();
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = hull_core::AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision,
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();
    let estimated = hull_core::UsageRecord {
        report_key: "usage-1".to_owned(),
        run,
        attempt,
        scope: Scope::new(project, None, None).unwrap(),
        seat: owner,
        route: hull_core::UsageRoute {
            provider: "test-provider".to_owned(),
            model: "test-model".to_owned(),
            price_catalog_revision: Some("catalog-7".to_owned()),
        },
        tokens: Some(hull_core::TokenUsage {
            input: 10,
            output: 5,
            cache_read: Some(0),
            cache_write: Some(0),
            cache_write_details: None,
        }),
        cost: None,
        status: hull_core::UsageStatus::Estimated,
        terminal_reason: hull_core::TerminalReason::Completed,
    };
    let estimated_command = CommandId::new();
    let estimated_receipt = store
        .record_usage(estimated_command, estimated.clone(), fence)
        .unwrap();
    assert!(estimated_receipt.first_cursor.is_some());
    store
        .release_owner(project, fence, "recovery-test")
        .unwrap();
    let newer_lease = store
        .acquire_owner(
            project,
            owner,
            "recovery-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    assert!(newer_lease.fence.generation.get() > fence.generation.get());

    let mut reported = estimated.clone();
    reported.tokens = Some(hull_core::TokenUsage {
        input: 12,
        output: 6,
        cache_read: Some(1),
        cache_write: Some(0),
        cache_write_details: None,
    });
    reported.status = hull_core::UsageStatus::ProviderReported;
    let reported_receipt = store
        .record_usage(CommandId::new(), reported.clone(), fence)
        .unwrap();
    assert!(reported_receipt.first_cursor > estimated_receipt.first_cursor);

    assert_eq!(
        store
            .record_usage(estimated_command, estimated, fence)
            .unwrap(),
        estimated_receipt,
        "same command replays its original receipt after a later usage revision"
    );
    assert!(
        store
            .record_usage(CommandId::new(), reported.clone(), newer_lease.fence,)
            .unwrap()
            .first_cursor
            .is_none(),
        "the same seat's newer lease generation does not replace attempt identity"
    );
    let duplicate = store
        .record_usage(CommandId::new(), reported.clone(), fence)
        .unwrap();
    assert!(duplicate.first_cursor.is_none());
    assert!(matches!(
        store.record_usage(
            CommandId::new(),
            {
                let mut downgraded = reported.clone();
                downgraded.status = hull_core::UsageStatus::Estimated;
                downgraded
            },
            fence,
        ),
        Err(StoreError::UsageConflict)
    ));
    assert!(matches!(
        store.record_usage(
            CommandId::new(),
            {
                let mut invalid_unknown = reported.clone();
                invalid_unknown.status = hull_core::UsageStatus::Unknown;
                invalid_unknown
            },
            fence,
        ),
        Err(StoreError::UsageConflict)
    ));

    let mut unknown = reported.clone();
    unknown.report_key = "usage-unknown".to_owned();
    unknown.tokens = None;
    unknown.cost = None;
    unknown.status = hull_core::UsageStatus::Unknown;
    let unknown_receipt = store
        .record_usage(CommandId::new(), unknown.clone(), fence)
        .unwrap();
    assert!(unknown_receipt.first_cursor.is_some());
    assert!(
        store
            .record_usage(CommandId::new(), unknown.clone(), fence,)
            .unwrap()
            .first_cursor
            .is_none()
    );
    unknown.tokens = Some(hull_core::TokenUsage {
        input: 11,
        output: 4,
        cache_read: Some(0),
        cache_write: Some(0),
        cache_write_details: None,
    });
    unknown.status = hull_core::UsageStatus::Estimated;
    assert!(
        store
            .record_usage(CommandId::new(), unknown, fence)
            .unwrap()
            .first_cursor
            .is_some()
    );

    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let usage_events = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, revision }
                if usage.report_key == "usage-1" =>
            {
                Some((*revision, usage.status))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        usage_events,
        vec![
            (1, hull_core::UsageStatus::Estimated),
            (2, hull_core::UsageStatus::ProviderReported),
        ]
    );
    let unknown_revisions = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, revision }
                if usage.report_key == "usage-unknown" =>
            {
                Some(*revision)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(unknown_revisions, vec![1, 2]);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One reopen scenario verifies transcript artifact, event, and receipt replay as one durable commit."
)]
fn transcript_commit_persists_artifact_event_and_replays_after_reopen() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let transcript_bytes = b"durable assistant output";
    std::fs::write(project_root.join("transcript-0001.md"), transcript_bytes).unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (task, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Completed, fence)
        .unwrap();
    let source = store.snapshot(project).unwrap().tasks[0].queue_items[0].id;
    let successor_owner = SeatId::new();
    super::ensure_test_seat(&store, project, successor_owner).unwrap();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            successor_owner,
            fence,
        )
        .unwrap();
    let command = CommandId::new();
    let artifact = hull_core::ArtifactRef {
        path: ProjectRelativePath::new("transcript-0001.md").unwrap(),
        content_hash: ContentHash::sha256(transcript_bytes),
        media_type: Some("text/markdown".to_owned()),
    };

    let receipt = store
        .commit_transcript(command, run, artifact.clone(), 1, fence)
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    assert_eq!(
        store.transcripts_for_run(run).unwrap(),
        vec![hull_store::TranscriptRecord {
            run,
            sequence: 1,
            artifact: artifact.clone(),
            committed_at: None,
        }]
    );
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| matches!(
                &event.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    artifact: event_artifact,
                    sequence: 1,
                } if *event_run == run && event_artifact == &artifact
            ))
            .count(),
        1
    );
    let successor_fence = store
        .acquire_owner(
            project,
            successor_owner,
            "successor-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    assert!(matches!(
        store.commit_transcript(
            CommandId::new(),
            run,
            hull_core::ArtifactRef {
                path: ProjectRelativePath::new("late-2.md").unwrap(),
                content_hash: ContentHash::sha256(b"late transcript"),
                media_type: None,
            },
            2,
            successor_fence,
        ),
        Err(StoreError::WrongOwner)
    ));

    let replayed = store
        .commit_transcript(command, run, artifact.clone(), 1, fence)
        .unwrap();
    assert_eq!(replayed, receipt);
    assert!(matches!(
        store.commit_transcript(
            command,
            run,
            hull_core::ArtifactRef {
                path: ProjectRelativePath::new("different.md").unwrap(),
                content_hash: ContentHash::sha256(b"different"),
                media_type: None,
            },
            1,
            fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        store.commit_transcript(
            CommandId::new(),
            run,
            hull_core::ArtifactRef {
                path: ProjectRelativePath::new("different.md").unwrap(),
                content_hash: ContentHash::sha256(b"different"),
                media_type: None,
            },
            1,
            fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    drop(store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(reopened.transcripts_for_run(run).unwrap().len(), 1);
    assert_eq!(
        reopened
            .events_after(project, EventCursor::ZERO, 100)
            .unwrap()
            .events
            .iter()
            .filter(|event| matches!(event.event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run))
            .count(),
        1
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One recovery test verifies terminal-run history and unsettled effects survive reopening."
)]
fn recovery_snapshot_retains_attempt_history_and_unsettled_effects_after_terminal_run() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let source_revision = context.sources[0].clone();
    store.begin_run(CommandId::new(), context).unwrap();

    let route = |model: &str| hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: model.to_owned(),
        source_revision: source_revision.clone(),
        credential_ref: None,
    };
    let first_attempt = hull_core::AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            first_attempt,
            route("model-a"),
            fence,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            first_attempt,
            hull_core::AttemptState::Failed,
            fence,
        )
        .unwrap();

    let second_attempt = hull_core::AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            second_attempt,
            route("model-b"),
            fence,
        )
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            second_attempt,
            effect,
            hull_core::ToolCallId::new(),
            "write_file",
            ContentHash::sha256(b"arguments"),
            fence,
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, fence)
        .unwrap();

    let active = store.recovery_snapshot(project).unwrap();
    assert_eq!(active.runs.len(), 1);
    assert_eq!(active.attempts.len(), 2);
    assert_eq!(active.effects.len(), 1);
    assert_eq!(active.effects[0].state, hull_store::EffectState::Unknown);
    assert_eq!(active.effects[0].dispatch_fence, Some(fence));

    store
        .cancel_run_attempt(CommandId::new(), run, second_attempt, fence)
        .unwrap();
    let terminal = store.recovery_snapshot(project).unwrap();
    assert_eq!(terminal.runs.len(), 0);
    assert_eq!(terminal.effects.len(), 1);
    assert_eq!(terminal.effects[0].state, hull_store::EffectState::Unknown);

    let outcome = hull_core::ToolOutcome::Success {
        content: Vec::new(),
    };
    let settlement_command = CommandId::new();
    let settled = store
        .settle_effect(settlement_command, effect, outcome.clone(), fence)
        .unwrap();
    assert_eq!(
        store
            .settle_effect(settlement_command, effect, outcome, fence)
            .unwrap(),
        settled
    );
    assert_eq!(store.recovery_snapshot(project).unwrap().effects.len(), 0);
}

#[test]
fn cancelled_run_cannot_dispatch_an_admitted_effect() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: context.sources[0].clone(),
        credential_ref: None,
    };
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = hull_core::AttemptId::new();
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "send_message",
            ContentHash::sha256(b"args"),
            fence,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence)
        .unwrap();

    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, fence),
        Err(StoreError::InvalidTransition)
    ));
    let recovery = store.recovery_snapshot(project).unwrap();
    assert_eq!(recovery.runs.len(), 0);
    assert_eq!(recovery.effects.len(), 1);
    assert_eq!(recovery.effects[0].state, hull_store::EffectState::Intent);
}

#[test]
fn no_dispatch_activity_replays_once_and_prevents_later_effect_admission() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: hull_core::SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();

    let call = ToolCallId::new();
    let input = |command_id| RecordToolCallNotDispatchedInput {
        command_id,
        run,
        attempt,
        call,
        category: ToolActivityCategory::ProjectFile,
        outcome: ToolCallNoDispatchOutcome::Denied,
        fence,
    };
    let first = store
        .record_tool_call_not_dispatched(input(CommandId::new()))
        .unwrap();
    let replay = store
        .record_tool_call_not_dispatched(input(CommandId::new()))
        .unwrap();
    assert_eq!(first.first_cursor, replay.first_cursor);
    assert_eq!(first.last_cursor, replay.last_cursor);
    assert!(matches!(
        store.record_tool_call_not_dispatched(RecordToolCallNotDispatchedInput {
            outcome: ToolCallNoDispatchOutcome::Error,
            ..input(CommandId::new())
        },),
        Err(StoreError::ToolActivityConflict)
    ));

    assert!(matches!(
        store.record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            call,
            "project.write_file",
            ContentHash::sha256(b"arguments"),
            fence,
        ),
        Err(StoreError::InvalidTransition)
    ));

    drop(store);
    let store = open_store(&directory);
    let events = store.events_after(project, EventCursor::ZERO, 100).unwrap();
    let no_dispatch_events: Vec<_> = events
        .events
        .iter()
        .filter(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::ToolCallNotDispatched { call: event_call, .. }
                    if event_call == call
            )
        })
        .collect();
    assert_eq!(no_dispatch_events.len(), 1);
}

#[test]
fn cancelled_no_dispatch_can_be_recorded_after_run_cancellation_only_without_effect() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let attempt = AttemptId::new();
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: hull_core::SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        ),
        credential_ref: None,
    };
    store
        .start_attempt(CommandId::new(), run, attempt, route, fence)
        .unwrap();

    let cancelled_call = ToolCallId::new();
    let effect_call = ToolCallId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            EffectId::new(),
            effect_call,
            "project.write_file",
            ContentHash::sha256(b"effect call"),
            fence,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, fence)
        .unwrap();

    let cancelled_input = |call| RecordToolCallNotDispatchedInput {
        command_id: CommandId::new(),
        run,
        attempt,
        call,
        category: ToolActivityCategory::ProjectFile,
        outcome: ToolCallNoDispatchOutcome::Cancelled,
        fence,
    };
    store
        .record_tool_call_not_dispatched(cancelled_input(cancelled_call))
        .expect("a cancellation-only result without an effect should survive run cancellation");
    assert!(matches!(
        store.record_tool_call_not_dispatched(cancelled_input(effect_call)),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.record_tool_call_not_dispatched(RecordToolCallNotDispatchedInput {
            outcome: ToolCallNoDispatchOutcome::Denied,
            ..cancelled_input(ToolCallId::new())
        }),
        Err(StoreError::InvalidTransition)
    ));
}

fn assert_cancel_preconditions(
    store: &Store,
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
) {
    assert!(matches!(
        store.transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, fence,),
        Err(StoreError::InvalidTransition)
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, hull_core::AttemptId::new(), fence,),
        Err(StoreError::AttemptNotFound)
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), hull_core::RunId::new(), attempt, fence,),
        Err(StoreError::RunNotFound)
    ));
    assert!(matches!(
        store.cancel_run_attempt(
            CommandId::new(),
            run,
            attempt,
            OwnerFence::new(SeatId::new(), fence.generation),
        ),
        Err(StoreError::StaleFence)
    ));
}

#[test]
fn cancelling_run_and_active_attempt_is_atomic_and_replayable() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let source_revision = context.sources[0].clone();
    store.begin_run(CommandId::new(), context).unwrap();

    let attempt = hull_core::AttemptId::new();
    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "test-provider".to_owned(),
                route: "test-route".to_owned(),
                model: "test-model".to_owned(),
                source_revision,
                credential_ref: None,
            },
            fence,
        )
        .unwrap();

    assert_cancel_preconditions(&store, run, attempt, fence);

    let cancel_command = CommandId::new();
    let receipt = store
        .cancel_run_attempt(cancel_command, run, attempt, fence)
        .unwrap();
    assert_eq!(receipt.command_id, cancel_command);
    assert_eq!(
        receipt.last_cursor.unwrap().get(),
        receipt.first_cursor.unwrap().get() + 1
    );

    let cancelled_events = store
        .events_after(project, EventCursor::ZERO, 100)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event.correlation == cancel_command)
        .collect::<Vec<_>>();
    assert_eq!(cancelled_events.len(), 2);
    assert!(matches!(
        cancelled_events[0].event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: hull_core::RunState::Cancelled,
        } if event_run == run
    ));
    assert!(matches!(
        cancelled_events[1].event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            attempt: event_attempt,
            state: hull_core::AttemptState::Cancelled,
            failure_detail: None,
        } if event_run == run && event_attempt == attempt
    ));
    assert_eq!(
        store
            .cancel_run_attempt(cancel_command, run, attempt, fence)
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.cancel_run_attempt(cancel_command, run, hull_core::AttemptId::new(), fence,),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert!(matches!(
        store.cancel_run_attempt(CommandId::new(), run, attempt, fence),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
fn cancelling_without_an_active_attempt_prevents_a_later_attempt_start() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: context.sources[0].clone(),
        credential_ref: None,
    };
    store.begin_run(CommandId::new(), context).unwrap();

    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Cancelled, fence)
        .unwrap();
    assert!(matches!(
        store.start_attempt(
            CommandId::new(),
            run,
            hull_core::AttemptId::new(),
            route,
            fence,
        ),
        Err(StoreError::InvalidTransition)
    ));
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One concurrency scenario proves wake claims are project-scoped, idempotent, and exclusive while live."
)]
fn wake_claim_is_project_scoped_idempotent_and_blocks_a_second_live_claim() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let source_owner = SeatId::new();
    let target_owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Wake claim",
            source,
            source_owner,
        )
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        source_owner,
        "source-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            successor,
            source_owner,
            target_owner,
            lease.fence,
        )
        .unwrap();
    let wake = store.pending_wakes(project).unwrap()[0].id;
    let command = CommandId::new();
    let now = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::days(365));
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60));

    let claim =
        super::test_claim_wake(&store, command, project, wake, "target-holder", now, expiry)
            .unwrap();
    assert!(claim.newly_claimed);
    assert_eq!(claim.lease.fence.seat, target_owner);
    assert_eq!(claim.lease.fence.generation.get(), 1);
    assert_eq!(
        super::test_claim_wake(&store, command, project, wake, "target-holder", now, expiry,)
            .unwrap(),
        claim
    );
    assert!(matches!(
        super::test_claim_wake(
            &store,
            CommandId::new(),
            project,
            wake,
            "other-holder",
            now,
            expiry,
        ),
        Err(StoreError::WakeAlreadyClaimed)
    ));
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);

    drop(store);
    let store = open_store(&directory);
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    assert!(matches!(
        super::test_claim_wake(
            &store,
            CommandId::new(),
            project,
            wake,
            "restarted-active-holder",
            now,
            expiry,
        ),
        Err(StoreError::WakeAlreadyClaimed)
    ));

    let retry_now = Timestamp::from_utc(expiry.as_utc() + chrono::Duration::seconds(1));
    let retry_expiry = Timestamp::from_utc(retry_now.as_utc() + chrono::Duration::seconds(60));
    let reclaimed = super::test_claim_wake(
        &store,
        CommandId::new(),
        project,
        wake,
        "restarted-target-holder",
        retry_now,
        retry_expiry,
    )
    .unwrap();
    assert!(!reclaimed.newly_claimed);
    assert_eq!(reclaimed.lease.fence.seat, target_owner);
    assert_eq!(reclaimed.lease.fence.generation.get(), 2);
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}

#[test]
fn staged_write_reports_missing_and_corrupt_stage_without_installing() {
    for corrupt in [false, true] {
        let directory = TempDir::new().unwrap();
        let project_root = directory.path().join("project");
        std::fs::create_dir_all(&project_root).unwrap();
        let database = directory.path().join("hull.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = create_project(&store);
        let owner = SeatId::new();
        let (_, fence, context) = create_run(&store, project, owner);
        let run = context.run;
        store.begin_run(CommandId::new(), context).unwrap();
        let command = CommandId::new();
        let target = project_root.join("checkpoint.md");
        let bytes = b"staged checkpoint";
        store
            .prepare_staged_write(
                command,
                &project_root,
                project,
                run,
                ProjectRelativePath::new("checkpoint.md").unwrap(),
                None,
                bytes,
                fence,
            )
            .unwrap();
        let stage = project_root
            .join(".hull/staging")
            .join(format!("{command}.stage"));
        if corrupt {
            std::fs::write(&stage, b"tampered stage").unwrap();
        } else {
            std::fs::remove_file(&stage).unwrap();
        }

        let result = store
            .install_staged_write(&project_root, command, fence)
            .unwrap();
        assert_eq!(
            result.status,
            if corrupt {
                hull_core::FileWriteStatus::CorruptStage
            } else {
                hull_core::FileWriteStatus::MissingStage
            }
        );
        assert!(!target.exists());
    }
}

#[test]
fn staged_write_wrong_root_is_settled_as_conflict_without_touching_either_root() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    let wrong_root = directory.path().join("other-project");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&wrong_root).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let command = CommandId::new();
    let bytes = b"checkpoint";
    store
        .prepare_staged_write(
            command,
            &project_root,
            project,
            run,
            ProjectRelativePath::new("checkpoint.md").unwrap(),
            None,
            bytes,
            fence,
        )
        .unwrap();

    let result = store
        .install_staged_write(&wrong_root, command, fence)
        .unwrap();
    assert_eq!(result.status, hull_core::FileWriteStatus::Conflict);
    assert_eq!(
        result.conflict_reason,
        Some(hull_core::FileWriteConflictReason::ProjectRootChanged)
    );
    assert!(!project_root.join("checkpoint.md").exists());
    assert!(!wrong_root.join("checkpoint.md").exists());
}

#[cfg(unix)]
#[test]
fn staged_write_rejects_symlinked_stage_directory_and_target() {
    use std::os::unix::fs::symlink;

    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();

    symlink(&outside, project_root.join(".hull")).unwrap();
    let error = store
        .prepare_staged_write(
            CommandId::new(),
            &project_root,
            project,
            run,
            ProjectRelativePath::new("checkpoint.md").unwrap(),
            None,
            b"checkpoint",
            fence,
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidStagedWritePath));
    assert!(!outside.join("staging").exists());

    std::fs::remove_file(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join(".hull/staging")).unwrap();
    symlink(outside.join("target.md"), project_root.join("target.md")).unwrap();
    let error = store
        .prepare_staged_write(
            CommandId::new(),
            &project_root,
            project,
            run,
            ProjectRelativePath::new("target.md").unwrap(),
            None,
            b"checkpoint",
            fence,
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidStagedWritePath));
    assert!(!outside.join("target.md").exists());
}

#[cfg(unix)]
#[test]
fn staged_write_rejects_symlinked_stage_file_without_touching_external_file() {
    use std::os::unix::fs::symlink;

    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    let outside = directory.path().join("outside");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();
    let command = CommandId::new();
    let bytes = b"checkpoint";
    let target = project_root.join("checkpoint.md");
    let external_stage = outside.join("stage");
    std::fs::write(&external_stage, bytes).unwrap();
    store
        .prepare_staged_write(
            command,
            &project_root,
            project,
            run,
            ProjectRelativePath::new("checkpoint.md").unwrap(),
            None,
            bytes,
            fence,
        )
        .unwrap();
    let stage = project_root
        .join(".hull/staging")
        .join(format!("{command}.stage"));
    std::fs::remove_file(&stage).unwrap();
    symlink(&external_stage, &stage).unwrap();

    let error = store
        .install_staged_write(&project_root, command, fence)
        .unwrap_err();

    assert!(matches!(error, StoreError::InvalidStagedWritePath));
    assert!(!target.exists());
    assert_eq!(std::fs::read(external_stage).unwrap(), bytes);
}

#[test]
fn handoff_events_are_appended_in_transaction_order() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let source_owner = SeatId::new();
    let target_owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    super::ensure_test_seat(&store, project, source_owner).unwrap();
    super::ensure_test_seat(&store, project, target_owner).unwrap();
    let create_receipt = store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Continue work",
            source,
            source_owner,
        )
        .unwrap();
    assert_eq!(store.project_for_queue_item(source).unwrap(), project);
    let initial_cursor = create_receipt.last_cursor.unwrap();
    let lease = acquire_owner(
        &store,
        project,
        source_owner,
        "test-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let command_id = CommandId::new();

    let receipt = store
        .handoff(
            command_id,
            task,
            source,
            successor,
            source_owner,
            target_owner,
            lease.fence,
        )
        .unwrap();

    assert_eq!(
        receipt.first_cursor.unwrap().get(),
        initial_cursor.get() + 1
    );
    assert_eq!(receipt.last_cursor.unwrap().get(), initial_cursor.get() + 3);
    let page = store.events_after(project, initial_cursor, 10).unwrap();
    assert_eq!(page.events.len(), 3);
    assert!(
        matches!(page.events[0].event, hull_core::DomainEvent::QueueItemClosed { reason: hull_core::QueueItemCloseReason::HandedOff, successor: Some(id), .. } if id == successor)
    );
    assert!(
        matches!(page.events[1].event, hull_core::DomainEvent::QueueItemHandedOff { source: id, successor: next, from_owner, to_owner, .. } if id == source && next == successor && from_owner == source_owner && to_owner == target_owner)
    );
    assert!(
        matches!(page.events[2].event, hull_core::DomainEvent::QueueItemCreated { item: id, owner, predecessor: Some(prev), .. } if id == successor && owner == target_owner && prev == source)
    );
}

#[test]
fn invalid_handoff_edges_fail_without_mutating_source_or_wake_outbox() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let unrelated_task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            unrelated_task,
            "Unrelated task",
            QueueItemId::new(),
            SeatId::new(),
        )
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "test-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );

    let cursor_before_invalid_handoffs = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            source,
            owner,
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::SelfHandoff)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            owner,
            lease.fence
        ),
        Err(StoreError::SameOwnerHandoff)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            unrelated_task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::TaskNotFound)
    ));
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            SeatId::new(),
            SeatId::new(),
            lease.fence
        ),
        Err(StoreError::WrongOwner)
    ));

    let snapshot = store.snapshot(project).unwrap();
    assert_eq!(snapshot.cursor, cursor_before_invalid_handoffs);
    assert_eq!(snapshot.tasks[0].queue_items.len(), 1);
    assert_eq!(snapshot.tasks[0].queue_items[0].state, "pending");
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
}

#[test]
fn stale_owner_generation_cannot_handoff_and_replacement_gets_new_generation() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    let old_lease = acquire_owner(
        &store,
        project,
        owner,
        "old-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::milliseconds(500)),
    );
    std::thread::sleep(Duration::from_millis(550));
    let new_lease = acquire_owner(
        &store,
        project,
        owner,
        "new-holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    assert!(new_lease.fence.generation.get() > old_lease.fence.generation.get());

    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            old_lease.fence
        ),
        Err(StoreError::StaleFence)
    ));
    assert_eq!(
        store.snapshot(project).unwrap().tasks[0].queue_items[0].state,
        "pending"
    );
}

#[test]
fn wake_delivery_state_survives_store_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    let successor = QueueItemId::new();
    let wake_id;
    {
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "Project")
            .unwrap();
        store
            .create_task(CommandId::new(), project, task, "Task", source, owner)
            .unwrap();
        let lease = acquire_owner(
            &store,
            project,
            owner,
            "holder",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        );
        store
            .handoff(
                CommandId::new(),
                task,
                source,
                successor,
                owner,
                SeatId::new(),
                lease.fence,
            )
            .unwrap();
        wake_id = store.pending_wakes(project).unwrap()[0].id;
        super::test_mark_wake_delivered(&store, wake_id, project).unwrap();
        assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    }
    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.pending_wakes(project).unwrap(), Vec::new());
}

#[test]
fn command_replay_uses_command_id_and_payload_not_current_source_state() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    store
        .create_task(CommandId::new(), project, task, "Task", source, owner)
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let command_id = CommandId::new();
    let successor = QueueItemId::new();
    let target = SeatId::new();
    let receipt = store
        .handoff(
            command_id,
            task,
            source,
            successor,
            owner,
            target,
            lease.fence,
        )
        .unwrap();

    assert_eq!(
        store
            .handoff(
                command_id,
                task,
                source,
                successor,
                owner,
                target,
                lease.fence
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.handoff(
            command_id,
            task,
            source,
            QueueItemId::new(),
            owner,
            target,
            lease.fence
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
}

#[test]
fn failed_handoff_rolls_back_source_successor_events_receipt_and_wake() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let first_task = TaskId::new();
    let second_task = TaskId::new();
    let owner = SeatId::new();
    let source = QueueItemId::new();
    let occupied_successor_id = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            first_task,
            "Source",
            source,
            owner,
        )
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            second_task,
            "Existing task",
            occupied_successor_id,
            SeatId::new(),
        )
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let before = store.snapshot(project).unwrap();
    let before_cursor = before.cursor;
    let failed_command = CommandId::new();

    // The source update occurs before the colliding successor INSERT. SQLite must roll it back.
    assert!(matches!(
        store.handoff(
            failed_command,
            first_task,
            source,
            occupied_successor_id,
            owner,
            SeatId::new(),
            lease.fence,
        ),
        Err(StoreError::Sqlite(_))
    ));

    let after = store.snapshot(project).unwrap();
    assert_eq!(after.cursor, before_cursor);
    let first_task_snapshot = after
        .tasks
        .iter()
        .find(|view| view.id == first_task)
        .unwrap();
    let second_task_snapshot = after
        .tasks
        .iter()
        .find(|view| view.id == second_task)
        .unwrap();
    assert_eq!(first_task_snapshot.queue_items.len(), 1);
    assert_eq!(first_task_snapshot.queue_items[0].state, "pending");
    assert_eq!(second_task_snapshot.queue_items.len(), 1);
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    // A rolled-back command leaves no receipt, so the same ID can be retried with a corrected payload.
    let repaired_successor = QueueItemId::new();
    let receipt = store
        .handoff(
            failed_command,
            first_task,
            source,
            repaired_successor,
            owner,
            SeatId::new(),
            lease.fence,
        )
        .unwrap();
    assert_eq!(receipt.queue_item, Some(repaired_successor));
    assert_eq!(store.pending_wakes(project).unwrap().len(), 1);
    assert!(matches!(
        store.handoff(
            failed_command,
            first_task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            lease.fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));

    assert_terminal_queue_item_cannot_be_handed_off(&store, project, owner, lease.fence);
}

fn assert_terminal_queue_item_cannot_be_handed_off(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    fence: OwnerFence,
) {
    let task = TaskId::new();
    let source = QueueItemId::new();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Terminal source",
            source,
            owner,
        )
        .unwrap();
    store
        .close_queue_item(
            CommandId::new(),
            task,
            source,
            owner,
            QueueItemCloseReason::Completed,
            fence,
        )
        .unwrap();
    let terminal_cursor = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            SeatId::new(),
            fence,
        ),
        Err(StoreError::QueueItemNotActive)
    ));
    assert_eq!(store.snapshot(project).unwrap().cursor, terminal_cursor);
}

#[test]
fn snapshots_and_event_pages_have_cursor_boundaries() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let snapshot = store.snapshot(project).unwrap();
    assert_eq!(snapshot.cursor.get(), 1);
    let events = store.events_after(project, EventCursor::ZERO, 10).unwrap();
    assert_eq!(events.events.len(), 1);
    assert_eq!(events.next_cursor, snapshot.cursor);
    assert!(matches!(
        store.events_after(project, EventCursor::ZERO, 0),
        Err(StoreError::LimitExceeded)
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // One end-to-end close/replay assertion against real SQLite.
fn close_queue_item_commits_terminal_reason_without_successor_or_wake_and_replays() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let task = TaskId::new();
    let owner = SeatId::new();
    let item = QueueItemId::new();
    super::ensure_test_seat(&store, project, owner).unwrap();
    let created = store
        .create_task(CommandId::new(), project, task, "Finish task", item, owner)
        .unwrap();
    let lease = acquire_owner(
        &store,
        project,
        owner,
        "holder",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
    );
    let before_close = created.last_cursor.unwrap();
    let command_id = CommandId::new();

    let receipt = store
        .close_queue_item(
            command_id,
            task,
            item,
            owner,
            QueueItemCloseReason::Completed,
            lease.fence,
        )
        .unwrap();
    assert_eq!(receipt.first_cursor, receipt.last_cursor);
    assert_eq!(receipt.task, Some(task));
    assert_eq!(receipt.queue_item, Some(item));

    let page = store.events_after(project, before_close, 10).unwrap();
    assert_eq!(page.events.len(), 1);
    assert!(matches!(
        page.events[0].event,
        hull_core::DomainEvent::QueueItemClosed {
            task: event_task,
            item: event_item,
            reason: QueueItemCloseReason::Completed,
            successor: None,
        } if event_task == task && event_item == item
    ));
    let snapshot = store.snapshot(project).unwrap();
    let queue_item = &snapshot.tasks[0].queue_items[0];
    assert_eq!(queue_item.state, "completed");
    assert!(queue_item.successor.is_none());
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());

    // A duplicate command returns its committed receipt before terminal-state validation.
    assert_eq!(
        store
            .close_queue_item(
                command_id,
                task,
                item,
                owner,
                QueueItemCloseReason::Completed,
                lease.fence,
            )
            .unwrap(),
        receipt
    );
    assert!(matches!(
        store.close_queue_item(
            command_id,
            task,
            item,
            owner,
            QueueItemCloseReason::Cancelled,
            lease.fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(
        store
            .events_after(project, before_close, 10)
            .unwrap()
            .events
            .len(),
        1
    );

    let other_task = TaskId::new();
    let other_item = QueueItemId::new();
    let before_other = store
        .create_task(
            CommandId::new(),
            project,
            other_task,
            "Cancel task",
            other_item,
            owner,
        )
        .unwrap()
        .last_cursor
        .unwrap();
    assert!(matches!(
        store.close_queue_item(
            CommandId::new(),
            other_task,
            other_item,
            owner,
            QueueItemCloseReason::HandedOff,
            lease.fence,
        ),
        Err(StoreError::InvalidCloseSuccessor)
    ));
    assert_eq!(
        store
            .snapshot(project)
            .unwrap()
            .tasks
            .iter()
            .find(|view| view.id == other_task)
            .unwrap()
            .queue_items[0]
            .state,
        "pending"
    );
    let cancelled = store
        .close_queue_item(
            CommandId::new(),
            other_task,
            other_item,
            owner,
            QueueItemCloseReason::Cancelled,
            lease.fence,
        )
        .unwrap();
    let cancellation_event = store.events_after(project, before_other, 10).unwrap();
    assert_eq!(cancellation_event.events.len(), 1);
    assert!(matches!(
        cancellation_event.events[0].event,
        hull_core::DomainEvent::QueueItemClosed {
            reason: QueueItemCloseReason::Cancelled,
            successor: None,
            ..
        }
    ));
    assert_eq!(
        cancelled.last_cursor,
        Some(cancellation_event.events[0].cursor)
    );
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
}
