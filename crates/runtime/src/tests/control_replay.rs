use super::*;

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
                old_attempt,
                route_snapshot,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    drop(operation);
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
    assert_eq!(recovered_run.context.owner, lease.fence);
    let retried_attempt = snapshot
        .attempts
        .iter()
        .find(|record| record.run == run && record.attempt == new_attempt)
        .unwrap();
    assert_ne!(retried_attempt.owner, lease.fence);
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
        EffectId::new(),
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
