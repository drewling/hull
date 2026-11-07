use super::*;
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario checks concurrent replay, durable finalization, and the next owner generation."
)]
fn generate_admission_replay_is_atomic_and_does_not_advance_owner_generation() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let task = TaskId::new();
    super::super::ensure_test_seat(&store, project, owner).unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Generate admission",
            QueueItemId::new(),
            owner,
        )
        .unwrap();
    let command = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let payload = GeneratePayloadHashV1(ContentHash::sha256(b"canonical generate v1"));
    let scope = Scope::new(project, None, None).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route source"),
    );
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60));
    let barrier = Arc::new(Barrier::new(3));

    let spawn_admission = |store: Store, barrier: Arc<Barrier>| {
        let source = source.clone();
        let payload = payload.clone();
        std::thread::spawn(move || {
            barrier.wait();
            store.admit_generate(
                command,
                &payload,
                run,
                attempt,
                task,
                &scope,
                vec![source],
                owner,
                "runtime-generate",
                expires_at,
            )
        })
    };
    let first_worker = spawn_admission(store.clone(), barrier.clone());
    let second_worker = spawn_admission(store.clone(), barrier.clone());
    barrier.wait();
    let first = first_worker.join().unwrap().unwrap();
    let second = second_worker.join().unwrap().unwrap();

    assert_ne!(first.newly_admitted, second.newly_admitted);
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.context, second.context);
    let cursor_after_admission = store.snapshot(project).unwrap().cursor;
    let duplicate = store
        .admit_generate(
            command,
            &payload,
            run,
            attempt,
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source.clone()],
            owner,
            "runtime-generate",
            expires_at,
        )
        .unwrap();
    assert!(!duplicate.newly_admitted);
    assert_eq!(duplicate.receipt, first.receipt);
    assert_eq!(duplicate.context.owner, first.context.owner);
    assert_eq!(
        store.snapshot(project).unwrap().cursor,
        cursor_after_admission
    );

    store
        .start_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision: source.clone(),
                credential_ref: None,
            },
            first.context.owner,
        )
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Failed,
            first.context.owner,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Failed, first.context.owner)
        .unwrap();
    release_owner(&store, project, first.context.owner, "runtime-generate");

    let next = store
        .admit_generate(
            CommandId::new(),
            &GeneratePayloadHashV1(ContentHash::sha256(b"next generate v1")),
            RunId::new(),
            AttemptId::new(),
            task,
            &Scope::new(project, None, None).unwrap(),
            vec![source],
            owner,
            "runtime-next",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap();
    assert!(next.newly_admitted);
    assert!(next.context.owner.generation.get() > first.context.owner.generation.get());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One transaction scenario verifies transcript receipts before and after owner release and handoff."
)]
fn transcript_sequence_is_unique_and_original_run_fence_survives_release_and_handoff() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (task, _source_item, original_fence, context) = create_run(&store, project, owner);
    let run = context.run;
    store.begin_run(CommandId::new(), context).unwrap();

    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript.md").unwrap(),
        content_hash: ContentHash::sha256(b"transcript bytes"),
        media_type: Some("text/markdown".into()),
    };
    let command = CommandId::new();
    let receipt = store
        .commit_transcript(command, run, artifact.clone(), 1, original_fence)
        .unwrap();
    assert!(receipt.first_cursor.is_some());
    release_owner(&store, project, original_fence, "replay-test-owner");
    assert_eq!(
        store
            .commit_transcript(command, run, artifact.clone(), 1, original_fence,)
            .unwrap(),
        receipt
    );
    let second_artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript-2.md").unwrap(),
        content_hash: ContentHash::sha256(b"late transcript after release"),
        media_type: Some("text/markdown".into()),
    };
    let second_receipt = store
        .commit_transcript(
            CommandId::new(),
            run,
            second_artifact.clone(),
            2,
            original_fence,
        )
        .unwrap();
    assert!(second_receipt.first_cursor > receipt.first_cursor);

    let reacquired_fence = store
        .acquire_owner(
            project,
            owner,
            "replacement-owner",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    assert!(reacquired_fence.generation.get() > original_fence.generation.get());
    let source = store.snapshot(project).unwrap().tasks[0].queue_items[0].id;
    let successor_seat = SeatId::new();
    super::super::ensure_test_seat(&store, project, successor_seat).unwrap();
    store
        .handoff(
            CommandId::new(),
            task,
            source,
            QueueItemId::new(),
            owner,
            successor_seat,
            reacquired_fence,
        )
        .unwrap();
    let successor_fence = store
        .acquire_owner(
            project,
            successor_seat,
            "successor",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
        )
        .unwrap()
        .fence;
    assert!(matches!(
        store.commit_transcript(CommandId::new(), run, artifact.clone(), 1, successor_fence,),
        Err(StoreError::WrongOwner)
    ));

    assert_eq!(
        store
            .commit_transcript(command, run, artifact.clone(), 1, original_fence,)
            .unwrap(),
        receipt
    );
    let identical_new_command = store
        .commit_transcript(CommandId::new(), run, artifact.clone(), 1, original_fence)
        .unwrap();
    assert!(identical_new_command.first_cursor.is_none());
    let third_artifact = ArtifactRef {
        path: ProjectRelativePath::new("transcript-3.md").unwrap(),
        content_hash: ContentHash::sha256(b"late transcript after handoff"),
        media_type: Some("text/markdown".into()),
    };
    let third_receipt = store
        .commit_transcript(
            CommandId::new(),
            run,
            third_artifact.clone(),
            3,
            original_fence,
        )
        .unwrap();
    assert!(third_receipt.first_cursor > second_receipt.first_cursor);
    let before_conflict = store.snapshot(project).unwrap().cursor;
    assert!(matches!(
        store.commit_transcript(
            CommandId::new(),
            run,
            ArtifactRef {
                path: ProjectRelativePath::new("different.md").unwrap(),
                content_hash: ContentHash::sha256(b"different"),
                media_type: None
            },
            1,
            original_fence,
        ),
        Err(StoreError::CommandPayloadConflict)
    ));
    assert_eq!(store.snapshot(project).unwrap().cursor, before_conflict);
    assert_eq!(store.transcripts_for_run(run).unwrap().len(), 3);
    drop(store);

    let reopened = Store::open(database).unwrap();
    assert_eq!(
        reopened.transcripts_for_run(run).unwrap(),
        vec![
            hull_store::TranscriptRecord {
                run,
                sequence: 1,
                artifact,
                committed_at: None,
            },
            hull_store::TranscriptRecord {
                run,
                sequence: 2,
                artifact: second_artifact,
                committed_at: None,
            },
            hull_store::TranscriptRecord {
                run,
                sequence: 3,
                artifact: third_artifact,
                committed_at: None,
            },
        ]
    );
    assert_eq!(
        reopened.events_after(project, EventCursor::ZERO, 100).unwrap().events.iter()
            .filter(|envelope| matches!(envelope.event, hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run))
            .count(),
        3,
    );
}
