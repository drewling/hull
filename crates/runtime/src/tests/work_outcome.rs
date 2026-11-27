use super::*;
use crate::runtime_error::RuntimeStoreFailure;

/// Bespoke wrapper: the token count depends on the request and is counted, which
/// `ScriptedProvider`'s fixed count cannot express. Streaming is delegated.
struct LandingTokenCounter {
    inner: Arc<ScriptedProvider>,
    count_calls: Arc<AtomicUsize>,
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
    let commitment = crate::work_evidence_pages::create_integrity_index(
        &root.path().join("artifacts"),
        &content_hash,
        evidence_bytes,
    )
    .unwrap();
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/completion.txt")).unwrap(),
        content_hash,
        media_type: Some("text/plain".into()),
        integrity_commitment: Some(commitment),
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
async fn named_utf8_evidence_is_read_as_text() {
    let text = "é".repeat(hull_core::WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES as usize) + " tail";
    let fixture = completion_fixture(false, false, false, text.as_bytes()).await;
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
    let outcome = fixture
        .runtime
        .work_outcome_page(fixture.project, fixture.task, None)
        .await
        .unwrap()
        .unwrap();
    let selection = hull_core::WorkEvidenceArtifactSelection {
        project: fixture.project,
        task: fixture.task,
        outcome_revision: outcome.outcome_revision,
        evidence_index: 0,
    };
    assert_eq!(
        fixture
            .runtime
            .work_evidence_text(fixture.project, selection)
            .await
            .unwrap(),
        (None, text)
    );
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
        integrity_commitment: None,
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
async fn user_accepts_lead_delegated_task_separately_from_seat_completion() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(project, "Task acceptance", root.path())
        .unwrap();
    let lead = store
        .ensure_project_lead(project, SeatId::new(), None)
        .unwrap()
        .designation
        .seat
        .unwrap();
    let worker = SeatId::new();
    let source_task = TaskId::new();
    store
        .create_task(project, source_task, "Lead turn", lead)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project,
                task: source_task,
            },
            seat: lead,
            route_id: "scripted-route".into(),
            model: "scripted-model".into(),
        })
        .unwrap();
    let task = TaskId::new();
    let work = hull_core::CreateWorkInput {
        task,
        scope: Scope::new(project, None, None).unwrap(),
        title: "Lead delegation".into(),
        outcome: "Complete the delegated task".into(),
        done_condition: "Record its result".into(),
        owner: worker,
    };
    store
        .create_seat_for_run(
            hull_core::CreateSeatInput {
                project,
                seat: worker,
                name: "Worker".into(),
                role: "worker".into(),
                icon: None,
                role_prompt: None,
                actor: Actor::Seat(lead),
                initial_model: None,
            },
            None,
            &hull_core::CreateProjectLeadWorkInput {
                work,
                execution_input: ArtifactRef {
                    path: ProjectRelativePath::new(format!(
                        "{project}/work-execution-inputs/{task}/input.json"
                    ))
                    .unwrap(),
                    content_hash: ContentHash::sha256(b"lead-authored input"),
                    media_type: Some("application/json".into()),
                    integrity_commitment: None,
                },
                run,
                owner: lead,
                wake: hull_core::WakeId::new(),
            },
        )
        .unwrap();
    store
        .finish_run(run, RunState::Completed, lead, None)
        .unwrap();
    assert_eq!(
        store.work_snapshot(project, task, 16).unwrap().accepted_at,
        None
    );

    let (route, provider) =
        test_route_and_provider(Arc::new(ScriptedProvider::new(vec![durable_answer()])));
    let runtime = Runtime::new(
        store,
        root.path().join("artifacts"),
        vec![route],
        vec![provider],
    )
    .unwrap();
    assert!(matches!(
        runtime.accept_task(task, Actor::User).await,
        Err(RuntimeError::Store(RuntimeStoreFailure(StoreError::Work(
            hull_store::WorkErrorKind::Incomplete
        ))))
    ));
    let evidence = runtime
        .write_work_evidence_artifact(
            project,
            run,
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "completed".into(),
                }],
            ),
        )
        .await
        .unwrap();
    runtime
        .complete_work_with_evidence(project, task, worker, vec![evidence])
        .await
        .unwrap();
    accept_completed_task(&runtime, project, task, lead).await;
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
                    if text.contains("Work was completed before this final landing turn")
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
