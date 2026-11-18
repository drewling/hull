use hull_core::{
    CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId, Role, RunId, Scope,
    SeatId, TaskId, ToolOutcome,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    ToolRegistration,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use hull_store::Store;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct Target {
    project: ProjectId,
    task: TaskId,
    run: RunId,
    message: MessageId,
}

fn runtime(root: &std::path::Path, project: ProjectId, provider: Arc<ScriptedProvider>) -> Runtime {
    let id = ProviderId::from("fixture");
    Runtime::new_with_tools(
        Store::open(root.join("store.sqlite")).unwrap(),
        root.join("artifacts"),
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
    .unwrap()
}

async fn send(runtime: &Runtime, project: ProjectId, work: (SeatId, TaskId, RunId), text: &str) {
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            command_id: CommandId::new(),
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
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
}

fn cursor(target: Target, text: &str, offset: usize) -> serde_json::Value {
    serde_json::json!({"project":target.project,"task":target.task,"run":target.run,"message":target.message,"hash":ContentHash::sha256(text.as_bytes()).to_string(),"offset":offset})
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
    );
    first
        .create_project(
            CommandId::new(),
            project,
            "Project".into(),
            root.to_path_buf(),
        )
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
            .transcript_content_page(Some(project), worker_run, after, 100, 1_048_576)
            .await
            .unwrap();
        if let Some(message) = page
            .blocks
            .iter()
            .find(|block| block.message.role() == Role::Assistant)
        {
            break message.message.id();
        }
        after = Some(page.next_cursor.expect("assistant result page"));
    };
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    (
        Target {
            project,
            task: worker_task,
            run: worker_run,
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
            .create_seat(
                CommandId::new(),
                project,
                seat,
                "Worker".into(),
                "worker".into(),
            )
            .await
            .unwrap();
        runtime
            .create_task(CommandId::new(), project, task, "Work".into(), seat)
            .await
            .unwrap();
    }
}

fn scripted(target: Target, lead_task: TaskId, result: &str) -> Arc<ScriptedProvider> {
    let pieces = pages(result);
    let mut turns = Vec::new();
    let mut offset = 0;
    for piece in &pieces {
        let arguments = if offset == 0 {
            serde_json::json!({"task_id":target.task})
        } else {
            serde_json::json!({"task_id":target.task,"cursor":cursor(target,result,offset)})
        };
        turns.push(tool_turn("page", "project.read_task_result", arguments));
        offset += piece.len();
    }
    let first = cursor(target, result, pieces[0].len());
    turns.push(tool_turn(
        "wrong-task",
        "project.read_task_result",
        serde_json::json!({"task_id":lead_task,"cursor":first}),
    ));
    let mut forged = first.clone();
    forged["hash"] = "0".repeat(64).into();
    turns.push(tool_turn(
        "forged",
        "project.read_task_result",
        serde_json::json!({"task_id":target.task,"cursor":forged}),
    ));
    let mut wrong_project = first.clone();
    wrong_project["project"] = ProjectId::new().to_string().into();
    turns.push(tool_turn(
        "wrong-project",
        "project.read_task_result",
        serde_json::json!({"task_id":target.task,"cursor":wrong_project}),
    ));
    turns.extend(forged_identity_turns(target, &first));
    let mut bad_offset = first.clone();
    bad_offset["offset"] = 14.into();
    turns.push(tool_turn(
        "utf8",
        "project.read_task_result",
        serde_json::json!({"task_id":target.task,"cursor":bad_offset}),
    ));
    turns.push(text_turn("read done"));
    turns.push(text_turn("newer result"));
    turns.push(tool_turn(
        "stale",
        "project.read_task_result",
        serde_json::json!({"task_id":target.task,"cursor":first}),
    ));
    turns.push(text_turn("done"));
    Arc::new(ScriptedProvider::new(turns).with_input_tokens(1))
}

fn forged_identity_turns(
    target: Target,
    first: &serde_json::Value,
) -> Vec<hull_providers::testing::Turn> {
    let mut wrong_run = first.clone();
    wrong_run["run"] = RunId::new().to_string().into();
    let mut wrong_message = first.clone();
    wrong_message["message"] = MessageId::new().to_string().into();
    vec![
        tool_turn(
            "wrong-run",
            "project.read_task_result",
            serde_json::json!({"task_id":target.task,"cursor":wrong_run}),
        ),
        tool_turn(
            "wrong-message",
            "project.read_task_result",
            serde_json::json!({"task_id":target.task,"cursor":wrong_message}),
        ),
    ]
}

fn assert_pages(provider: &ScriptedProvider, target: Target, result: &str) {
    let pieces = pages(result);
    provider.requests(|requests| {
        let outcomes: Vec<_> = requests
            .last()
            .unwrap()
            .messages
            .iter()
            .flat_map(Message::content)
            .filter_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result.outcome()),
                _ => None,
            })
            .collect();
        assert_eq!(outcomes.len(), pieces.len() + 6);
        let mut assembled = String::new();
        for (outcome, expected) in outcomes.iter().zip(&pieces) {
            let ToolOutcome::Success { content } = outcome else {
                panic!("expected page, got {outcome:?}")
            };
            let [ContentBlock::Text { text }] = content.as_slice() else {
                panic!("expected text")
            };
            assert!(text.len() < 65_536 && !text.contains("PRIVATE-USER-MESSAGE"));
            let page: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(page["result"].as_str(), Some(*expected));
            assembled.push_str(page["result"].as_str().unwrap());
            if assembled.len() < result.len() {
                assert_eq!(
                    page.get("next_cursor"),
                    Some(&cursor(target, result, assembled.len()))
                );
            } else {
                assert!(page.get("next_cursor").is_none());
            }
        }
        assert_eq!(assembled, result);
        assert!(outcomes.iter().skip(pieces.len()).all(
            |outcome| matches!(outcome, ToolOutcome::Error { code, .. } if code == "invalid_cursor")
        ));
    });
}

