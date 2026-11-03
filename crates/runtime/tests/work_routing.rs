use futures_util::stream;
use hull_core::{
    Actor, ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId,
    MissionId, ProjectId, ProjectRelativePath, ProviderCallId, QueueItemId, Role, RunId, Scope,
    SeatId, SliceId, SourceRevision, TaskId, Timestamp, TokenUsage,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeCommand, RuntimeError, ShutdownMode, ToolRegistration,
};
use hull_store::{CreateMissionInput, CreateSliceInput, CreateWorkInput, QueueItemState, Store};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

const TOOL_CALL_ID: &str = "work-routing-write-01";
const GENERATED_PATH: &str = "generated/result.txt";
const GENERATED_CONTENT: &str = "created by the public Runtime tool broker";

struct WorkflowProvider {
    calls: AtomicUsize,
}

impl Provider for WorkflowProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_number = self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if call_number == 0 {
                let provider_call_id = ProviderCallId::new(TOOL_CALL_ID).unwrap();
                let arguments = serde_json::json!({
                    "path": GENERATED_PATH,
                    "content": GENERATED_CONTENT,
                    "expected_hash": null
                });
                let events = vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "project.write_file".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "project.write_file".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 5,
                        output: 3,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            } else {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("work result recorded".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

struct Harness {
    root: tempfile::TempDir,
    store_path: PathBuf,
    project_root: PathBuf,
    artifacts: PathBuf,
    project: ProjectId,
    mission: MissionId,
    first_seat: SeatId,
    successor_seat: SeatId,
    task: TaskId,
    first_obligation: QueueItemId,
    ad_hoc_task: TaskId,
    runtime: Runtime,
    provider: Arc<WorkflowProvider>,
}

#[allow(
    clippy::too_many_lines,
    reason = "Builds the shared fixture for the public workflow acceptance cases."
)]
async fn harness() -> Harness {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project-files");
    fs::create_dir_all(&project_root).unwrap();
    let store_path = root.path().join("work-routing.sqlite");
    let artifacts = root.path().join("artifacts");
    let store = Store::open(&store_path).unwrap();
    let project = ProjectId::new();
    let first_seat = SeatId::new();
    let successor_seat = SeatId::new();
    let provider = Arc::new(WorkflowProvider {
        calls: AtomicUsize::new(0),
    });
    let provider_id = ProviderId::from("qa-work-routing-provider");
    let route_id = RouteId::from("qa-work-routing-route");
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://example.invalid",
        "qa-work-routing-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new_with_tools(
        store,
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA work-routing provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "W6a public Runtime project".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    for seat in [first_seat, successor_seat] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "W6a owner".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }

    let mission = MissionId::new();
    let slice = SliceId::new();
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "Acceptance mission".into(),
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
                name: "W6a slice".into(),
            },
        })
        .await
        .unwrap();
    let task = TaskId::new();
    let first_obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, Some(mission), Some(slice)).unwrap(),
                title: "Complete a reviewable deliverable".into(),
                outcome: "A project file and verified evidence".into(),
                done_condition: "The user explicitly accepts the evidence".into(),
                first_obligation,
                owner: first_seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let ad_hoc_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task: ad_hoc_task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Project-only ad hoc work".into(),
                outcome: "Project-only work is visible in the facade".into(),
                done_condition: "Its declared result is available".into(),
                first_obligation: QueueItemId::new(),
                owner: first_seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    Harness {
        root,
        store_path,
        project_root,
        artifacts,
        project,
        mission,
        first_seat,
        successor_seat,
        task,
        first_obligation,
        ad_hoc_task,
        runtime,
        provider,
    }
}

fn evidence(project: ProjectId, relative: &str, bytes: &[u8]) -> ArtifactRef {
    ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/{relative}")).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".into()),
    }
}

