use super::*;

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
        .record_usage(estimated_command, estimated.clone(), fence.seat)
        .unwrap();
    assert!(estimated_receipt.first_cursor.is_some());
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
        .record_usage(CommandId::new(), reported.clone(), fence.seat)
        .unwrap();
    assert!(reported_receipt.first_cursor > estimated_receipt.first_cursor);

    assert_eq!(
        store
            .record_usage(estimated_command, estimated, fence.seat)
            .unwrap(),
        estimated_receipt,
        "same command replays its original receipt after a later usage revision"
    );
    let duplicate = store
        .record_usage(CommandId::new(), reported.clone(), fence.seat)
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
            fence.seat,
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
            fence.seat,
        ),
        Err(StoreError::UsageConflict)
    ));

    let mut unknown = reported.clone();
    unknown.report_key = "usage-unknown".to_owned();
    unknown.tokens = None;
    unknown.cost = None;
    unknown.status = hull_core::UsageStatus::Unknown;
    let unknown_receipt = store
        .record_usage(CommandId::new(), unknown.clone(), fence.seat)
        .unwrap();
    assert!(unknown_receipt.first_cursor.is_some());
    assert!(
        store
            .record_usage(CommandId::new(), unknown.clone(), fence.seat,)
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
            .record_usage(CommandId::new(), unknown, fence.seat)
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
    assert_eq!(active.effects[0].dispatch_seat, Some(fence.seat));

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
        .settle_effect(settlement_command, effect, outcome.clone(), fence.seat)
        .unwrap();
    assert_eq!(
        store
            .settle_effect(settlement_command, effect, outcome, fence.seat)
            .unwrap(),
        settled
    );
    assert_eq!(store.recovery_snapshot(project).unwrap().effects.len(), 0);
}
