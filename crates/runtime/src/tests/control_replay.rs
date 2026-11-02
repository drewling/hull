use super::*;

async fn seed_running_attempt(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    attempt: AttemptId,
) -> OwnerFence {
    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            format!("hull-runtime:{run}"),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    drop(operation);
    lease.fence
}

#[tokio::test]
async fn explicit_retry_uses_new_attempt_and_replays_without_redispatch() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let old_attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let original_owner =
        seed_running_attempt(&runtime, project, seat, task, run, old_attempt).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    // This fixture is testing stale-run recovery, not the live-owner guard.
    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    runtime.reconcile_startup(project, 100).await.unwrap();

    let command_id = CommandId::new();
    let new_attempt = AttemptId::new();
    let retry = || RuntimeCommand::RetryInterrupted {
        command_id,
        project,
        run,
        attempt: new_attempt,
        messages: Vec::new(),
        max_output_tokens: Some(16),
    };
    let first = runtime.submit(retry()).await.unwrap();
    let replay = runtime.submit(retry()).await.unwrap();
    assert_eq!(first, replay);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let recovered_run = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(recovered_run.context.owner, original_owner);
    let retried_attempt = snapshot
        .attempts
        .iter()
        .find(|record| record.run == run && record.attempt == new_attempt)
        .unwrap();
    assert_ne!(retried_attempt.owner, original_owner);
    assert!(snapshot.attempts.iter().any(|record| {
        record.run == run
            && record.attempt == new_attempt
            && record.state == AttemptState::Completed
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises dispatch certainty, a post-summary plan failure, and fail-closed blocked-run admission as one recovery flow."
)]
async fn summary_dispatch_then_plan_refresh_failure_is_not_safe_to_resume() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let invalid_seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let dispatch = crate::blocked_run_continuity::ProviderDispatchContext::Store {
        project,
        seat,
        fence: lease.fence,
        operation: operation.reference(),
        certainty: crate::blocked_run_continuity::DispatchCertainty::Track,
    };
    crate::blocked_run_continuity::prepare_dispatch(
        &runtime,
        run,
        attempt,
        Vec::new(),
        &dispatch,
        false,
    )
    .await
    .unwrap();

    // Model the external summary call, then fail the later generation turn's plan refresh.
    let summary_calls = Arc::new(AtomicUsize::new(0));
    summary_calls.fetch_add(1, Ordering::SeqCst);
    let plan_failure = crate::blocked_run_continuity::ProviderDispatchContext::Store {
        project,
        seat: invalid_seat,
        fence: lease.fence,
        operation: operation.reference(),
        certainty: crate::blocked_run_continuity::DispatchCertainty::Track,
    };
    let failure = crate::blocked_run_continuity::prepare_dispatch(
        &runtime,
        run,
        attempt,
        Vec::new(),
        &plan_failure,
        true,
    )
    .await;
    assert!(matches!(
        failure,
        Err(RuntimeError::SavedPlanRefreshFailed(_))
    ));
    assert_eq!(summary_calls.load(Ordering::SeqCst), 1);

    operation.bind_generation(run, attempt).unwrap();
    crate::blocked_run_continuity::block_interrupted_run(
        &runtime,
        run,
        attempt,
        lease.fence,
        &operation.reference(),
    )
    .await
    .unwrap();
    let status = runtime
        .blocked_run_resume_status(run)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        status.eligibility,
        hull_store::BlockedRunResumeEligibility::Unavailable { ref reasons }
            if reasons.contains(&hull_store::BlockedRunResumeUnavailableReason::ProviderMayHaveDispatched)
    ));
    operation.complete_generation(&runtime).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Verifies blocked-run rejection, atomic continuation, exact replay, and payload/attempt conflicts in one recovery flow."
)]
async fn blocked_run_requires_explicit_safe_resume_and_replays_without_redispatch() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let blocked_attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let scope = Scope::new(project, None, None).unwrap();
    let original_command_id = CommandId::new();
    let original_message_id = MessageId::new();
    let original_text = "resume this blocked run";
    let original_messages = vec![Message::new(
        original_message_id,
        Role::User,
        vec![ContentBlock::Text {
            text: original_text.to_owned(),
        }],
    )];
    let payload_bytes = serde_json::to_vec(&(
        run,
        blocked_attempt,
        task,
        &scope,
        seat,
        "scripted-route",
        &route_source,
        &original_messages,
        Some(16),
    ))
    .unwrap();
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let start_operation = operation_ref.clone();
    let admission_operation = operation_ref.clone();
    let admission_holder = holder.clone();
    let fence = runtime
        .store_call(move |store| {
            let admission = store.admit_generate(
                original_command_id,
                &payload_hash,
                run,
                blocked_attempt,
                task,
                &scope,
                vec![route_source.clone()],
                seat,
                &admission_holder,
                expiry,
                &admission_operation,
            )?;
            store.start_attempt_with_dispatch_tracking(
                CommandId::new(),
                run,
                blocked_attempt,
                route,
                admission.context.owner,
                &start_operation,
            )?;
            Ok(admission.context.owner)
        })
        .await
        .unwrap();

    let (transcript_records, transcript_snapshot) = runtime
        .store_call(move |store| store.context_transcripts_with_snapshot(run))
        .await
        .unwrap();
    let block_input = hull_store::BlockInterruptedRunInput {
        command_id: CommandId::new(),
        run,
        attempt: blocked_attempt,
        fence,
        transcript_records,
        transcript_snapshot,
    };
    let block_operation = operation_ref.clone();
    runtime
        .store_call(move |store| store.block_interrupted_run(&block_input, &block_operation))
        .await
        .unwrap();
    operation.bind_generation(run, blocked_attempt).unwrap();
    operation.complete_generation(&runtime).await.unwrap();
    drop(operation);
    drop(operation_ref);
    runtime.release_owner(project, fence, holder).await.unwrap();
    runtime.reconcile_startup(project, 100).await.unwrap();
    assert!(
        runtime
            .blocked_run_resume_status(run)
            .await
            .unwrap()
            .is_some()
    );

    let original_replay = runtime
        .submit(generate_command(
            original_command_id,
            run,
            blocked_attempt,
            task,
            scope,
            seat,
            original_message_id,
            original_text,
            Some(16),
        ))
        .await;
    assert!(matches!(
        original_replay,
        Err(RuntimeError::BlockedRunRequiresSafeResume)
    ));

    let generic_retry = RuntimeCommand::RetryInterrupted {
        command_id: CommandId::new(),
        project,
        run,
        attempt: AttemptId::new(),
        messages: Vec::new(),
        max_output_tokens: Some(16),
    };
    let generic_retry_result = runtime.submit(generic_retry).await;
    assert!(
        matches!(
            &generic_retry_result,
            Err(RuntimeError::BlockedRunRequiresSafeResume)
        ),
        "generic retry of a blocked run returned {generic_retry_result:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let command_id = CommandId::new();
    let resumed_attempt = AttemptId::new();
    let resume = || {
        runtime.resume_blocked_run(
            command_id,
            project,
            run,
            resumed_attempt,
            Vec::new(),
            Some(16),
            None,
        )
    };
    let first = resume().await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let replay = reopened
        .resume_blocked_run(
            command_id,
            project,
            run,
            resumed_attempt,
            Vec::new(),
            Some(16),
            None,
        )
        .await
        .unwrap();
    assert_eq!(first, replay);
    let changed_payload = reopened
        .resume_blocked_run(
            command_id,
            project,
            run,
            resumed_attempt,
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "changed resume payload".to_owned(),
                }],
            )],
            Some(16),
            None,
        )
        .await;
    assert!(matches!(
        changed_payload,
        Err(RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    let changed_attempt = reopened
        .resume_blocked_run(
            command_id,
            project,
            run,
            AttemptId::new(),
            Vec::new(),
            Some(16),
            None,
        )
        .await;
    assert!(matches!(
        changed_attempt,
        Err(RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    let changed_project = reopened
        .resume_blocked_run(
            command_id,
            ProjectId::new(),
            run,
            resumed_attempt,
            Vec::new(),
            Some(16),
            None,
        )
        .await;
    assert!(matches!(
        changed_project,
        Err(RuntimeError::Store(
            hull_store::StoreError::CommandPayloadConflict
        ))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(
        reopened
            .blocked_run_resume_status(run)
            .await
            .unwrap()
            .is_none()
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Verifies retry receipt replay, committed tool history, human-control blocking, and preservation of the original uncertain attempt in one recovery flow."
)]
async fn generate_retry_has_own_command_receipt_and_preserves_original_uncertainty() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_committed_tool_history = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(RetryHistoryProvider {
            calls: calls.clone(),
            saw_committed_tool_history: saw_committed_tool_history.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let original_attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;

    let original_command_id = CommandId::new();
    let original_message_id = MessageId::new();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let messages = vec![Message::new(
        original_message_id,
        Role::User,
        vec![ContentBlock::Text {
            text: "retry after interruption".to_owned(),
        }],
    )];
    let payload_bytes = serde_json::to_vec(&(
        run,
        original_attempt,
        task,
        &scope,
        seat,
        "scripted-route",
        &route_source,
        &messages,
        Some(16),
    ))
    .unwrap();
    let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let call_id = ToolCallId::new();
    let tool_call =
        ToolCall::new(call_id, "echo", serde_json::json!({"text": "before retry"})).unwrap();
    let tool_result = ToolResult::new(
        call_id,
        Some(EffectId::new()),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "committed before interruption".to_owned(),
            }],
        },
    );
    let original_assistant = Message::new(
        MessageId::new(),
        Role::Assistant,
        vec![ContentBlock::ToolCall(tool_call)],
    );
    let original_tool_result = Message::new(
        MessageId::new(),
        Role::Tool,
        vec![ContentBlock::ToolResult(tool_result)],
    );
    let holder_for_admission = holder.clone();
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let admission_operation_ref = operation_ref.clone();
    let fence = runtime
        .store_call(move |store| {
            let admission = store.admit_generate(
                original_command_id,
                &payload_hash,
                run,
                original_attempt,
                task,
                &scope,
                vec![route_source],
                seat,
                &holder_for_admission,
                expiry,
                &admission_operation_ref,
            )?;
            store.start_attempt(
                CommandId::new(),
                run,
                original_attempt,
                route_snapshot,
                admission.context.owner,
                &admission_operation_ref,
            )?;
            Ok(admission.context.owner)
        })
        .await
        .unwrap();
    runtime
        .persist_transcript(
            project,
            run,
            original_attempt,
            1,
            original_assistant,
            fence,
            operation.reference(),
        )
        .await
        .unwrap();
    runtime
        .persist_transcript(
            project,
            run,
            original_attempt,
            2,
            original_tool_result,
            fence,
            operation.reference(),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                original_attempt,
                AttemptState::Interrupted,
                fence,
                &operation_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                run,
                RunState::Interrupted,
                fence,
                &operation_ref,
            )?;
            store.release_owner(fence, &holder, &operation_ref)?;
            Ok(())
        })
        .await
        .unwrap();
    drop(operation);
    runtime.reconcile_startup(project, 100).await.unwrap();
    assert!(matches!(
        runtime
            .submit(generate_command(
                original_command_id,
                run,
                original_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                original_message_id,
                "retry after interruption",
                Some(16),
            ))
            .await,
        Err(RuntimeError::PreviousRunUncertain)
    ));

    let human_control_expiry =
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let control_holder = "f5c-retry-human-control".to_owned();
    let control_owner = runtime
        .acquire_owner(project, seat, control_holder.clone(), human_control_expiry)
        .await
        .unwrap();
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            0,
            Some(HumanControlLease {
                project,
                seat,
                generation: control_owner.fence.generation,
                control_revision: 1,
                expires_at: human_control_expiry,
            }),
        )
        .await
        .unwrap();
    runtime
        .release_owner(project, control_owner.fence, control_holder)
        .await
        .unwrap();
    let blocked_retry = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            original_message_id,
            "retry after interruption",
            Some(16),
        ))
        .await;
    assert!(matches!(
        blocked_retry,
        Err(RuntimeError::Store(StoreError::HumanControlActive))
    ));
    let after_blocked_retry = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(
        after_blocked_retry
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap()
            .state,
        RunState::Interrupted
    );
    runtime
        .set_human_control_lease(CommandId::new(), project, seat, 1, None)
        .await
        .unwrap();

    let retry_command_id = CommandId::new();
    let retry_attempt = AttemptId::new();
    let retry_command = generate_command(
        retry_command_id,
        run,
        retry_attempt,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        original_message_id,
        "retry after interruption",
        Some(16),
    );
    let retry_receipt = runtime.submit(retry_command).await.unwrap();
    assert!(saw_committed_tool_history.load(Ordering::SeqCst));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let replayed_retry = reopened
        .submit(generate_command(
            retry_command_id,
            run,
            retry_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            original_message_id,
            "retry after interruption",
            Some(16),
        ))
        .await
        .unwrap();
    assert_eq!(replayed_retry, retry_receipt);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        reopened
            .submit(generate_command(
                original_command_id,
                run,
                original_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                original_message_id,
                "retry after interruption",
                Some(16),
            ))
            .await,
        Err(RuntimeError::PreviousRunUncertain)
    ));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
