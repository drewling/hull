use hull_core::{
    ContentBlock, Message, MessageId, ProjectId, Role, RunId, Scope, SeatId, TaskId, ToolOutcome,
};
use hull_providers::{Provider, ProviderError, ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_calls_turn},
};
use std::{fs, sync::Arc};
use tokio::sync::Notify;

mod host;
mod provider;
use provider::{CursorTampering, TaskResultPageHarness, changed_cursor};

#[derive(Clone, Copy)]
struct Target {
    project: ProjectId,
    task: TaskId,
    message: MessageId,
}

async fn runtime(
    root: &std::path::Path,
    project: ProjectId,
    provider: Arc<dyn Provider>,
) -> Runtime {
    let id = ProviderId::from("fixture");
    Runtime::open_with_tools(
        root,
        vec![Route::new(
            RouteId::from("fixture"),
            id.clone(),
            "https://example.invalid",
            "model",
            None,
        )],
        vec![ProviderRegistration {
            id,
            name: "fixture".into(),
            adapter: provider,
        }],
        vec![ToolRegistration::project_read_task_result(project)],
        None,
    )
    .await
    .unwrap()
}

async fn send(runtime: &Runtime, project: ProjectId, work: (SeatId, TaskId, RunId), text: &str) {
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: work.0,
                execution: SeatMessageExecution {
                    run: work.2,
                    work: Some((Scope::of_project(project), work.1)),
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

fn pages(text: &str) -> Vec<&str> {
    let mut output = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = text.len().min(start + 8192);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        output.push(&text[start..end]);
        start = end;
    }
    output
}

async fn setup(root: &std::path::Path, result: &str) -> (Target, SeatId, SeatId, TaskId) {
    let (project, worker, lead) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let (worker_task, lead_task, worker_run) = (TaskId::new(), TaskId::new(), RunId::new());
    let first = runtime(
        root,
        project,
        Arc::new(ScriptedProvider::new(vec![text_turn(result)]).with_input_tokens(1)),
    )
    .await;
    first
        .create_project(project, "Project".into(), root.to_path_buf())
        .await
        .unwrap();
    create_seats(&first, project, [(worker, worker_task), (lead, lead_task)]).await;
    send(
        &first,
        project,
        (worker, worker_task, worker_run),
        "PRIVATE-USER-MESSAGE",
    )
    .await;
    let mut after = None;
    let message = loop {
        let page = first
            .transcript_page(Some(project), worker_run, after, 100, 1_048_576)
            .await
            .unwrap();
        if let Some(message) = page
            .blocks
            .iter()
            .find(|block| block.message.role() == Role::Assistant)
        {
            break message.message.id();
        }
        if let Some(fragment) = page.fragment {
            break fragment.message;
        }
        after = Some(page.next_cursor.expect("assistant result page"));
    };
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    (
        Target {
            project,
            task: worker_task,
            message,
        },
        worker,
        lead,
        lead_task,
    )
}

async fn create_seats(runtime: &Runtime, project: ProjectId, seats: [(SeatId, TaskId); 2]) {
    for (seat, task) in seats {
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_task(project, task, "Work".into(), seat)
            .await
            .unwrap();
    }
}

fn outcome_json(outcome: &ToolOutcome) -> serde_json::Value {
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected successful task-result page");
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected task-result JSON text");
    };
    serde_json::from_str(text).unwrap()
}

