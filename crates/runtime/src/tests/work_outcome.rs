use super::*;
use crate::runtime_error::RuntimeStoreFailure;
use hull_core::ArtifactRef;

/// Bespoke wrapper: the token count depends on the request and is counted, which
/// `ScriptedProvider`'s fixed count cannot express. Streaming is delegated.
pub(super) struct LandingTokenCounter {
    pub(super) inner: Arc<ScriptedProvider>,
    pub(super) count_calls: Arc<AtomicUsize>,
}

impl Provider for LandingTokenCounter {
    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let has_tool_result = request
            .messages()
            .iter()
            .flat_map(Message::content)
            .any(|block| matches!(block, ContentBlock::ToolResult(_)));
        self.count_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(if has_tool_result { u32::MAX } else { 0 }) })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.inner.stream(request, cancellation)
    }
}

fn assert_landing_requests(provider: &ScriptedProvider) {
    assert_eq!(provider.request_count(), 2);
    provider.requests(|requests| {
        assert!(has_tool_result(&requests[1]));
        assert!(requests[1].tools.is_empty());
    });
}

async fn assert_landing_wrote_final_turn(runtime: &Runtime, project: ProjectId, run: RunId) {
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::Assistant
            && message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::Text { text } if text == "done"))
    }));
    assert_eq!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
}

struct CompletionFixture {
    root: tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    runtime: Runtime,
    provider: Arc<ScriptedProvider>,
    count_calls: Arc<AtomicUsize>,
    command_id: CommandId,
    message_id: MessageId,
}

fn landing_script(
    propose_tool_on_landing: bool,
    propose_second_tool_on_completion: bool,
    evidence: &ArtifactRef,
) -> Arc<ScriptedProvider> {
    let arguments =
        serde_json::json!({"result": "Recorded explicit completion", "evidence": [evidence]});
    let first_turn = if propose_second_tool_on_completion {
        tool_calls_turn(&[
            ("completion-call", "project.complete_work", arguments),
            (
                "after-completion-call",
                "after_completion.unknown",
                serde_json::json!({"unused": true}),
            ),
        ])
    } else {
        tool_turn("file-call-1", "project.complete_work", arguments)
    };
    let landing_turn = if propose_tool_on_landing {
        tool_turn(
            "landing-proposal",
            "project.complete_work",
            serde_json::json!({"result": "must not run", "evidence": []}),
        )
    } else {
        text_turn("done")
    };
    Arc::new(ScriptedProvider::new(vec![
        with_usage(first_turn, 5, 2),
        landing_turn,
    ]))
}

async fn completion_fixture(
    propose_tool_on_landing: bool,
    propose_second_tool_on_completion: bool,
    track_post_tool_hook: bool,
    evidence_bytes: &[u8],
) -> CompletionFixture {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let count_calls = Arc::new(AtomicUsize::new(0));
    let content_hash = ContentHash::sha256(evidence_bytes);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/completion.txt")).unwrap(),
        content_hash,
        media_type: Some("text/plain".into()),
    };
    let evidence_path = root.path().join("artifacts").join(evidence.path.as_str());
    std::fs::create_dir_all(evidence_path.parent().unwrap()).unwrap();
    std::fs::write(evidence_path, evidence_bytes).unwrap();
    let scripted = landing_script(
        propose_tool_on_landing,
        propose_second_tool_on_completion,
        &evidence,
    );
    let provider = Arc::new(LandingTokenCounter {
        inner: scripted.clone(),
        count_calls: count_calls.clone(),
    });
    let tools = vec![ToolRegistration::project_complete_work(project)];
    let runtime = if track_post_tool_hook {
        let marker = root.path().join("post-tool-hook-ran");
        let config = serde_json::json!({
            "hooks": {
                "PostToolUse": [{
                    "matcher": "after_completion.unknown",
                    "hooks": [{
                        "type": "command",
                        "command": format!("touch '{}'", marker.display()),
                    }]
                }]
            }
        });
        std::fs::write(
            root.path().join("hooks.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        test_runtime_with_hooks_and_tools(root.path(), root.path(), root.path(), provider, tools)
            .await
    } else {
        test_runtime_with_tools(root.path(), provider, tools)
    };
    runtime
        .create_project(project, "Completion tool".into(), root.path().to_path_buf())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Explicit task completion".into(),
            outcome: "An attributed recorded result".into(),
            done_condition: "Declare the result".into(),
            owner: seat,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .await
        .unwrap();
    CompletionFixture {
        root,
        project,
        seat,
        task,
        run,
        runtime,
        provider: scripted,
        count_calls,
        command_id: CommandId::new(),
        message_id: MessageId::new(),
    }
}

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
            done_condition: "Declare the cancellation".into(),
            owner: seat,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .await
        .unwrap();

    generate_command(
        &runtime,
        CommandId::new(),
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "Cancel this work",
        Some(64),
    )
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
    assert_eq!(snapshot.state, hull_core::TaskState::Pending);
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
    assert_eq!(reopened.state, hull_core::TaskState::Pending);
}

