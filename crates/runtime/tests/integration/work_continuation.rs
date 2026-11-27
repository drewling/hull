use hull_core::{
    ArtifactRef, ContentBlock, ContentHash, CreateWorkInput, Message, MessageId, ProjectId,
    ProjectRelativePath, Role, RunId, Scope, SeatId, TaskId, TodoItem, TodoItemId, TodoStatus,
    ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, DeliverSeatMessageInput, ProviderRegistration, Runtime, RuntimeError,
    RuntimeStoreErrorKind, SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::StoreError;
use std::{path::Path, sync::Arc};

async fn runtime(
    root: &Path,
    provider: Arc<ScriptedProvider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let provider_id = ProviderId::from("fixture");
    Runtime::open_with_tools(
        root,
        vec![Route::new(
            RouteId::from("fixture"),
            provider_id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "fixture".into(),
            adapter: provider,
        }],
        tools,
        None,
    )
    .await
    .unwrap()
}

async fn create_project_and_task(
    runtime: &Runtime,
    root: &Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    runtime
        .create_project(project, "Continuation test".into(), root.to_path_buf())
        .await
        .unwrap();
    create_seat_and_task(runtime, project, seat, task).await;
}

async fn create_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .unwrap();
}

async fn create_seat_and_task(runtime: &Runtime, project: ProjectId, seat: SeatId, task: TaskId) {
    create_seat(runtime, project, seat).await;
    runtime
        .create_task(project, task, "Work".into(), seat)
        .await
        .unwrap();
}

async fn send(runtime: &Runtime, project: ProjectId, seat: SeatId, task: TaskId, text: &str) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat,
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from("fixture"),
                    max_output_tokens: None,
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: text.into() }],
                ),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

