use hull_core::{
    CreateWorkInput, Message, ProjectId, ProjectRelativePath, Role, RunId, Scope, SeatId, TaskId,
    WorkEvidenceArtifactSelection,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    ProviderRegistration, Runtime, RuntimeError, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;
use std::sync::Arc;

#[tokio::test]
async fn ordinary_final_answer_is_delivered_and_keeps_transcript_evidence() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let runtime = fixture(
        &root,
        project,
        seat,
        task,
        Arc::new(ScriptedProvider::new(vec![text_turn(
            "Finished the report",
        )])),
    )
    .await;
    run_task(&runtime, project, seat, task, run).await.unwrap();
    assert!(
        runtime
            .project_completed_work_page(project, 0)
            .await
            .unwrap()
            .items
            .iter()
            .any(|item| item.task == task)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let snapshot = Store::open(root.path().join("hull.sqlite"))
        .unwrap()
        .work_snapshot(project, task, 100)
        .unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Completed);
    assert_eq!(snapshot.evidence.len(), 1);
}

#[tokio::test]
async fn ordinary_final_answer_keeps_a_file_deliverable_path_and_its_path_context_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let relative_path = "deliverables/diagram.png";
    let final_answer = format!("Created the diagram at {relative_path}.");
    let deliverable = root.path().join(relative_path);
    std::fs::create_dir_all(deliverable.parent().unwrap()).unwrap();
    std::fs::write(
        &deliverable,
        b"not an image fixture; the path is the deliverable reference",
    )
    .unwrap();
    let runtime = fixture(
        &root,
        project,
        seat,
        task,
        Arc::new(ScriptedProvider::new(vec![text_turn(&final_answer)])),
    )
    .await;
    run_task(&runtime, project, seat, task, run).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let page = Store::open(root.path().join("hull.sqlite"))
        .unwrap()
        .project_completed_work(Scope::of_project(project), 0)
        .unwrap();
    let item = page.items.iter().find(|item| item.task == task).unwrap();
    assert!(
        item.result_preview
            .as_deref()
            .is_some_and(|result| result.contains(relative_path))
    );
    let context = item.path_context.as_ref().expect("delivered path context");
    assert_eq!(
        context.folders.resolve(
            &context.working_directory,
            std::path::Path::new(relative_path)
        ),
        deliverable
    );
}

#[tokio::test]
async fn ordinary_final_evidence_rejects_a_changed_artifact() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let final_answer = "Completed the research.";
    let runtime = fixture(
        &root,
        project,
        seat,
        task,
        Arc::new(ScriptedProvider::new(vec![text_turn(final_answer)])),
    )
    .await;
    run_task(&runtime, project, seat, task, run).await.unwrap();
    let outcome = runtime
        .work_outcome_page(project, task, None)
        .await
        .unwrap()
        .unwrap();
    let artifact = outcome.evidence[0].clone();
    let selection = WorkEvidenceArtifactSelection {
        project,
        task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    let (_, shown, bytes) = runtime
        .work_evidence_file(project, selection)
        .await
        .unwrap();
    assert_eq!(shown.media_type.as_deref(), Some("text/markdown"));
    assert_eq!(bytes, final_answer.as_bytes());
    std::fs::write(
        root.path().join("artifacts").join(artifact.path.as_str()),
        b"tampered",
    )
    .unwrap();
    assert!(matches!(
        runtime.work_evidence_file(project, selection).await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn ordinary_final_evidence_rejects_a_symlinked_reference() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let runtime = fixture(
        &root,
        project,
        seat,
        task,
        Arc::new(ScriptedProvider::new(vec![text_turn("Completed.")])),
    )
    .await;
    run_task(&runtime, project, seat, task, run).await.unwrap();
    let outcome = runtime
        .work_outcome_page(project, task, None)
        .await
        .unwrap()
        .unwrap();
    let mut artifact = outcome.evidence[0].clone();
    let bytes = std::fs::read(root.path().join("artifacts").join(artifact.path.as_str())).unwrap();
    let outside = root.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("evidence.json"), bytes).unwrap();
    let evidence_dir = root
        .path()
        .join("artifacts")
        .join(project.to_string())
        .join("work-evidence");
    std::os::unix::fs::symlink(&outside, evidence_dir.join("linked")).unwrap();
    artifact.path =
        ProjectRelativePath::new(format!("{project}/work-evidence/linked/evidence.json")).unwrap();
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection.execute(
        "UPDATE task_outcome_evidence SET artifact_json=?1 WHERE task_id=?2 AND kind='completion' AND ordinal=0",
        rusqlite::params![serde_json::to_string(&artifact).unwrap(), task.to_string()],
    ).unwrap();
    let selection = WorkEvidenceArtifactSelection {
        project,
        task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    assert!(matches!(
        runtime.work_evidence_file(project, selection).await,
        Err(RuntimeError::WorkEvidenceArtifactRead)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn blank_final_answer_fails_without_completing_work() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, run) = (ProjectId::new(), SeatId::new(), TaskId::new(), RunId::new());
    let runtime = fixture(
        &root,
        project,
        seat,
        task,
        Arc::new(ScriptedProvider::new(vec![
            text_turn(" "),
            text_turn(" "),
            text_turn("Report ready"),
        ])),
    )
    .await;
    assert!(matches!(
        run_task(&runtime, project, seat, task, run).await,
        Err(RuntimeError::EmptyResponse)
    ));
    let snapshot = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(snapshot.state, hull_core::TaskState::Cancelled);
    assert!(snapshot.completion.is_none());
    run_task(&runtime, project, seat, task, RunId::new())
        .await
        .unwrap();
    let retried = runtime.work_snapshot(project, task, 100).await.unwrap();
    assert_eq!(retried.state, hull_core::TaskState::Completed);
    assert_eq!(retried.completion.unwrap().result, "Report ready");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn fixture(
    root: &tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    provider: Arc<ScriptedProvider>,
) -> Runtime {
    let route = RouteId::from("primary");
    let provider_id = ProviderId::from("primary");
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider,
        }],
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(route),
            configured_routes: vec![RouteId::from("primary")],
            ..Default::default()
        })
        .unwrap();
    runtime
        .create_project(project, "Team".into(), root.path().into())
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_user_requested_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Report".into(),
            outcome: "Write the report".into(),
            done_condition: Some("Report completed".into()),
            owner: seat,
            input: vec![Message::from_text(Role::User, "Write the report")],
        })
        .await
        .unwrap();
    runtime
}

async fn run_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> Result<(), RuntimeError> {
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                steer_busy: false,
                seat,
                message: Message::from_text(Role::User, "Write the report"),
                execution: SeatMessageExecution {
                    run,
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from("primary"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await?
        .wait_for_completion()
        .await
}
