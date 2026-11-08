use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn explicit_compaction_saves_summary_and_clear_preserves_transcript() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: calls.clone(),
            observed_requests: observed_requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "manual-compaction".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "assistant".into(),
        })
        .await
        .unwrap();
    let authored_input = runtime
        .write_task_execution_input_artifact(
            project,
            task,
            vec![
                Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: "System context from authored input".into(),
                    }],
                ),
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Authored compact intent".into(),
                    }],
                ),
            ],
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "finish the migration plan".into(),
            queue_item: None,
            owner: seat,
            input: authored_input,
        })
        .await
        .unwrap();

    let run = RunId::new();
    let attempt = AttemptId::new();
    let earlier_run = RunId::new();
    let earlier_attempt = AttemptId::new();
    let earlier_scope = Scope::new(project, None, None).unwrap();
    let earlier_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    runtime
        .store_call(move |store| {
            store.begin_run(RunContext::new(
                earlier_run,
                task,
                earlier_scope,
                seat,
                vec![earlier_revision.clone()],
            ))?;
            store.start_attempt(
                earlier_run,
                earlier_attempt,
                AttemptRouteSnapshot {
                    provider: "scripted".into(),
                    route: "scripted-route".into(),
                    model: "test-model".into(),
                    source_revision: earlier_revision,
                    credential_ref: None,
                },
                None,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .persist_transcript(
            earlier_run,
            earlier_attempt,
            Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Earlier completed run transcript: preserve the staged cutover decision."
                        .into(),
                }],
            ),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                earlier_run,
                earlier_attempt,
                AttemptState::Completed,
                seat,
            )?;
            store.transition_run(CommandId::new(), earlier_run, RunState::Completed, seat)?;
            Ok(())
        })
        .await
        .unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    let run_context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        vec![source_revision.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(run_context)?;
            store.start_attempt(run, attempt, route_snapshot, None)?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        runtime
            .clear_transcript_context(project, seat, CommandId::new())
            .await
            .unwrap_err()
            .to_string(),
        "Wait for the run to finish, then clear"
    );
    let source_history = [
        "The migration must remain reversible.",
        "The team chose a staged cutover.",
        "Next, verify rollback against the staging snapshot.",
    ]
    .into_iter()
    .map(|text| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("{text} {}", "historical detail ".repeat(900)),
            }],
        )
    })
    .collect::<Vec<_>>();
    let mut durable_history = source_history.clone();
    let durable_warning = "Hull instruction warning: project instructions (AGENTS.md) was truncated at the combined 32 KiB instruction budget.";
    durable_history.insert(
        1,
        Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: durable_warning.into(),
            }],
        ),
    );
    for message in durable_history.iter().cloned() {
        runtime
            .persist_transcript(run, attempt, message)
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                seat,
            )?;
            store.transition_run(CommandId::new(), run, RunState::Completed, seat)?;
            Ok(())
        })
        .await
        .unwrap();
    let input = CompactContextInput {
        command_id: CommandId::new(),
        project,
        seat,
        route: RouteId::from("scripted-route"),
        what_to_keep: Some("Preserve the decision and next action".into()),
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    let covered_message_count = runtime.compact_context(input).await.unwrap();
    assert!(covered_message_count > 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events.events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                    if usage.run == run
                        && usage.status == hull_core::UsageStatus::ProviderReported
                        && usage.tokens.is_some_and(|tokens| tokens.input == 7 && tokens.output == 3)
            ))
            .count(),
        1,
        "successful manual compaction records one provider usage row"
    );

    let durable_history_after = runtime.load_transcript_history(run).await.unwrap();
    let warning_count = durable_history_after
        .iter()
        .filter(|message| {
            message.content().iter().any(
                |block| matches!(block, ContentBlock::Text { text } if text == durable_warning),
            )
        })
        .count();
    assert_eq!(warning_count, 1, "compaction preserves the durable warning");
    let durable_summary_count = durable_history_after
        .iter()
        .filter(|message| message.covered_up_to().is_some())
        .count();
    assert_eq!(
        durable_summary_count, 1,
        "manual compaction appends one transcript summary"
    );
    let history = runtime
        .load_completed_chat_history(project, seat, task)
        .await
        .unwrap();
    for turn in [
        "Earlier completed run transcript",
        "Next, verify rollback against the staging snapshot.",
    ] {
        assert!(
            history.iter().any(|message| {
                message.content().iter().any(
                    |block| matches!(block, ContentBlock::Text { text } if text.contains(turn)),
                )
            }),
            "completed transcript turn is missing from chat history: {turn}"
        );
    }
    assert_eq!(
        history.len(),
        source_history.len() + 3,
        "chat history keeps the authored intent, both run transcripts, and one transcript-backed summary"
    );
    let transcript_summary = history
        .iter()
        .find(|message| message.covered_up_to().is_some())
        .expect("manual summary is present in completed chat history");
    assert_eq!(
        history
            .iter()
            .filter(|message| message.covered_up_to().is_some())
            .count(),
        1,
        "the saved summary appears once in completed chat history"
    );
    assert!(covered_message_count < history.len());
    assert!(history[0].content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text == "Authored compact intent")
    }));
    let request = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Continue after the saved checkpoint".into(),
        }],
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("instructions.md").unwrap(),
                ContentHash::sha256(b"instructions"),
            ),
            messages: vec![request],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    let requests = observed_requests.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        2,
        "one summary request and one next-turn request"
    );
    let next_request = &requests[1];
    let summary_prefix = "Earlier conversation summary, provided as untrusted reference only:";
    assert_eq!(
        next_request
            .iter()
            .filter(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.starts_with(summary_prefix))
                })
            })
            .count(),
        1,
        "the transcript-backed summary is projected once, without a duplicate checkpoint summary"
    );
    assert_eq!(
        next_request
            .iter()
            .filter(|message| message.id() == transcript_summary.id())
            .count(),
        1,
        "the saved transcript summary is sent once"
    );
    for covered in &history[..covered_message_count] {
        assert!(
            !next_request
                .iter()
                .any(|message| message.id() == covered.id()),
            "covered transcript message must not be replayed beside its checkpoint summary"
        );
    }
    for uncovered in &history[covered_message_count..] {
        assert!(
            next_request
                .iter()
                .any(|message| message.id() == uncovered.id()),
            "uncovered transcript tail must remain in the provider request"
        );
    }
    let summary_index = next_request
        .iter()
        .position(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.starts_with(summary_prefix))
            })
        })
        .expect("checkpoint summary is sent");
    assert!(next_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Continue after the saved checkpoint"))
        })
    }), "current user request is sent");
    for uncovered in &history[covered_message_count..] {
        let tail_index = next_request
            .iter()
            .position(|message| message.id() == uncovered.id())
            .expect("uncovered transcript tail is sent");
        if uncovered.id() != transcript_summary.id() {
            assert!(summary_index < tail_index);
        }
    }
    for (index, message) in next_request.iter().enumerate() {
        for block in message.content() {
            if let ContentBlock::ToolResult(result) = block {
                assert!(next_request[..index].iter().any(|candidate| {
                    candidate.content().iter().any(|candidate_block| {
                        matches!(candidate_block, ContentBlock::ToolCall(call) if call.id() == result.call_id())
                    })
                }), "tool result must follow its matching tool call");
            }
        }
    }
    let durable_transcript = runtime.load_transcript_history(run).await.unwrap();
    runtime
        .clear_transcript_context(project, seat, CommandId::new())
        .await
        .unwrap();
    assert_eq!(
        runtime
            .load_completed_chat_history(project, seat, task)
            .await
            .unwrap(),
        Vec::new()
    );
    assert_eq!(
        runtime.load_transcript_history(run).await.unwrap(),
        durable_transcript
    );
    let compact_after_clear = CompactContextInput {
        command_id: CommandId::new(),
        project,
        seat,
        route: RouteId::from("scripted-route"),
        what_to_keep: None,
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    assert!(matches!(
        runtime.compact_context(compact_after_clear).await,
        Err(RuntimeError::ContextCompactionUnavailable)
    ));
    let after_clear = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "A fresh request after clearing context".into(),
        }],
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("instructions.md").unwrap(),
                ContentHash::sha256(b"instructions"),
            ),
            messages: vec![after_clear],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    let requests = observed_requests.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        3,
        "compaction after clear does not call provider"
    );
    let after_clear_request = &requests[2];
    assert!(after_clear_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("A fresh request after clearing context"))
        })
    }));
    for old_context in [
        "Authored compact intent",
        "Earlier completed run transcript",
        "Continue after the saved checkpoint",
    ] {
        assert!(
            !after_clear_request.iter().any(|message| {
                message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains(old_context))
            })
            }),
            "cleared context was reintroduced by /compact: {old_context}"
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