fn latest_tool_outcomes(provider: &ScriptedProvider) -> Vec<ToolOutcome> {
    provider.requests(|requests| {
        requests
            .last()
            .map(|request| {
                request
                    .messages
                    .iter()
                    .flat_map(Message::content)
                    .filter_map(|block| match block {
                        ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn success_text(outcome: &ToolOutcome) -> &str {
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected successful tool output, got {outcome:?}");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected one text block");
    };
    text
}

fn todo_items(count: usize) -> Vec<TodoItem> {
    (0..count)
        .map(|index| TodoItem {
            id: TodoItemId::new(),
            title: format!("Step {index}"),
            status: if index == 0 {
                TodoStatus::InProgress
            } else {
                TodoStatus::Pending
            },
            blocked_reason: None,
        })
        .collect()
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "This public Runtime acceptance test covers todo save receipts, bounded continuation, and authorization errors end to end."
)]
async fn todo_save_receipt_and_continuation_preserve_authorized_pages_and_cursor_errors() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let items = todo_items(12);
    let save_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "replace",
                "todo",
                serde_json::json!({"action":"replace","expected_revision":0,"items":items.clone()}),
            ),
            text_turn("saved"),
        ])
        .with_input_tokens(1),
    );
    let save_runtime = runtime(root.path(), save_provider.clone(), Vec::new()).await;
    create_project_and_task(&save_runtime, root.path(), project, seat, task).await;
    save_runtime.pin_project_roots().await.unwrap();
    send(&save_runtime, project, seat, task, "Save my plan").await;

    let save_outcomes = latest_tool_outcomes(&save_provider);
    assert_eq!(save_outcomes.len(), 1);
    let receipt: serde_json::Value = serde_json::from_str(success_text(&save_outcomes[0])).unwrap();
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["total_items"], 12);
    assert_eq!(receipt["revision"], 1);
    assert!(receipt.get("items").is_none());
    assert!(!success_text(&save_outcomes[0]).contains("Step 0"));

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let first_page = save_runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(first_page.items.len(), 8);
    assert_eq!(first_page.total_items, 12);
    let cursor = first_page
        .next_cursor
        .clone()
        .expect("remaining todo items");
    assert_eq!(cursor.offset, 8);
    assert_eq!(cursor.revision, 1);
    save_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(save_runtime);

    let mut invalid_cursor = cursor.clone();
    invalid_cursor.offset = 0;
    let read_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn("first-page", "todo", serde_json::json!({"action":"read"})),
            tool_turn(
                "next-page",
                "todo",
                serde_json::json!({"action":"read","cursor":cursor.clone()}),
            ),
            tool_turn(
                "invalid-page",
                "todo",
                serde_json::json!({"action":"read","cursor":invalid_cursor}),
            ),
            text_turn("read complete"),
        ])
        .with_input_tokens(1),
    );
    let read_runtime = runtime(root.path(), read_provider.clone(), Vec::new()).await;
    read_runtime.pin_project_roots().await.unwrap();
    send(&read_runtime, project, seat, task, "Read the rest").await;
    let read_outcomes = latest_tool_outcomes(&read_provider);
    assert_eq!(read_outcomes.len(), 4);
    let prior_receipt = read_outcomes
        .first()
        .expect("saved receipt remains in transcript");
    let prior_receipt: serde_json::Value =
        serde_json::from_str(success_text(prior_receipt)).unwrap();
    assert_eq!(prior_receipt["saved"], true);
    let first_page_outcome = read_outcomes.get(1).expect("first todo page");
    let second_page_outcome = read_outcomes.get(2).expect("second todo page");
    let first: serde_json::Value = serde_json::from_str(success_text(first_page_outcome)).unwrap();
    let second: serde_json::Value =
        serde_json::from_str(success_text(second_page_outcome)).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 8);
    assert_eq!(first["next_cursor"]["offset"], 8);
    assert_eq!(second["items"].as_array().unwrap().len(), 4);
    assert!(second["next_cursor"].is_null());
    assert!(matches!(
        read_outcomes.get(3),
        Some(ToolOutcome::Error { code, message })
            if code == "invalid_cursor"
                && message == "The todo cursor is invalid or belongs to another plan."
    ));
    read_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(read_runtime);

    let mut revised_items = items;
    revised_items.first_mut().expect("first todo item").title = "Step 0 revised".into();
    let revise_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "revise",
                "todo",
                serde_json::json!({"action":"replace","expected_revision":1,"items":revised_items}),
            ),
            text_turn("revised"),
        ])
        .with_input_tokens(1),
    );
    let revise_runtime = runtime(root.path(), revise_provider, Vec::new()).await;
    revise_runtime.pin_project_roots().await.unwrap();
    send(&revise_runtime, project, seat, task, "Update my plan").await;

    let stale = revise_runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, Some(cursor.clone()))
        .await;
    let Err(error) = stale else {
        panic!("a prior plan revision must reject its continuation cursor");
    };
    assert_eq!(
        error.store_error_kind(),
        Some(RuntimeStoreErrorKind::RevisionConflict)
    );
    let mut wrong_scope = cursor;
    wrong_scope.project = Some(ProjectId::new());
    let wrong = revise_runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, Some(wrong_scope))
        .await;
    let Err(error) = wrong else {
        panic!("a cursor from another project must be rejected");
    };
    assert_eq!(
        error.store_error_kind(),
        Some(RuntimeStoreErrorKind::InvalidContinuationCursor)
    );
    let unrelated = DecisionReadContext::for_local_user(vec![ProjectId::new()]).unwrap();
    let unauthorized = revise_runtime
        .seat_todo_plan_page_for_user(&unrelated, Some(project), seat, None)
        .await;
    assert!(matches!(
        unauthorized,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::TodoNotAuthorized
    ));
    revise_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "This public tool acceptance test verifies text and evidence continuation, run-owner scope, and forged-cursor rejection."
)]
async fn work_outcome_tool_pages_maximum_text_and_evidence_with_run_owner_scope() {
    let root = tempfile::tempdir().unwrap();
    let (project, worker, reader) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let (target_task, reader_task) = (TaskId::new(), TaskId::new());
    let result = "é".repeat(4_096);
    let evidence: Vec<_> = (0..9)
        .map(|index| {
            let bytes = format!("evidence-{index}").into_bytes();
            let path = ProjectRelativePath::new(format!("{project}/evidence-{index}.txt")).unwrap();
            let absolute = root.path().join("artifacts").join(path.as_str());
            std::fs::create_dir_all(absolute.parent().unwrap()).unwrap();
            std::fs::write(&absolute, &bytes).unwrap();
            ArtifactRef {
                path,
                content_hash: ContentHash::sha256(&bytes),
                media_type: Some("text/plain".into()),
                integrity_commitment: None,
            }
        })
        .collect();
    let complete_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "complete",
                "project.complete_work",
                serde_json::json!({"result":result.clone(),"evidence":evidence}),
            ),
            text_turn("completion recorded"),
        ])
        .with_input_tokens(1),
    );
    let complete_runtime = runtime(
        root.path(),
        complete_provider.clone(),
        vec![ToolRegistration::project_complete_work(project)],
    )
    .await;
    complete_runtime
        .create_project(
            project,
            "Outcome continuation".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    create_seat(&complete_runtime, project, worker).await;
    create_seat_and_task(&complete_runtime, project, reader, reader_task).await;
    complete_runtime
        .create_work(CreateWorkInput {
            task: target_task,
            scope: Scope::of_project(project),
            title: "Recorded result".into(),
            outcome: "Persist the result".into(),
            done_condition: "Record a completion".into(),
            owner: worker,
        })
        .await
        .unwrap();
    complete_runtime.pin_project_roots().await.unwrap();
    send(
        &complete_runtime,
        project,
        worker,
        target_task,
        "Record the result",
    )
    .await;
    let first_page = complete_runtime
        .work_outcome_page(project, target_task, None)
        .await
        .unwrap()
        .expect("completion outcome exists");
    let cursor = first_page.next_cursor.expect("more evidence");
    let forged = {
        let mut cursor = cursor.clone();
        cursor.project = ProjectId::new();
        cursor
    };
    let invalid_offsets = {
        let mut cursor = cursor.clone();
        cursor.evidence_offset = 1;
        cursor
    };
    assert!(matches!(
        complete_runtime
            .work_outcome_page(project, target_task, Some(forged.clone()))
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
    let other_project = ProjectId::new();
    let other_root = root.path().join("other-outcomes");
    std::fs::create_dir(&other_root).unwrap();
    complete_runtime
        .create_project(other_project, "Other project".into(), other_root)
        .await
        .unwrap();
    assert!(matches!(
        complete_runtime
            .work_outcome_page(other_project, target_task, None)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    complete_runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
    drop(complete_runtime);
    let completion_outcomes = latest_tool_outcomes(&complete_provider);
    assert_eq!(
        completion_outcomes.len(),
        1,
        "completion tool outcomes: {completion_outcomes:?}"
    );
    assert!(
        matches!(completion_outcomes[0], ToolOutcome::Success { .. }),
        "completion tool outcome: {:?}",
        completion_outcomes[0]
    );

    let read_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "first-page",
                "project.read_work_outcome",
                serde_json::json!({"task_id":target_task}),
            ),
            tool_turn(
                "next-page",
                "project.read_work_outcome",
                serde_json::json!({"task_id":target_task,"cursor":cursor}),
            ),
            tool_turn(
                "invalid-offsets",
                "project.read_work_outcome",
                serde_json::json!({"task_id":target_task,"cursor":invalid_offsets}),
            ),
            tool_turn(
                "wrong-project",
                "project.read_work_outcome",
                serde_json::json!({"task_id":target_task,"cursor":forged}),
            ),
            text_turn("read complete"),
        ])
        .with_input_tokens(1),
    );
    let read_runtime = runtime(
        root.path(),
        read_provider.clone(),
        vec![ToolRegistration::project_read_work_outcome(project)],
    )
    .await;
    read_runtime.pin_project_roots().await.unwrap();
    send(
        &read_runtime,
        project,
        reader,
        reader_task,
        "Read the outcome",
    )
    .await;

    let outcomes = latest_tool_outcomes(&read_provider);
    assert_eq!(outcomes.len(), 4);
    let first: serde_json::Value = serde_json::from_str(success_text(&outcomes[0])).unwrap();
    let second: serde_json::Value = serde_json::from_str(success_text(&outcomes[1])).unwrap();
    assert_eq!(first["source_task"], target_task.to_string());
    assert_eq!(first["text_offset"], 0);
    assert_eq!(first["evidence_offset"], 0);
    assert_eq!(first["evidence"].as_array().unwrap().len(), 8);
    assert_eq!(first["evidence_has_more"], true);
    assert_eq!(first["text_has_more"], false);
    assert_eq!(first["total_text_bytes"], 8_192);
    assert_eq!(first["text"].as_str().unwrap().len(), 8_192);
    assert_eq!(second["text"], "");
    assert_eq!(second["text_has_more"], false);
    assert_eq!(second["text_offset"], 8_192);
    assert_eq!(second["evidence_offset"], 8);
    assert_eq!(second["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(second["evidence_has_more"], false);
    assert_eq!(second["next_cursor"], serde_json::Value::Null);
    assert_eq!(
        format!(
            "{}{}",
            first["text"].as_str().unwrap(),
            second["text"].as_str().unwrap()
        ),
        result
    );
    assert!(matches!(
        outcomes.get(2),
        Some(ToolOutcome::Error { code, message })
            if code == "invalid_cursor"
                && message == "The work outcome cursor is invalid or belongs to another outcome revision."
    ));
    assert!(matches!(
        outcomes.get(3),
        Some(ToolOutcome::Error { code, message })
            if code == "invalid_cursor"
                && message == "Use the work outcome cursor with its original project and task."
    ));
    read_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_title_pages_are_authorized_and_do_not_split_utf8() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let expected = format!("A🧵{}", "title-".repeat(2_500));
    let title_runtime = runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        Vec::new(),
    )
    .await;
    title_runtime
        .create_project(
            project,
            "Title continuation".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    create_seat(&title_runtime, project, seat).await;
    title_runtime
        .create_task(project, task, expected.clone(), seat)
        .await
        .unwrap();

    let first = title_runtime
        .project_task_title_page(project, task, None)
        .await
        .unwrap();
    assert_eq!(first.byte_offset, 0);
    assert!(first.has_more);
    let cursor = first.next_cursor.clone().expect("remaining title bytes");
    assert_eq!(
        cursor.byte_offset,
        u64::try_from(first.title.len()).unwrap()
    );
    let second = title_runtime
        .project_task_title_page(project, task, Some(cursor.clone()))
        .await
        .unwrap();
    assert!(!second.has_more);
    assert!(second.next_cursor.is_none());
    assert_eq!(format!("{}{}", first.title, second.title), expected);

    let other_project = ProjectId::new();
    let other_root = root.path().join("other");
    std::fs::create_dir(&other_root).unwrap();
    title_runtime
        .create_project(other_project, "Other project".into(), other_root)
        .await
        .unwrap();
    assert!(matches!(
        title_runtime
            .project_task_title_page(other_project, task, None)
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    assert!(matches!(
        title_runtime
            .project_task_title_page(other_project, task, Some(cursor))
            .await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::InvalidContinuationCursor
    ));
    title_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn runtime_store_error_kind_distinguishes_cursor_and_revision_failures() {
    let invalid = RuntimeError::from(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor));
    let wrapped = RuntimeError::from(StoreError::caused(
        StoreError::Read(hull_store::ReadErrorKind::InvalidCursor),
        std::io::Error::other("cursor context"),
    ));
    let revision = RuntimeError::from(StoreError::Command(
        hull_store::CommandErrorKind::RevisionConflict,
    ));
    assert_eq!(
        wrapped.store_error_kind(),
        Some(RuntimeStoreErrorKind::InvalidContinuationCursor)
    );
    assert_eq!(
        invalid.store_error_kind(),
        Some(RuntimeStoreErrorKind::InvalidContinuationCursor)
    );
    assert_eq!(
        revision.store_error_kind(),
        Some(RuntimeStoreErrorKind::RevisionConflict)
    );
}
