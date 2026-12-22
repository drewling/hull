use hull_core::{
    ArtifactRef, AttemptId, ContentBlock, ContentHash, CreateWorkInput, Message, ProjectId,
    ProjectRelativePath, Role, RunId, Scope, SeatId, TaskId, TodoItem, TodoItemId, TodoStatus,
    ToolOutcome,
};
use hull_providers::RouteId;
use hull_runtime::{
    DecisionReadContext, DeliverSeatMessageInput, Runtime, RuntimeError, RuntimeStoreErrorKind,
    SeatMessageExecution, ShutdownMode, ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::{NewRun, Store};
use std::{path::Path, sync::Arc};

async fn runtime(
    root: &Path,
    provider: Arc<ScriptedProvider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let (routes, providers) = crate::scripted_registry("fixture", "fixture", "model", provider);
    Runtime::open_with_tools(root, routes, providers, tools, None)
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
                steer_busy: false,
                seat,
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from("fixture"),
                    max_output_tokens: None,
                },
                message: Message::from_text(Role::User, text),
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

fn new_todo_item_arguments(items: &[TodoItem]) -> Vec<serde_json::Value> {
    items
        .iter()
        .map(|item| {
            serde_json::json!({
                "title": item.title,
                "status": item.status,
                "blocked_reason": item.blocked_reason,
            })
        })
        .collect()
}

#[tokio::test]
async fn todo_save_receipt_and_continuation_preserve_authorized_pages_and_cursor_errors() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    let mut items = todo_items(12);
    for item in items.iter_mut().take(3) {
        item.blocked_reason = Some("Waiting".into());
    }
    let save_provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "replace",
                "todo",
                serde_json::json!({"action":"replace","items":new_todo_item_arguments(&items)}),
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
            tool_turn(
                "update",
                "todo",
                serde_json::json!({"action":"update","items":[
                    {"id":first_page.items[0].id,"status":"completed"},
                    {"id":first_page.items[1].id,"blocked_reason":null},
                    {"id":first_page.items[2].id,"title":"Renamed"},
                    {"title":"Last step","status":"pending"}
                ]}),
            ),
            text_turn("read complete"),
        ])
        .with_input_tokens(1),
    );
    let read_runtime = runtime(root.path(), read_provider.clone(), Vec::new()).await;
    read_runtime.pin_project_roots().await.unwrap();
    send(&read_runtime, project, seat, task, "Read the rest").await;
    let read_outcomes = latest_tool_outcomes(&read_provider);
    assert_eq!(read_outcomes.len(), 5);
    let receipt: serde_json::Value = serde_json::from_str(success_text(&read_outcomes[4])).unwrap();
    assert_eq!(receipt["total_items"], 13);
    let changed = read_runtime
        .seat_todo_plan_page_for_user(&context, Some(project), seat, None)
        .await
        .unwrap();
    assert_eq!(changed.items[0].status, TodoStatus::Completed);
    assert_eq!(changed.items[0].title, first_page.items[0].title);
    assert_eq!(changed.items[0].blocked_reason, None);
    assert_eq!(changed.items[1].blocked_reason, None);
    assert_eq!(changed.items[2].blocked_reason.as_deref(), Some("Waiting"));
    assert_eq!(changed.items[2].title, "Renamed");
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
                serde_json::json!({"action":"replace","items":new_todo_item_arguments(&revised_items)}),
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
            }
        })
        .collect();
    let complete_runtime = runtime(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![])),
        Vec::new(),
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
            done_condition: Some("Record a completion".into()),
            owner: worker,
            input: vec![hull_core::Message::from_text(
                hull_core::Role::User,
                "Do the requested work.",
            )],
        })
        .await
        .unwrap();
    let other_project = ProjectId::new();
    let other_root = root.path().join("other-outcomes");
    std::fs::create_dir(&other_root).unwrap();
    complete_runtime
        .create_project(other_project, "Other project".into(), other_root)
        .await
        .unwrap();
    complete_runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
    drop(complete_runtime);
    // This test covers continuation paging, not how a run reaches completion. Seed the
    // historical result through the Store boundary so its nine durable evidence references
    // still exercise both pages after ordinary answers replaced the completion tool.
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let source_run = NewRun {
        id: RunId::new(),
        target: hull_core::RunTarget::Project {
            project,
            task: target_task,
        },
        seat: worker,
        route_id: "fixture".into(),
        model: "model".into(),
    };
    store.begin_run(&source_run).unwrap();
    store
        .finish_run_completing_work(
            source_run.id,
            worker,
            AttemptId::FIRST,
            target_task,
            result.clone(),
            &evidence,
            None,
        )
        .unwrap();
    let first_page = store
        .get_work_outcome_page_for_user(&[project], project, target_task, None)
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
    assert!(
        store
            .get_work_outcome_page_for_user(&[project], project, target_task, Some(forged.clone()))
            .is_err()
    );
    assert!(
        store
            .get_work_outcome_page_for_user(&[project], other_project, target_task, None)
            .is_err()
    );
    drop(store);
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
    let first = &first["outcome"];
    let second = &second["outcome"];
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
async fn project_task_title_reads_a_long_multibyte_title_in_full_for_its_own_project() {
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

    assert_eq!(
        title_runtime
            .project_task_title(project, task)
            .await
            .unwrap(),
        expected
    );

    let other_project = ProjectId::new();
    let other_root = root.path().join("other");
    std::fs::create_dir(&other_root).unwrap();
    title_runtime
        .create_project(other_project, "Other project".into(), other_root)
        .await
        .unwrap();
    assert!(matches!(
        title_runtime.project_task_title(other_project, task).await,
        Err(RuntimeError::Store(failure)) if failure.direct_kind() == hull_runtime::RuntimeStoreErrorKind::ProjectNotFound
    ));
    title_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
