use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey verifies scoped work routing, blocked state, durable evidence, acceptance, and replay ordering."
)]
async fn public_work_facade_routes_completes_and_accepts_with_replay_before_file_read() {
    use hull_core::{Actor, MissionId, SliceId};
    use hull_store::{CreateMissionInput, CreateSliceInput, CreateWorkInput};

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let first_seat = SeatId::new();
    let second_seat = SeatId::new();
    let task = TaskId::new();
    let mission = MissionId::new();
    let slice = SliceId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "workflow-facade".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    for seat in [first_seat, second_seat] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "workflow-owner".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "slice-mission".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSlice {
            input: CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(mission), None).unwrap(),
                slice,
                name: "implementation".into(),
            },
        })
        .await
        .unwrap();
    let scope = Scope::new(project, Some(mission), Some(slice)).unwrap();
    let first_obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope,
                title: "Implement a workflow".into(),
                outcome: "A durable, reviewable result".into(),
                done_condition: "Evidence is attached and accepted".into(),
                first_obligation,
                owner: first_seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let first_holder = "workflow-first-owner".to_owned();
    let first_owner = runtime
        .acquire_owner(
            project,
            first_seat,
            first_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let successor = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::HandoffWork {
            command_id: CommandId::new(),
            task,
            source: first_obligation,
            successor,
            from_owner: first_seat,
            to_owner: second_seat,
            fence: first_owner.fence,
            context: hull_core::WorkHandoffContext {
                summary: "Continue the current work.".into(),
                next_action: "Review the existing task and proceed.".into(),
                evidence: Vec::new(),
            },
        })
        .await
        .unwrap();
    runtime
        .release_owner(project, first_owner.fence, first_holder)
        .await
        .unwrap();
    let second_holder = "workflow-second-owner".to_owned();
    let second_owner = runtime
        .acquire_owner(
            project,
            second_seat,
            second_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let before_block = runtime.work_snapshot(project, task, 32).await.unwrap();
    assert_eq!(before_block.scope, scope);
    assert_eq!(before_block.obligations.len(), 2);
    let active = before_block
        .obligations
        .iter()
        .find(|obligation| obligation.id == successor)
        .unwrap();
    assert_eq!(active.owner, second_seat);
    assert_eq!(active.state, hull_store::QueueItemState::Pending);
    let handoff = active.handoff.as_ref().unwrap();
    assert_eq!(handoff.source, first_obligation);
    assert_eq!(handoff.successor, successor);
    assert_eq!(handoff.from_owner, first_seat);
    assert_eq!(handoff.to_owner, second_seat);
    assert_eq!(handoff.context.summary, "Continue the current work.");
    assert_eq!(
        handoff.context.next_action,
        "Review the existing task and proceed."
    );
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: second_owner.fence,
            reason: Some("waiting on review input".into()),
        })
        .await
        .unwrap();
    let blocked = runtime.work_snapshot(project, task, 32).await.unwrap();
    let active = blocked
        .obligations
        .iter()
        .find(|obligation| obligation.id == successor)
        .unwrap();
    assert_eq!(
        active.blocked_reason.as_deref(),
        Some("waiting on review input")
    );
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: second_owner.fence,
            reason: None,
        })
        .await
        .unwrap();

    let artifact_bytes = b"accepted workflow evidence";
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/result.txt")).unwrap(),
        content_hash: ContentHash::sha256(artifact_bytes),
        media_type: Some("text/plain".into()),
    };
    let artifact_path = root.path().join("artifacts").join(artifact.path.as_str());
    fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    fs::write(&artifact_path, artifact_bytes).unwrap();
    let complete_id = CommandId::new();
    let complete_command = || RuntimeCommand::CompleteWorkWithEvidence {
        command_id: complete_id,
        project,
        task,
        item: successor,
        expected_work_revision: 1,
        fence: second_owner.fence,
        evidence: vec![artifact.clone()],
    };
    let receipt = runtime.submit(complete_command()).await.unwrap();
    fs::remove_file(&artifact_path).unwrap();
    assert_eq!(runtime.submit(complete_command()).await.unwrap(), receipt);

    let completed = runtime.work_snapshot(project, task, 32).await.unwrap();
    assert_eq!(completed.revision, 2);
    assert_eq!(completed.evidence.len(), 1);
    assert_eq!(
        completed
            .obligations
            .iter()
            .find(|obligation| obligation.id == successor)
            .unwrap()
            .state,
        hull_store::QueueItemState::Completed
    );
    runtime
        .release_owner(project, second_owner.fence, second_holder)
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::AcceptWork {
                command_id: CommandId::new(),
                task,
                actor: Actor::Seat(second_seat),
                expected_work_revision: completed.revision,
                evidence: vec![artifact.clone()],
            })
            .await,
        Err(RuntimeError::Store(StoreError::WrongOwner))
    ));
    runtime
        .submit(RuntimeCommand::AcceptWork {
            command_id: CommandId::new(),
            task,
            actor: Actor::User,
            expected_work_revision: completed.revision,
            evidence: vec![artifact],
        })
        .await
        .unwrap();
    assert!(
        runtime
            .work_snapshot(project, task, 32)
            .await
            .unwrap()
            .acceptance
            .is_some()
    );
}

#[tokio::test]
async fn scheduled_routine_admission_replays_the_same_work_after_advancing_its_due_projection() {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision,
    };

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "scheduled-routine".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "routine-target".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();

    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .unwrap();
    let now = Timestamp::now();
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply with hi".into(),
                    done_condition: "A short reply is recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff { at: now },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();

    let admission_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1));
    let frozen = runtime
        .prepare_scheduled_occurrence(project, routine, admission_time)
        .await
        .unwrap()
        .expect("the one-off routine is due");
    let first = runtime
        .admit_scheduled_occurrence(project, frozen.clone())
        .await
        .unwrap();
    let replay = runtime
        .admit_scheduled_occurrence(project, frozen)
        .await
        .unwrap();

    assert!(first.newly_created);
    assert!(!replay.newly_created);
    assert_eq!(first.command_id, replay.command_id);
    assert_eq!(first.receipt, replay.receipt);
    assert_eq!(first.occurrence.id, replay.occurrence.id);
    assert!(first.occurrence.task.is_some());
    assert!(first.occurrence.wake.is_some());
    assert_eq!(
        runtime
            .routine(project, routine)
            .await
            .unwrap()
            .unwrap()
            .definition
            .next_due,
        None
    );
}

#[tokio::test]
async fn routine_tool_retry_reuses_the_same_authored_input_artifact() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let message = hull_core::MessageId::new();

    let first = runtime
        .author_routine_input_for_tool(project, "Review the reports".into(), message)
        .await
        .unwrap();
    let retry = runtime
        .author_routine_input_for_tool(project, "Review the reports".into(), message)
        .await
        .unwrap();

    assert_eq!(first, retry);
    assert!(
        runtime
            .inner
            .artifact_root
            .join(first.payload.path.as_str())
            .is_file()
    );
}