fn write_artifact(root: &Path, artifact: &ArtifactRef, bytes: &[u8]) -> PathBuf {
    let path = root.join(artifact.path.as_str());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Covers one public, durable W6a workflow end to end."
)]
async fn public_runtime_routes_generates_completes_reopens_and_accepts_work() {
    let h = harness().await;
    let holder = "w6a-first-seat".to_owned();
    let first_owner = h
        .runtime
        .acquire_owner(
            h.project,
            h.first_seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let successor = QueueItemId::new();
    h.runtime
        .submit(RuntimeCommand::HandoffWork {
            command_id: CommandId::new(),
            task: h.task,
            source: h.first_obligation,
            successor,
            from_owner: h.first_seat,
            to_owner: h.successor_seat,
            fence: first_owner.fence,
            context: hull_core::WorkHandoffContext {
                summary: "Continue the current work.".into(),
                next_action: "Review the existing task and proceed.".into(),
                evidence: Vec::new(),
            },
        })
        .await
        .unwrap();
    h.runtime
        .release_owner(h.project, first_owner.fence, holder)
        .await
        .unwrap();

    let successor_holder = "w6a-successor-seat".to_owned();
    let owner = h
        .runtime
        .acquire_owner(
            h.project,
            h.successor_seat,
            successor_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let initial = h
        .runtime
        .work_snapshot(h.project, h.task, 32)
        .await
        .unwrap();
    assert_eq!(initial.obligations.len(), 2);
    assert_eq!(initial.scope.project(), h.project);
    let active = initial
        .obligations
        .iter()
        .find(|row| row.id == successor)
        .unwrap();
    assert_eq!(active.owner, h.successor_seat);
    assert_eq!(active.state, QueueItemState::Pending);
    assert_eq!(
        h.runtime
            .work_snapshot(h.project, h.ad_hoc_task, 16)
            .await
            .unwrap()
            .scope,
        Scope::new(h.project, None, None).unwrap()
    );
    let stale_fence = first_owner.fence;

    let stale_write = h
        .runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task: h.task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: stale_fence,
            reason: Some("stale owner must not mutate work".into()),
        })
        .await;
    assert!(stale_write.is_err());
    let active = h
        .runtime
        .work_snapshot(h.project, h.task, 32)
        .await
        .unwrap()
        .obligations
        .into_iter()
        .find(|row| row.id == successor)
        .unwrap();
    assert_eq!(active.state, QueueItemState::Pending);

    h.runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task: h.task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: owner.fence,
            reason: Some("waiting for review".into()),
        })
        .await
        .unwrap();
    let blocked = h
        .runtime
        .work_snapshot(h.project, h.task, 32)
        .await
        .unwrap();
    let active = blocked
        .obligations
        .iter()
        .find(|row| row.id == successor)
        .unwrap();
    assert_eq!(active.blocked_reason.as_deref(), Some("waiting for review"));
    let blocked_generate = h
        .runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: h.task,
            scope: initial.scope,
            owner: h.successor_seat,
            route: RouteId::from("qa-work-routing-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/blocked.toml").unwrap(),
                ContentHash::sha256(b"blocked route pin"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "blocked work must not generate".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await;
    assert!(blocked_generate.is_err());
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 0);
    h.runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task: h.task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: owner.fence,
            reason: None,
        })
        .await
        .unwrap();
    h.runtime
        .release_owner(h.project, owner.fence, successor_holder.clone())
        .await
        .unwrap();

    let generate_id = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let message_id = MessageId::new();
    let generate_task = h.task;
    let generate_owner = h.successor_seat;
    let generate_scope = initial.scope;
    let route = RouteId::from("qa-work-routing-route");
    let generate = || RuntimeCommand::Generate {
        command_id: generate_id,
        run,
        attempt,
        task: generate_task,
        scope: generate_scope,
        owner: generate_owner,
        route: route.clone(),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("routes/w6a.toml").unwrap(),
            ContentHash::sha256(b"w6a route pin"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "write the project result".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    let generate_receipt = h.runtime.submit(generate()).await.unwrap();
    let owner = h
        .runtime
        .acquire_owner(
            h.project,
            h.successor_seat,
            successor_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(h.project_root.join(GENERATED_PATH)).unwrap(),
        GENERATED_CONTENT
    );
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);

    let attached_bytes = fs::read(h.project_root.join(GENERATED_PATH)).unwrap();
    let attached = evidence(h.project, "work/attached.txt", &attached_bytes);
    let attached_path = write_artifact(&h.artifacts, &attached, &attached_bytes);
    let attach_id = CommandId::new();
    let attach = || RuntimeCommand::AttachWorkEvidence {
        command_id: attach_id,
        project: h.project,
        task: h.task,
        item: successor,
        expected_work_revision: 1,
        fence: owner.fence,
        artifact: attached.clone(),
    };
    let attached_receipt = h.runtime.submit(attach()).await.unwrap();
    fs::remove_file(attached_path).unwrap();
    let wrong_hint = ProjectId::new();
    let replay = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: attach_id,
            project: wrong_hint,
            task: h.task,
            item: successor,
            expected_work_revision: 1,
            fence: owner.fence,
            artifact: attached.clone(),
        })
        .await
        .unwrap();
    assert_eq!(replay, attached_receipt);

    let completion_bytes = b"final completion evidence";
    let completion_evidence = evidence(h.project, "work/completed.txt", completion_bytes);
    let completion_path = write_artifact(&h.artifacts, &completion_evidence, completion_bytes);
    let completion_id = CommandId::new();
    let complete = || RuntimeCommand::CompleteWorkWithEvidence {
        command_id: completion_id,
        project: h.project,
        task: h.task,
        item: successor,
        expected_work_revision: 2,
        fence: owner.fence,
        evidence: vec![completion_evidence.clone()],
    };
    let completion_receipt = h.runtime.submit(complete()).await.unwrap();
    fs::remove_file(completion_path).unwrap();
    assert_eq!(
        h.runtime.submit(complete()).await.unwrap(),
        completion_receipt
    );

    let complete_snapshot = h
        .runtime
        .work_snapshot(h.project, h.task, 32)
        .await
        .unwrap();
    assert_eq!(complete_snapshot.revision, 3);
    assert_eq!(complete_snapshot.evidence.len(), 2);
    assert_eq!(
        complete_snapshot
            .obligations
            .iter()
            .find(|row| row.id == successor)
            .unwrap()
            .state,
        QueueItemState::Completed
    );
    h.runtime
        .release_owner(h.project, owner.fence, successor_holder)
        .await
        .unwrap();
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(h.runtime);

    let reopened = Runtime::new(
        Store::open(&h.store_path).unwrap(),
        &h.artifacts,
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let durable = reopened.work_snapshot(h.project, h.task, 32).await.unwrap();
    assert_eq!(durable.revision, 3);
    assert_eq!(durable.evidence.len(), 2);
    assert_eq!(durable.scope, initial.scope);
    assert!(matches!(
        durable
            .obligations
            .iter()
            .find(|row| row.id == successor)
            .unwrap()
            .state,
        QueueItemState::Completed
    ));
    assert_eq!(reopened.submit(generate()).await.unwrap(), generate_receipt);
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        fs::read_to_string(h.project_root.join(GENERATED_PATH)).unwrap(),
        GENERATED_CONTENT,
        "replaying the persisted Generate receipt must not invoke the tool again"
    );

    let accept_id = CommandId::new();
    let evidence_artifacts: Vec<ArtifactRef> = durable
        .evidence
        .iter()
        .map(|record| record.artifact.clone())
        .collect();
    let user_accept = || RuntimeCommand::AcceptWork {
        command_id: accept_id,
        task: h.task,
        actor: Actor::User,
        expected_work_revision: durable.revision,
        evidence: evidence_artifacts.clone(),
    };
    let seat_accept = reopened
        .submit(RuntimeCommand::AcceptWork {
            command_id: CommandId::new(),
            task: h.task,
            actor: Actor::Seat(h.successor_seat),
            expected_work_revision: durable.revision,
            evidence: evidence_artifacts.clone(),
        })
        .await;
    assert!(
        seat_accept.is_err(),
        "seat ownership is not user acceptance authority"
    );
    let acceptance_receipt = reopened.submit(user_accept()).await.unwrap();
    assert_eq!(
        reopened.submit(user_accept()).await.unwrap(),
        acceptance_receipt
    );
    let accepted = reopened.work_snapshot(h.project, h.task, 32).await.unwrap();
    assert!(accepted.acceptance.is_some());
    assert_eq!(accepted.revision, 4);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(h.root);
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the artifact rejection matrix through the public Runtime API."
)]
async fn public_runtime_rejects_unscoped_or_unverified_work_artifacts_without_mutation() {
    let h = harness().await;
    let holder = "w6a-evidence-owner".to_owned();
    let owner = h
        .runtime
        .acquire_owner(
            h.project,
            h.first_seat,
            holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let scope = h
        .runtime
        .work_snapshot(h.project, h.task, 16)
        .await
        .unwrap();
    let stale_revision_bytes = b"valid bytes with a stale revision";
    let stale_revision_artifact =
        evidence(h.project, "work/stale-revision.txt", stale_revision_bytes);
    write_artifact(&h.artifacts, &stale_revision_artifact, stale_revision_bytes);
    let stale_revision = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project: h.project,
            task: h.task,
            item: h.first_obligation,
            expected_work_revision: scope.revision.saturating_sub(1),
            fence: owner.fence,
            artifact: stale_revision_artifact,
        })
        .await;
    assert!(stale_revision.is_err());

    let foreign_project = ProjectId::new();
    h.runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: foreign_project,
            name: "Foreign evidence hint".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    let invalid_task = TaskId::new();
    let invalid_slice_work = h
        .runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task: invalid_task,
                scope: Scope::new(h.project, Some(h.mission), Some(SliceId::new())).unwrap(),
                title: "Invalid slice target".into(),
                outcome: "Must not create out-of-scope work".into(),
                done_condition: "Rejected before persistence".into(),
                first_obligation: QueueItemId::new(),
                owner: h.first_seat,
                source_revision: None,
            },
        })
        .await;
    assert!(invalid_slice_work.is_err());
    assert!(
        h.runtime
            .work_snapshot(h.project, invalid_task, 16)
            .await
            .is_err()
    );

    let invalid_scope_generate = h
        .runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: h.task,
            scope: Scope::new(foreign_project, None, None).unwrap(),
            owner: h.first_seat,
            route: RouteId::from("qa-work-routing-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/foreign-scope.toml").unwrap(),
                ContentHash::sha256(b"foreign scope route pin"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "foreign scope must not generate".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await;
    assert!(invalid_scope_generate.is_err());
    assert_eq!(h.provider.calls.load(Ordering::SeqCst), 0);

    let wrong_project = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project: foreign_project,
            task: h.task,
            item: h.first_obligation,
            expected_work_revision: scope.revision,
            fence: owner.fence,
            artifact: evidence(h.project, "work/foreign-hint.txt", b"bytes"),
        })
        .await;
    assert!(wrong_project.is_err());
    assert!(ProjectRelativePath::new(format!("{}/../escape.txt", h.project)).is_err());

    let invalid_namespace = ArtifactRef {
        path: ProjectRelativePath::new(format!("{}/escape.txt", ProjectId::new())).unwrap(),
        content_hash: ContentHash::sha256(b"bytes"),
        media_type: Some("text/plain".into()),
    };
    let error = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project: h.project,
            task: h.task,
            item: h.first_obligation,
            expected_work_revision: scope.revision,
            fence: owner.fence,
            artifact: invalid_namespace,
        })
        .await;
    assert!(matches!(error, Err(RuntimeError::ArtifactWrite)));

    let missing = evidence(h.project, "work/missing.txt", b"not present");
    let missing_error = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project: h.project,
            task: h.task,
            item: h.first_obligation,
            expected_work_revision: scope.revision,
            fence: owner.fence,
            artifact: missing,
        })
        .await;
    assert!(matches!(missing_error, Err(RuntimeError::ArtifactWrite)));

    let bytes = b"actual bytes differ from the declared hash";
    let hash_mismatch = ArtifactRef {
        path: ProjectRelativePath::new(format!("{}/work/bad-hash.txt", h.project)).unwrap(),
        content_hash: ContentHash::sha256(b"different bytes"),
        media_type: Some("text/plain".into()),
    };
    write_artifact(&h.artifacts, &hash_mismatch, bytes);
    let error = h
        .runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project: h.project,
            task: h.task,
            item: h.first_obligation,
            expected_work_revision: scope.revision,
            fence: owner.fence,
            artifact: hash_mismatch,
        })
        .await;
    assert!(matches!(error, Err(RuntimeError::ArtifactWrite)));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = h.root.path().join("outside.txt");
        fs::write(&outside, b"outside project namespace").unwrap();
        let symlink_artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!("{}/work/link.txt", h.project)).unwrap(),
            content_hash: ContentHash::sha256(b"outside project namespace"),
            media_type: Some("text/plain".into()),
        };
        let link = h.artifacts.join(symlink_artifact.path.as_str());
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&outside, &link).unwrap();
        let error = h
            .runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project: h.project,
                task: h.task,
                item: h.first_obligation,
                expected_work_revision: scope.revision,
                fence: owner.fence,
                artifact: symlink_artifact,
            })
            .await;
        assert!(matches!(error, Err(RuntimeError::ArtifactWrite)));
    }

    let after = h
        .runtime
        .work_snapshot(h.project, h.task, 16)
        .await
        .unwrap();
    assert_eq!(after.revision, scope.revision);
    assert_eq!(after.evidence, Vec::new());
    h.runtime
        .release_owner(h.project, owner.fence, holder)
        .await
        .unwrap();
    h.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
