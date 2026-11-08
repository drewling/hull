use super::*;

fn start_test_run(
    store: &Store,
    project: ProjectId,
    task: TaskId,
    owner: SeatId,
) -> (RunId, AttemptId) {
    let run = RunId::new();
    let attempt = AttemptId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("task.md").unwrap(),
        ContentHash::sha256(b"test task"),
    );
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            owner,
            vec![source_revision.clone()],
        ))
        .unwrap();
    store
        .start_attempt(
            run,
            attempt,
            AttemptRouteSnapshot {
                provider: "scripted".into(),
                route: "scripted-route".into(),
                model: "test-model".into(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    (run, attempt)
}

fn result_call(task: TaskId) -> ToolCall {
    ToolCall::new(
        ToolCallId::new(),
        "project.read_task_result",
        serde_json::json!({"task_id": task.to_string()}),
    )
    .unwrap()
}

fn result_json(outcome: ToolOutcome) -> serde_json::Value {
    let ToolOutcome::Success { content } = outcome else {
        panic!("the designated Lead should read the task result: {outcome:?}");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("the task result should be one JSON text block");
    };
    serde_json::from_str(text).unwrap()
}

struct TaskResultFixture {
    project: ProjectId,
    lead: SeatId,
    worker: SeatId,
    completed_task: TaskId,
    running_task: TaskId,
    failed_task: TaskId,
    queued_task: TaskId,
    lead_run: RunId,
    completed_run: RunId,
    running_run: RunId,
    failed_run: RunId,
}

fn seed_completed_result(store: &Store, project: ProjectId, task: TaskId, worker: SeatId) -> RunId {
    let (run, attempt) = start_test_run(store, project, task, worker);
    let call_id = ToolCallId::new();
    for message in [
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(
                ToolCall::new(
                    call_id,
                    "project.shell",
                    serde_json::json!({"action": "run", "command": "printf large output"}),
                )
                .unwrap(),
            )],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                call_id,
                None,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: format!("stdout:\n{}\nstderr:\n", "x".repeat(64 * 1024)),
                    }],
                },
            ))],
        ),
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "short complete answer".into(),
            }],
        ),
    ] {
        store.append_transcript(run, attempt, message).unwrap();
    }
    assert!(
        serde_json::to_vec(&store.transcripts_for_run(run).unwrap()[1].message)
            .unwrap()
            .len()
            > 64 * 1024
    );
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            AttemptState::Completed,
            worker,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, RunState::Completed, worker)
        .unwrap();
    run
}

fn seed_task_result_fixture(root: &std::path::Path) -> TaskResultFixture {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let worker = SeatId::new();
    let completed_task = TaskId::new();
    let running_task = TaskId::new();
    let failed_task = TaskId::new();
    let queued_task = TaskId::new();
    let lead_task = TaskId::new();
    store
        .create_project(CommandId::new(), project, "Task result visibility")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    store
        .create_seat(CommandId::new(), project, worker, "Worker", "worker")
        .unwrap();
    for (task, title, owner) in [
        (completed_task, "Completed worker task", worker),
        (running_task, "Running worker task", worker),
        (failed_task, "Failed worker task", worker),
        (queued_task, "Queued worker task", worker),
        (lead_task, "Lead lookup task", lead),
    ] {
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                title,
                QueueItemId::new(),
                owner,
            )
            .unwrap();
    }

    let (lead_run, _) = start_test_run(&store, project, lead_task, lead);
    let completed_run = seed_completed_result(&store, project, completed_task, worker);
    let (running_run, _) = start_test_run(&store, project, running_task, worker);
    let (failed_run, failed_attempt) = start_test_run(&store, project, failed_task, worker);
    store
        .transition_attempt(
            CommandId::new(),
            failed_run,
            failed_attempt,
            AttemptState::Failed,
            worker,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), failed_run, RunState::Failed, worker)
        .unwrap();
    drop(store);
    TaskResultFixture {
        project,
        lead,
        worker,
        completed_task,
        running_task,
        failed_task,
        queued_task,
        lead_run,
        completed_run,
        running_run,
        failed_run,
    }
}

#[tokio::test]
async fn lead_reads_completed_result_after_large_tool_message_and_sees_running_state() {
    let root = tempfile::tempdir().unwrap();
    let fixture = seed_task_result_fixture(root.path());
    let runtime = test_runtime(root.path());
    let completed = result_json(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.lead,
            fixture.lead_run,
            &result_call(fixture.completed_task),
            CancellationToken::new(),
        )
        .await,
    );
    assert_eq!(completed["run"], fixture.completed_run.to_string());
    assert_eq!(completed["run_state"], "completed");
    assert_eq!(completed["result"], "short complete answer");

    let running = result_json(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.lead,
            fixture.lead_run,
            &result_call(fixture.running_task),
            CancellationToken::new(),
        )
        .await,
    );
    assert_eq!(running["run"], fixture.running_run.to_string());
    assert_eq!(running["run_state"], "running");
    assert!(matches!(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.worker,
            fixture.running_run,
            &result_call(fixture.running_task),
            CancellationToken::new(),
        )
        .await,
        ToolOutcome::Error { code, .. } if code == "not_authorized_as_lead"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_task_result_guides_lead_to_check_active_work_before_reassigning() {
    let root = tempfile::tempdir().unwrap();
    let fixture = seed_task_result_fixture(root.path());
    let runtime = test_runtime(root.path());
    let failed = result_json(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.lead,
            fixture.lead_run,
            &result_call(fixture.failed_task),
            CancellationToken::new(),
        )
        .await,
    );

    assert_eq!(failed["run"], fixture.failed_run.to_string());
    assert_eq!(failed["run_state"], "failed");
    assert!(failed["result"].is_null());
    assert!(
        failed["guidance"].as_str().unwrap().contains(
            "Check project.list_active_work before deciding whether to retry or reassign"
        )
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn queued_task_result_guides_lead_without_mislabeling_unknown_tasks() {
    let root = tempfile::tempdir().unwrap();
    let fixture = seed_task_result_fixture(root.path());
    let runtime = test_runtime(root.path());
    let queued = result_json(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.lead,
            fixture.lead_run,
            &result_call(fixture.queued_task),
            CancellationToken::new(),
        )
        .await,
    );

    assert_eq!(queued["task"], fixture.queued_task.to_string());
    assert!(queued["run"].is_null());
    assert_eq!(queued["run_state"], "queued");
    assert!(queued["result"].is_null());
    assert!(queued["guidance"].as_str().unwrap().contains(
        "Check project.list_active_work, then read this task result again after the work starts"
    ));
    assert!(matches!(
        crate::team_composition::read_project_task_result(
            &runtime,
            fixture.project,
            fixture.lead,
            fixture.lead_run,
            &result_call(TaskId::new()),
            CancellationToken::new(),
        )
        .await,
        ToolOutcome::Error { code, .. } if code == "task_result_unavailable"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
