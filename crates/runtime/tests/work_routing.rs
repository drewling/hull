use hull_core::{
    Actor, ArtifactRef, CommandId, ContentHash, ProjectId, ProjectRelativePath, QueueItemId, Scope,
    SeatId, TaskId,
};
use hull_runtime::{Runtime, RuntimeCommand, RuntimeError, ShutdownMode};
use hull_store::{CreateWorkInput, QueueItemState, Store};
use std::fs;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One public acceptance journey checks artifact safety, completion, authority, and persistence."
)]
async fn work_completion_verifies_evidence_and_persists_user_acceptance() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("hull.sqlite");
    let artifacts = root.path().join("artifacts");
    fs::create_dir_all(&artifacts).unwrap();
    let runtime = Runtime::new(
        Store::open(&database).unwrap(),
        &artifacts,
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let item = QueueItemId::new();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Evidence acceptance".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Produce verified evidence".into(),
                outcome: "A persisted result".into(),
                done_condition: "The user accepts the evidence".into(),
                first_obligation: item,
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let foreign_project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project: foreign_project,
            name: "Foreign evidence scope".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();

    let relative = format!("{project}/work/result.txt");
    let path = artifacts.join(&relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = b"verified work result";
    fs::write(&path, bytes).unwrap();
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(relative).unwrap(),
        content_hash: ContentHash::sha256(bytes),
        media_type: Some("text/plain".into()),
    };
    let bad_hash = ArtifactRef {
        content_hash: ContentHash::sha256(b"different bytes"),
        ..artifact.clone()
    };
    let complete = |evidence| RuntimeCommand::CompleteWorkWithEvidence {
        command_id: CommandId::new(),
        project,
        task,
        item,
        expected_work_revision: 1,
        seat,
        evidence,
    };
    assert!(matches!(
        runtime.submit(complete(vec![bad_hash])).await,
        Err(RuntimeError::ArtifactWrite)
    ));
    let missing = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/missing.txt")).unwrap(),
        content_hash: ContentHash::sha256(b"missing artifact"),
        media_type: Some("text/plain".into()),
    };
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project,
                task,
                item,
                expected_work_revision: 1,
                seat,
                artifact: missing,
            })
            .await,
        Err(RuntimeError::ArtifactWrite)
    ));
    assert!(
        runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project,
                task,
                item,
                expected_work_revision: 0,
                seat,
                artifact: artifact.clone(),
            })
            .await
            .is_err(),
        "stale evidence writes are rejected"
    );
    assert!(
        runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project: foreign_project,
                task,
                item,
                expected_work_revision: 1,
                seat,
                artifact: artifact.clone(),
            })
            .await
            .is_err(),
        "a foreign project cannot attach evidence to this task"
    );
    let foreign_artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{foreign_project}/work/foreign.txt")).unwrap(),
        content_hash: ContentHash::sha256(b"foreign namespace"),
        media_type: Some("text/plain".into()),
    };
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::AttachWorkEvidence {
                command_id: CommandId::new(),
                project,
                task,
                item,
                expected_work_revision: 1,
                seat,
                artifact: foreign_artifact,
            })
            .await,
        Err(RuntimeError::ArtifactWrite)
    ));
    assert!(ProjectRelativePath::new(format!("{project}/../escape.txt")).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside artifact root").unwrap();
        let linked = ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work/link.txt")).unwrap(),
            content_hash: ContentHash::sha256(b"outside artifact root"),
            media_type: Some("text/plain".into()),
        };
        let link = artifacts.join(linked.path.as_str());
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(outside, link).unwrap();
        assert!(matches!(
            runtime
                .submit(RuntimeCommand::AttachWorkEvidence {
                    command_id: CommandId::new(),
                    project,
                    task,
                    item,
                    expected_work_revision: 1,
                    seat,
                    artifact: linked,
                })
                .await,
            Err(RuntimeError::ArtifactWrite)
        ));
    }
    let unchanged = runtime.work_snapshot(project, task, 8).await.unwrap();
    assert_eq!(unchanged.revision, 1);
    assert!(unchanged.evidence.is_empty());

    runtime
        .submit(complete(vec![artifact.clone()]))
        .await
        .unwrap();
    let completed = runtime.work_snapshot(project, task, 8).await.unwrap();
    assert_eq!(completed.evidence.len(), 1);
    assert_eq!(completed.obligations[0].state, QueueItemState::Completed);

    assert!(
        runtime
            .submit(RuntimeCommand::AcceptWork {
                command_id: CommandId::new(),
                task,
                actor: Actor::Seat(seat),
                expected_work_revision: completed.revision,
                evidence: vec![artifact.clone()],
            })
            .await
            .is_err()
    );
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = Runtime::new(
        Store::open(database).unwrap(),
        &artifacts,
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let accepted = reopened.work_snapshot(project, task, 8).await.unwrap();
    assert!(accepted.acceptance.is_some());
    assert_eq!(accepted.evidence.len(), 1);
    assert_eq!(accepted.obligations[0].state, QueueItemState::Completed);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