#[tokio::test]
async fn completion_tool_settles_effect_and_finishes_run_before_restart() {
    let CompletionFixture {
        root,
        project,
        seat,
        task,
        run,
        runtime,
        provider,
        count_calls,
        command_id: generation_command_id,
        message_id: user_message_id,
    } = completion_fixture(false, false, false, b"completed output").await;
    assert_eq!(
        runtime
            .work_snapshot(project, task, 16)
            .await
            .unwrap()
            .accepted_at,
        None
    );
    assert!(matches!(
        runtime.accept_task(task, Actor::User).await,
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Work(
            hull_store::WorkErrorKind::Incomplete
        ))))
    ));
    let generation_result = generate_command(
        &runtime,
        generation_command_id,
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        user_message_id,
        "Complete the work explicitly",
        Some(64),
    )
    .await;
    if let Err(error) = generation_result {
        let run_record = runtime.run_record(Some(project), run).await;
        let work = runtime.work_snapshot(project, task, 16).await;
        panic!("generation failed: {error:?}; run={run_record:?}; work={work:?}");
    }
    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let completion = snapshot.completion.unwrap();
    assert_eq!(completion.result, "Recorded explicit completion");
    assert_eq!(completion.actor, hull_core::Actor::Seat(seat));
    assert_eq!(completion.evidence.len(), 1);
    assert_eq!(completion.evidence[0], snapshot.evidence[0].artifact);
    assert_landing_requests(&provider);
    assert_eq!(count_calls.load(Ordering::SeqCst), 1);
    assert_landing_wrote_final_turn(&runtime, project, run).await;
    assert_eq!(snapshot.accepted_at, None);
    let accepted_at = accept_completed_task(&runtime, project, task, seat).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.completion, Some(completion));
    assert_eq!(reopened.accepted_at, Some(accepted_at));
}

#[tokio::test]
async fn completed_work_landing_rejects_proposed_tools_without_dispatch() {
    let fixture = completion_fixture(true, false, false, b"completed output").await;
    let result = generate_command(
        &fixture.runtime,
        fixture.command_id,
        fixture.run,
        fixture.task,
        Scope::new(fixture.project, None, None).unwrap(),
        fixture.seat,
        fixture.message_id,
        "Complete the work explicitly",
        Some(64),
    )
    .await;
    assert!(matches!(result, Err(RuntimeError::TextOnlyToolCall)));

    let snapshot = fixture
        .runtime
        .work_snapshot(fixture.project, fixture.task, 16)
        .await
        .unwrap();
    assert_eq!(
        snapshot.completion.unwrap().result,
        "Recorded explicit completion"
    );
    assert_landing_requests(&fixture.provider);
    assert_eq!(fixture.count_calls.load(Ordering::SeqCst), 1);
    let transcript = fixture
        .runtime
        .load_transcript_history(fixture.run)
        .await
        .unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("Tools were unavailable in this final text-only turn")
                        && text.contains("none were dispatched"))
            })
    }));
    assert!(!transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Unattended turn limit reached"))
        })
    }));
}

#[tokio::test]
async fn same_turn_completion_records_later_proposal_as_not_dispatched() {
    let fixture = completion_fixture(false, true, true, b"completed output").await;
    generate_command(
        &fixture.runtime,
        fixture.command_id,
        fixture.run,
        fixture.task,
        Scope::new(fixture.project, None, None).unwrap(),
        fixture.seat,
        fixture.message_id,
        "Complete the work explicitly",
        Some(64),
    )
    .await
    .unwrap();

    let snapshot = fixture
        .runtime
        .work_snapshot(fixture.project, fixture.task, 16)
        .await
        .unwrap();
    assert_eq!(
        snapshot.completion.unwrap().result,
        "Recorded explicit completion"
    );
    assert!(
        !fixture.root.path().join("post-tool-hook-ran").exists(),
        "post-tool hooks must not run for a synthesized run_completed result"
    );
    assert_landing_wrote_final_turn(&fixture.runtime, fixture.project, fixture.run).await;
}