fn assert_pages(provider: &TaskResultPageHarness, result: &str) {
    let expected = pages(result);
    let outcomes = provider.outcomes();
    let errors: Vec<_> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            ToolOutcome::Error { code, .. } => Some(code.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(errors.len(), 8);
    assert!(
        errors
            .iter()
            .all(|code| *code == "invalid_cursor" || *code == "not_authorized")
    );
    let mut actual_pages = Vec::new();
    for outcome in &outcomes {
        let ToolOutcome::Success { content } = outcome else {
            continue;
        };
        let [ContentBlock::Text { text }] = content.as_slice() else {
            panic!("expected task-result JSON text");
        };
        assert!(text.len() < 65_536 && !text.contains("PRIVATE-USER-MESSAGE"));
        let page: serde_json::Value = serde_json::from_str(text).unwrap();
        if page["result"].is_string() {
            actual_pages.push((page["result"].as_str().unwrap().to_owned(), page));
        }
    }
    assert_eq!(actual_pages.len(), expected.len());
    let mut assembled = String::new();
    for (index, ((actual, page), expected)) in actual_pages.iter().zip(expected).enumerate() {
        assert_eq!(actual, expected);
        assembled.push_str(actual);
        let has_next = index + 1 < actual_pages.len();
        assert_eq!(page.get("next_cursor").is_some(), has_next);
        if has_next {
            assert_eq!(
                page["next_cursor"]["text_offset"].as_u64(),
                Some(assembled.len() as u64)
            );
        }
    }
    assert_eq!(assembled, result);
}

fn task_read_calls(
    task: TaskId,
    prefix: &str,
    count: usize,
) -> Vec<Result<ProviderEvent, ProviderError>> {
    let ids: Vec<_> = (0..count)
        .map(|index| format!("{prefix}-{index}"))
        .collect();
    let calls: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                id.as_str(),
                "project.read_task_result",
                serde_json::json!({"task_id": task}),
            )
        })
        .collect();
    tool_calls_turn(&calls)
}

fn long_task_result_turns(lead_task: TaskId) -> Vec<Vec<Result<ProviderEvent, ProviderError>>> {
    let mut first_turn = vec![Ok(ProviderEvent::TextDelta("EARLY RESULT".into()))];
    first_turn.extend(task_read_calls(lead_task, "scan-0", 25));
    vec![
        first_turn,
        task_read_calls(lead_task, "scan-1", 25),
        task_read_calls(lead_task, "scan-2", 25),
        task_read_calls(lead_task, "scan-3", 25),
        task_read_calls(lead_task, "scan-4", 25),
        text_turn(""),
    ]
}

