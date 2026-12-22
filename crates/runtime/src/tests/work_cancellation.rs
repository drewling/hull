use super::*;
use hull_core::{ArtifactRef, ProjectRelativePath};

#[tokio::test]
async fn cancellation_tool_records_work_without_closing_assignment_or_stopping_run() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/cancellation.txt")).unwrap(),
        content_hash: ContentHash::sha256(b"source unavailable"),
        media_type: Some("text/plain".into()),
    };
    let evidence_path = root.path().join("artifacts").join(evidence.path.as_str());
    std::fs::create_dir_all(evidence_path.parent().unwrap()).unwrap();
    std::fs::write(evidence_path, b"source unavailable").unwrap();
    let arguments = serde_json::json!({
        "reason": "The source material is no longer available",
        "evidence": [evidence]
    });
    let provider = tool_then_done("project.cancel_work", arguments);
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![ToolRegistration::project_cancel_work(project)],
    );
    runtime
        .create_project(
            project,
            "Cancellation tool".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Canceled task".into(),
            outcome: "A durable cancellation reason".into(),
            done_condition: Some("Declare the cancellation".into()),
            owner: seat,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Do the requested work.",
            )],
        })
        .await
        .unwrap();

    run_task(&runtime, run, project, task, seat, "Cancel this work", 64)
        .await
        .unwrap();

    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let cancellation = snapshot.cancellation.clone().unwrap();
    assert_eq!(
        cancellation.reason,
        "The source material is no longer available"
    );
    assert_eq!(cancellation.evidence, vec![evidence.clone()]);
    assert_eq!(snapshot.evidence[0].artifact, evidence);
    assert!(snapshot.completion.is_none());
    assert_eq!(snapshot.state, hull_core::TaskState::Cancelled);
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.cancellation, Some(cancellation));
    assert_eq!(reopened.state, hull_core::TaskState::Cancelled);
}