#[expect(
    clippy::too_many_lines,
    reason = "This acceptance helper verifies the Project Home preview and idempotent user-acceptance flow."
)]
async fn accept_completed_task(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
) -> hull_core::Timestamp {
    let completed = runtime.work_snapshot(project, task, 16).await.unwrap();
    assert_eq!(completed.accepted_at, None);
    assert_eq!(completed.state, hull_core::TaskState::Completed);
    let home_results = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    let projected = home_results
        .items
        .iter()
        .find(|item| item.task == task)
        .expect("completed task with a result appears on Project Home");
    let completion = completed.completion.as_ref();
    let expected_preview = completion.map(|completion| {
        completion
            .result
            .chars()
            .take(hull_core::PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT)
            .collect::<String>()
    });
    assert_eq!(
        projected.outcome_revision,
        completion.map(|item| item.revision)
    );
    assert_eq!(projected.result_preview, expected_preview);
    // Follow up opens the seat that declared the result.
    assert_eq!(projected.delivered_by, Some(seat));
    assert_eq!(
        projected.result_preview_has_more,
        completion.is_some_and(|item| {
            item.result.chars().count() > hull_core::PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT
        })
    );
    assert!(matches!(
        runtime.accept_task(task, Actor::Seat(seat)).await,
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Work(
            hull_store::WorkErrorKind::NotAuthorized
        ))))
    ));
    assert_eq!(
        runtime
            .work_snapshot(project, task, 16)
            .await
            .unwrap()
            .accepted_at,
        None
    );
    runtime.accept_task(task, Actor::User).await.unwrap();
    let accepted = runtime.work_snapshot(project, task, 16).await.unwrap();
    let accepted_at = accepted.accepted_at.unwrap();
    let home_results = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    assert_eq!(
        home_results
            .items
            .iter()
            .find(|item| item.task == task)
            .and_then(|item| item.accepted_at),
        Some(accepted_at)
    );
    runtime.accept_task(task, Actor::User).await.unwrap();
    let after_retry = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    assert_eq!(after_retry.items, home_results.items);
    assert_eq!(after_retry.next_offset, home_results.next_offset);
    assert_eq!(
        after_retry
            .items
            .iter()
            .filter(|item| item.task == task)
            .count(),
        1
    );
    assert_eq!(
        runtime
            .work_snapshot(project, task, 16)
            .await
            .unwrap()
            .accepted_at,
        Some(accepted_at)
    );
    accepted_at
}

#[tokio::test]
async fn a_final_reply_without_a_declared_result_is_not_a_completed_result() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "I read the guide and haven't made the change.",
    )]));
    let runtime = test_runtime_with(data.path(), provider);
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "make the change",
        Some(64),
    )
    .await
    .unwrap();
    let page = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    assert!(page.items.is_empty(), "{:?}", page.items);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_declared_result_appears_while_other_work_is_still_open() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "deliver",
            "project.complete_work",
            serde_json::json!({"result": "Delivered the report"}),
        ),
        text_turn("done"),
    ]));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        data.path(),
        provider,
        vec![ToolRegistration::project_complete_work(project)],
    );
    let (seat, task) = (SeatId::new(), TaskId::new());
    runtime
        .create_project(project, "Results".into(), data.path().to_path_buf())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    for id in [task, TaskId::new()] {
        runtime
            .create_task(project, id, "work".into(), seat)
            .await
            .unwrap();
    }
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "deliver the report",
        Some(64),
    )
    .await
    .unwrap();
    let page = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    let [item] = page.items.as_slice() else {
        panic!("expected one card, got {:?}", page.items)
    };
    assert_eq!(item.task, task);
    assert_eq!(item.result_preview.as_deref(), Some("Delivered the report"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn a_result_saved_with_a_reply_envelope_title_reads_as_its_request() {
    let data = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "deliver",
            "project.complete_work",
            serde_json::json!({"result": "Delivered the report"}),
        ),
        text_turn("done"),
    ]));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        data.path(),
        provider,
        vec![ToolRegistration::project_complete_work(project)],
    );
    let (seat, task) = (SeatId::new(), TaskId::new());
    runtime
        .create_project(project, "Results".into(), data.path().to_path_buf())
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    // How replies were saved before their titles named the request: the first 96 characters.
    let envelope = format!(
        "Reply to your message (work {task}, \"Write campaigns/02-phase1-quiet-start.md and list the targets\"):"
    );
    runtime
        .create_work(hull_core::CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: envelope.chars().take(96).collect(),
            outcome: format!("{envelope}\n\nDone."),
            done_condition: "Handled".into(),
            owner: seat,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: envelope.clone(),
                }],
            )],
        })
        .await
        .unwrap();
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "deliver the report",
        Some(64),
    )
    .await
    .unwrap();
    let page = runtime
        .project_completed_work_page(project, 0)
        .await
        .unwrap();
    assert_eq!(
        page.items[0].title,
        "Write campaigns/02-phase1-quiet-start.md and list the targets"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