async fn write_long_task_transcript(
    root: &std::path::Path,
    target: Target,
    worker: SeatId,
    lead_task: TaskId,
) {
    let worker_runtime = runtime(
        root,
        target.project,
        Arc::new(ScriptedProvider::new(long_task_result_turns(lead_task)).with_input_tokens(1)),
    )
    .await;
    send(
        &worker_runtime,
        target.project,
        (worker, target.task, RunId::new()),
        "Create a long result transcript",
    )
    .await;
    worker_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_continuation_rejects_project_archived_between_pages() {
    let root = tempfile::tempdir().unwrap();
    let result = format!("RESULT-BEGIN:{}:RESULT-END", "é\\\"\n".repeat(115_000));
    let (target, _worker, lead, lead_task) = setup(root.path(), &result).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = TaskResultPageHarness::new(
        target.task,
        lead_task,
        None,
        CursorTampering::None,
        Some((started.clone(), release.clone())),
    );
    let runtime = runtime(root.path(), target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        send(
            &running,
            target.project,
            (lead, lead_task, RunId::new()),
            "Read result",
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    runtime.archive_project(target.project, true).await.unwrap();
    release.notify_one();
    turn.await.unwrap();
    let outcomes = provider.outcomes();
    assert_eq!(outcomes.len(), 2);
    assert!(matches!(
        outcomes.first(),
        Some(ToolOutcome::Success { .. })
    ));
    assert!(matches!(
        outcomes.get(1),
        Some(ToolOutcome::Error { code, .. }) if code == "task_result_unavailable"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn read_unicode_task_result_pages(
    root: &std::path::Path,
    target: Target,
    lead: (SeatId, TaskId),
    result: &str,
) -> serde_json::Value {
    let serialized = serde_json::to_vec(&Message::new(
        target.message,
        Role::Assistant,
        vec![ContentBlock::Text {
            text: result.into(),
        }],
    ))
    .unwrap();
    assert!(serialized.len() > 1_048_576);
    let provider =
        TaskResultPageHarness::new(target.task, lead.1, None, CursorTampering::Text, None);
    let runtime = runtime(root, target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead.0, lead.1, RunId::new()),
        "Read result",
    )
    .await;
    assert_pages(&provider, result);
    let cursor = provider.first_cursor().unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    cursor
}

async fn write_newer_task_result(root: &std::path::Path, target: Target, worker: SeatId) {
    let runtime = runtime(
        root,
        target.project,
        Arc::new(ScriptedProvider::new(vec![text_turn("newer result")]).with_input_tokens(1)),
    )
    .await;
    send(
        &runtime,
        target.project,
        (worker, target.task, RunId::new()),
        "new work",
    )
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn assert_stale_task_result_cursor_rejected(
    root: &std::path::Path,
    target: Target,
    lead: (SeatId, TaskId),
    caller_run: RunId,
    cursor: serde_json::Value,
) {
    let cursor = changed_cursor(&cursor, "caller_run", caller_run.to_string().into());
    let provider = TaskResultPageHarness::new(
        target.task,
        lead.1,
        Some(cursor),
        CursorTampering::None,
        None,
    );
    let runtime = runtime(root, target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead.0, lead.1, caller_run),
        "Read stale result",
    )
    .await;
    let outcomes = provider.outcomes();
    assert!(
        matches!(
            outcomes.last(),
            Some(ToolOutcome::Error { code, .. }) if code == "invalid_cursor"
        ),
        "expected final tool outcome to be invalid_cursor, got {outcomes:?}"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_pages_reconstruct_utf8_and_reject_forged_and_cross_run_cursors() {
    let root = tempfile::tempdir().unwrap();
    let result = format!("RESULT-BEGIN:{}:RESULT-END", "é\\\"\n".repeat(140_000));
    let (target, worker, lead_seat, lead_task) = setup(root.path(), &result).await;
    let lead = (lead_seat, lead_task);
    let cursor = read_unicode_task_result_pages(root.path(), target, lead, &result).await;
    write_newer_task_result(root.path(), target, worker).await;
    assert_stale_task_result_cursor_rejected(root.path(), target, lead, RunId::new(), cursor).await;
}

#[tokio::test]
async fn task_result_scan_continues_past_the_record_cap_to_find_assistant_text() {
    let root = tempfile::tempdir().unwrap();
    let (target, worker, lead, lead_task) = setup(root.path(), "INITIAL RESULT").await;
    write_long_task_transcript(root.path(), target, worker, lead_task).await;

    let provider =
        TaskResultPageHarness::new(target.task, lead_task, None, CursorTampering::None, None);
    let runtime = runtime(root.path(), target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read result",
    )
    .await;
    let outcomes = provider.outcomes();
    assert_eq!(outcomes.len(), 2);
    let scan_response = outcome_json(&outcomes[0]);
    assert_eq!(scan_response["scan_complete"], false);
    assert!(scan_response["result"].is_null());
    assert_eq!(scan_response["next_cursor"]["phase"], "scan");
    let result_response = outcome_json(&outcomes[1]);
    assert_eq!(result_response["scan_complete"], true);
    assert_eq!(result_response["result"], "EARLY RESULT");
    assert!(result_response.get("next_cursor").is_none());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_scan_rejects_forged_later_checkpoint_without_claiming_no_result() {
    let root = tempfile::tempdir().unwrap();
    let (target, worker, lead, lead_task) = setup(root.path(), "INITIAL RESULT").await;
    write_long_task_transcript(root.path(), target, worker, lead_task).await;

    let provider =
        TaskResultPageHarness::new(target.task, lead_task, None, CursorTampering::Scan, None);
    let runtime = runtime(root.path(), target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read result",
    )
    .await;
    let outcomes = provider.outcomes();
    assert_eq!(outcomes.len(), 2);
    let scan_response = outcome_json(&outcomes[0]);
    assert_eq!(scan_response["scan_complete"], false);
    assert!(scan_response["result"].is_null());
    assert!(matches!(
        &outcomes[1],
        ToolOutcome::Error { code, message }
            if code == "invalid_cursor"
                && message == "The task result cursor is invalid or stale. Start a fresh read without a cursor if needed; do not reuse this cursor."
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_scan_cancellation_does_not_run_the_next_page() {
    let root = tempfile::tempdir().unwrap();
    let (target, worker, lead, lead_task) = setup(root.path(), "INITIAL RESULT").await;
    write_long_task_transcript(root.path(), target, worker, lead_task).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = TaskResultPageHarness::new(
        target.task,
        lead_task,
        None,
        CursorTampering::None,
        Some((started.clone(), release.clone())),
    );
    let runtime = runtime(root.path(), target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: lead,
                execution: SeatMessageExecution {
                    run,
                    work: Some((Scope::of_project(target.project), lead_task)),
                    route: RouteId::from("fixture"),
                    max_output_tokens: None,
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Read result".into(),
                    }],
                ),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    assert_eq!(provider.first_cursor().unwrap()["phase"], "scan");
    let cancellation = runtime.cancel(run);
    tokio::pin!(cancellation);
    assert!(futures_util::poll!(cancellation.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), cancellation)
        .await
        .unwrap()
        .unwrap();
    assert!(delivery.wait_for_completion().await.is_err());
    let outcomes = provider.outcomes();
    let successes: Vec<_> = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, ToolOutcome::Success { .. }))
        .collect();
    assert_eq!(successes.len(), 1);
    assert_eq!(outcome_json(successes[0])["scan_complete"], false);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn malformed_cursor_key_only_disables_paged_task_result_reads() {
    let root = tempfile::tempdir().unwrap();
    let (target, worker, lead, lead_task) = setup(root.path(), "INITIAL RESULT").await;
    write_long_task_transcript(root.path(), target, worker, lead_task).await;
    #[cfg(unix)]
    let key_path = {
        use std::os::unix::fs::PermissionsExt;

        let path = root.path().join("hull.sqlite.task-result-cursor-key");
        fs::write(&path, b"not-a-valid-cursor-key").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    };
    #[cfg(windows)]
    let key_path = {
        let provider =
            TaskResultPageHarness::new(target.task, lead_task, None, CursorTampering::None, None);
        let runtime = runtime(root.path(), target.project, provider.provider()).await;
        runtime.pin_project_roots().await.unwrap();
        send(
            &runtime,
            target.project,
            (lead, lead_task, RunId::new()),
            "Read result before corrupting the key",
        )
        .await;
        assert!(
            provider.first_cursor().is_some(),
            "native paging must create a key"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);

        let entries = fs::read_dir(root.path()).unwrap();
        let paths = entries
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("cursor-key-v1-")
            })
            .map(|entry| entry.path().join("hull.task-result-cursor-key"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        let [path] = paths.as_slice() else {
            panic!("expected the single native cursor key, found {paths:?}");
        };
        fs::write(path, b"not-a-valid-cursor-key").unwrap();
        path.clone()
    };

    let provider =
        TaskResultPageHarness::new(target.task, lead_task, None, CursorTampering::None, None);
    let runtime = runtime(root.path(), target.project, provider.provider()).await;
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read result",
    )
    .await;
    let outcomes = provider.outcomes();
    let Some(ToolOutcome::Error { code, message }) = outcomes.last() else {
        panic!("expected a sanitized cursor-signing failure");
    };
    assert_eq!(code, "task_result_unavailable");
    assert!(!message.contains("cursor-key"));
    assert!(!message.contains("not-a-valid-cursor-key"));
    assert_eq!(fs::read(&key_path).unwrap(), b"not-a-valid-cursor-key");
    assert!(runtime.project_roster(target.project, 1).await.is_ok());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