#[tokio::test]
async fn task_result_continuation_rejects_project_archived_between_pages() {
    let root = tempfile::tempdir().unwrap();
    let result = format!("RESULT-BEGIN:{}:RESULT-END", "é\\\"\n".repeat(115_000));
    let (target, _worker, lead, lead_task) = setup(root.path(), &result).await;
    let continuation = cursor(target, &result, pages(&result)[0].len());
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "first",
                "project.read_task_result",
                serde_json::json!({"task_id":target.task}),
            ),
            tool_turn(
                "next",
                "project.read_task_result",
                serde_json::json!({"task_id":target.task,"cursor":continuation}),
            ),
            text_turn("done"),
        ])
        .with_input_tokens(1)
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = runtime(root.path(), target.project, provider.clone());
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
    let wait = || tokio::time::timeout(std::time::Duration::from_secs(10), started.notified());
    wait().await.unwrap();
    release.notify_one();
    wait().await.unwrap();
    runtime.archive_project(target.project, true).await.unwrap();
    release.notify_one();
    wait().await.unwrap();
    release.notify_one();
    turn.await.unwrap();
    provider.requests(|requests| {
        let outcomes: Vec<_> = requests.last().unwrap().messages.iter().flat_map(Message::content).filter_map(|block| match block { ContentBlock::ToolResult(result) => Some(result.outcome()), _ => None }).collect();
        assert_eq!(outcomes.len(), 2);
        assert!(matches!(outcomes.first(), Some(ToolOutcome::Success { .. })));
        assert!(matches!(outcomes.get(1), Some(ToolOutcome::Error { code, .. }) if code == "task_result_unavailable"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn task_result_pages_reconstruct_utf8_and_reject_forged_and_stale_cursors() {
    let root = tempfile::tempdir().unwrap();
    let result = format!("RESULT-BEGIN:{}:RESULT-END", "é\\\"\n".repeat(115_000));
    let (target, worker, lead, lead_task) = setup(root.path(), &result).await;
    let provider = scripted(target, lead_task, &result);
    let runtime = runtime(root.path(), target.project, provider.clone());
    runtime.pin_project_roots().await.unwrap();
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read result",
    )
    .await;
    assert_pages(&provider, target, &result);
    send(
        &runtime,
        target.project,
        (worker, target.task, RunId::new()),
        "new work",
    )
    .await;
    send(
        &runtime,
        target.project,
        (lead, lead_task, RunId::new()),
        "Read stale result",
    )
    .await;
    provider.requests(|requests| assert!(requests.last().unwrap().messages.iter().flat_map(Message::content).any(|block| matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_cursor")))));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
