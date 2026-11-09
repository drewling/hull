use futures_util::stream;
use hull_core::{
    ArtifactRef, AttemptId, CommandId, ContentBlock, ContentHash, Message, MessageId, MissionId,
    ProjectId, ProjectRelativePath, QueueItemId, Role, RunId, Scope, SeatId, SourceRevision,
    TaskId,
};
use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, Provider, ProviderError,
    ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route,
    RouteCapabilities, RouteId,
};
use hull_runtime::{ProviderRegistration, Runtime, RuntimeCommand, RuntimeError, ShutdownMode};
use hull_store::{CreateMissionInput, CreateWorkInput, Store};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

struct CountingProvider {
    calls: AtomicUsize,
}

impl Provider for CountingProvider {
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            let events = std::iter::empty::<Result<ProviderEvent, ProviderError>>();
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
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

async fn attach_evidence(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    item: QueueItemId,
    seat: SeatId,
    expected_work_revision: u64,
    artifact: ArtifactRef,
) -> Result<(), RuntimeError> {
    runtime
        .submit(RuntimeCommand::AttachWorkEvidence {
            command_id: CommandId::new(),
            project,
            task,
            item,
            expected_work_revision,
            seat,
            artifact,
        })
        .await
        .map(|()| ())
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Keeps the unique public Runtime artifact scope and filesystem safety matrix together."
)]
async fn public_runtime_rejects_unscoped_or_unverified_work_artifacts_without_mutation() {
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    let provider = Arc::new(CountingProvider {
        calls: AtomicUsize::new(0),
    });
    let provider_id = ProviderId::from("qa-work-routing-provider");
    let route_id = RouteId::from("qa-work-routing-route");
    let route = Route::new(
        route_id.clone(),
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
        Store::open(root.path().join("work-routing.sqlite")).unwrap(),
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "QA work-routing provider".into(),
            adapter: provider.clone(),
        }],
        vec![],
    )
    .unwrap();

    let project = ProjectId::new();
    let seat = SeatId::new();
    let mission = MissionId::new();
    let task = TaskId::new();
    let item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Artifact safety project".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Work owner".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "Artifact safety mission".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, Some(mission), None).unwrap(),
                title: "Attach verified evidence".into(),
                outcome: "Only scoped, verified artifacts are recorded".into(),
                done_condition: "Evidence is attached to this work".into(),
                first_obligation: item,
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let before = runtime.work_snapshot(project, task, 16).await.unwrap();

    let stale_bytes = b"valid bytes with a stale revision";
    let stale_artifact = evidence(project, "work/stale-revision.txt", stale_bytes);
    write_artifact(&artifacts, &stale_artifact, stale_bytes);
    assert!(
        attach_evidence(
            &runtime,
            project,
            task,
            item,
            seat,
            before.revision.saturating_sub(1),
            stale_artifact,
        )
        .await
        .is_err()
    );

    let foreign_project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: foreign_project,
            name: "Foreign evidence hint".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    let invalid_task = TaskId::new();
    let invalid_slice_work = runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task: invalid_task,
                scope: Scope::new(project, Some(mission), Some(hull_core::SliceId::new())).unwrap(),
                title: "Invalid slice target".into(),
                outcome: "Must not create out-of-scope work".into(),
                done_condition: "Rejected before persistence".into(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
        })
        .await;
    assert!(invalid_slice_work.is_err());
    assert!(
        runtime
            .work_snapshot(project, invalid_task, 16)
            .await
            .is_err()
    );

    let invalid_scope_generate = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(foreign_project, None, None).unwrap(),
            owner: seat,
            route: route_id,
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
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);

    assert!(
        attach_evidence(
            &runtime,
            foreign_project,
            task,
            item,
            seat,
            before.revision,
            evidence(project, "work/foreign-hint.txt", b"bytes"),
        )
        .await
        .is_err()
    );
    assert!(ProjectRelativePath::new(format!("{project}/../escape.txt")).is_err());

    let invalid_namespace = ArtifactRef {
        path: ProjectRelativePath::new(format!("{}/escape.txt", ProjectId::new())).unwrap(),
        content_hash: ContentHash::sha256(b"bytes"),
        media_type: Some("text/plain".into()),
    };
    assert!(matches!(
        attach_evidence(
            &runtime,
            project,
            task,
            item,
            seat,
            before.revision,
            invalid_namespace,
        )
        .await,
        Err(RuntimeError::ArtifactWrite)
    ));

    let missing = evidence(project, "work/missing.txt", b"not present");
    assert!(matches!(
        attach_evidence(
            &runtime,
            project,
            task,
            item,
            seat,
            before.revision,
            missing,
        )
        .await,
        Err(RuntimeError::ArtifactWrite)
    ));

    let actual_bytes = b"actual bytes differ from the declared hash";
    let hash_mismatch = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/bad-hash.txt")).unwrap(),
        content_hash: ContentHash::sha256(b"different bytes"),
        media_type: Some("text/plain".into()),
    };
    write_artifact(&artifacts, &hash_mismatch, actual_bytes);
    assert!(matches!(
        attach_evidence(
            &runtime,
            project,
            task,
            item,
            seat,
            before.revision,
            hash_mismatch,
        )
        .await,
        Err(RuntimeError::ArtifactWrite)
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside project namespace").unwrap();
        let symlink_artifact = evidence(project, "work/link.txt", b"outside project namespace");
        let link = write_artifact(&artifacts, &symlink_artifact, b"placeholder");
        fs::remove_file(&link).unwrap();
        symlink(&outside, &link).unwrap();
        assert!(matches!(
            attach_evidence(
                &runtime,
                project,
                task,
                item,
                seat,
                before.revision,
                symlink_artifact,
            )
            .await,
            Err(RuntimeError::ArtifactWrite)
        ));
    }

    let after = runtime.work_snapshot(project, task, 16).await.unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.evidence, Vec::new());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
