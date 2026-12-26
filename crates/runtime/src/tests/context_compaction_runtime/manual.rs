use super::*;

#[tokio::test]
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
        .create_project(
            project,
            "manual-compaction".into(),
            root.path().to_path_buf(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, seat, "Builder".into(), "assistant".into())
        .await
        .unwrap();
    let authored_input = vec![
        Message::from_text(Role::System, "System context from authored input"),
        Message::from_text(Role::User, "Authored compact intent"),
    ];
    runtime
        .create_task_with_input(
            project,
            task,
            "finish the migration plan".into(),
            seat,
            authored_input,
        )
        .await
        .unwrap();

    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    let earlier_run = RunId::new();
    let earlier_attempt = AttemptId::FIRST;
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: earlier_run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })?;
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
            store.finish_run(earlier_run, RunState::Completed, seat, None)?;
            Ok(())
        })
        .await
        .unwrap();
    let new_run = hull_store::NewRun {
        id: run,
        target: hull_core::RunTarget::Project { project, task },
        seat,
        route_id: "scripted-route".to_owned(),
        model: "previous-model".to_owned(),
    };
    runtime
        .store_call(move |store| {
            store.begin_run(&new_run)?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        runtime
            .clear_transcript_context(Some(project), seat)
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
        Message::from_text(
            Role::User,
            format!("{text} {}", "historical detail ".repeat(1_400)),
        )
    })
    .collect::<Vec<_>>();
    let mut durable_history = source_history.clone();
    let durable_warning = "Hull instruction warning: project instructions (AGENTS.md) was truncated at the combined 32 KiB instruction budget.";
    durable_history.insert(
        1,
        Message::from_text(Role::System, durable_warning)
            .with_diagnostic(hull_core::MessageDiagnostic::InstructionWarning),
    );
    for message in durable_history.iter().cloned() {
        runtime
            .persist_transcript(run, attempt, message)
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.finish_run(run, RunState::Completed, seat, None)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .request_seat_model_change(
            Some(project),
            seat,
            hull_core::SeatModelRoute::new("scripted-route").unwrap(),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.record_usage(&hull_core::ResponseUsage {
                run,
                attempt,
                seat,
                project: Some(project),
                mission: None,
                model: "test-model".into(),
                tokens: hull_core::TokenUsage {
                    input: 100,
                    context_total: Some(100),
                    ..Default::default()
                },
                cost_microusd: None,
            })
        })
        .await
        .unwrap();
    assert!(
        runtime
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_some()
    );
    let input = CompactContextInput {
        project: Some(project),
        seat,
        route: Some(RouteId::from("scripted-route")),
        what_to_keep: Some("Preserve the decision and next action".into()),
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    let covered_message_count = runtime.compact_context(input).await.unwrap();
    assert!(covered_message_count > 0);
    assert!(runtime.context_usage(seat).is_none());
    assert!(
        runtime
            .restore_context_usage(Some(project), seat)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let view = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        view.seats
            .iter()
            .map(|view| view.usage)
            .filter(|totals| totals.responses == 2
                && totals.input_tokens == 107
                && totals.output_tokens == 3)
            .count(),
        1,
        "successful manual compaction records one provider usage row"
    );

    let usage_model: String = rusqlite::Connection::open(root.path().join("store.sqlite"))
        .unwrap()
        .query_row(
            "SELECT model FROM usage WHERE run_id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        usage_model, "test-model",
        "summary usage belongs to the selected model, not the previous run's model"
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
        .load_completed_chat_history(Some(project), seat)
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
    let request = Message::from_text(Role::User, "Continue after the saved summary");
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                max_output_tokens: Some(32),
            },
            RouteId::from("scripted-route"),
            vec![request],
            None,
        )
        .await
        .unwrap();
    let requests = observed_requests.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        2,
        "one summary request and one next-turn request"
    );
    let next_request = &requests[1];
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
            "covered transcript message must not be replayed beside its summary"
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
        .position(|message| message.id() == transcript_summary.id())
        .expect("transcript summary is sent");
    assert!(next_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Continue after the saved summary"))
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
    // Compacting again needs more than the recent target left uncovered.
    let later_run = RunId::new();
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: later_run,
                target: hull_core::RunTarget::Project { project, task },
                seat,
                route_id: "scripted-route".to_owned(),
                model: "previous-model".to_owned(),
            })?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .persist_transcript(
            later_run,
            attempt,
            Message::from_text(Role::User, "later detail ".repeat(2_500)),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.finish_run(later_run, RunState::Completed, seat, None)?;
            Ok(())
        })
        .await
        .unwrap();
    let again = CompactContextInput {
        project: Some(project),
        seat,
        route: Some(RouteId::from("scripted-route")),
        what_to_keep: None,
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    runtime.compact_context(again).await.unwrap();
    let second_summary = format!("{:?}", observed_requests.lock().unwrap()[2]);
    assert!(
        second_summary.contains("Retain the user's goal, key decision, and next action.")
            && !second_summary.contains("Authored compact intent"),
        "compacting again takes in the earlier summary instead of what it covered"
    );
    let durable_transcript = runtime.load_transcript_history(run).await.unwrap();
    runtime
        .clear_transcript_context(Some(project), seat)
        .await
        .unwrap();
    assert_eq!(
        runtime
            .load_completed_chat_history(Some(project), seat)
            .await
            .unwrap(),
        Vec::new()
    );
    assert_eq!(
        runtime.load_transcript_history(run).await.unwrap(),
        durable_transcript
    );
    let compact_after_clear = CompactContextInput {
        project: Some(project),
        seat,
        route: Some(RouteId::from("scripted-route")),
        what_to_keep: None,
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    assert!(matches!(
        runtime.compact_context(compact_after_clear).await,
        Err(RuntimeError::ContextCompactionUnavailable)
    ));
    let after_clear = Message::from_text(Role::User, "A fresh request after clearing context");
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                max_output_tokens: Some(32),
            },
            RouteId::from("scripted-route"),
            vec![after_clear],
            None,
        )
        .await
        .unwrap();
    let requests = observed_requests.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        4,
        "compaction after clear does not call provider"
    );
    let after_clear_request = &requests[3];
    assert!(after_clear_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("A fresh request after clearing context"))
        })
    }));
    for old_context in [
        "Authored compact intent",
        "Earlier completed run transcript",
        "Continue after the saved summary",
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
    // The one short message left still fits in recent context.
    assert!(matches!(
        runtime
            .compact_context(CompactContextInput {
                project: Some(project),
                seat,
                route: Some(RouteId::from("scripted-route")),
                what_to_keep: None,
                effort: None,
                max_output_tokens: None,
                cancellation: CancellationToken::new(),
            })
            .await,
        Err(RuntimeError::NothingToCompact)
    ));
    assert_eq!(
        observed_requests.lock().unwrap().len(),
        4,
        "nothing to compact makes no summary call"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn compaction_registry_notifies_cancels_and_cleans_up() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: Arc::new(AtomicUsize::new(0)),
            observed_requests: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    let seat = SeatId::new();
    let project = ProjectId::new();
    let token = CancellationToken::new();
    let mut changes = runtime.subscribe_changes();
    let run = RunId::new();
    let guard = runtime
        .begin_compaction(
            Some(project),
            seat,
            run,
            crate::manual_compaction::CompactionEntry::Manual(token.clone()),
        )
        .unwrap();
    assert_eq!(
        runtime.compaction(seat),
        Some(crate::CompactionKind::Manual)
    );
    let seat_change = RuntimeChange::Run(crate::RunChange {
        project: Some(project),
        owner: seat,
        run,
        state: None,
    });
    assert_eq!(changes.try_recv().ok(), Some(seat_change));
    assert!(
        runtime
            .begin_compaction(
                Some(project),
                seat,
                run,
                crate::manual_compaction::CompactionEntry::Automatic,
            )
            .is_err()
    );
    let rejected = runtime
        .generate_with_seat_model_selection(
            RunId::new(),
            TaskId::new(),
            Scope::of_project(project),
            seat,
            vec![Message::from_text(Role::User, "hello")],
            None,
            None,
        )
        .await;
    assert_eq!(
        rejected.err().and_then(|error| error.store_error_kind()),
        Some(crate::RuntimeStoreErrorKind::OwnerBusy),
        "a manual compaction makes the seat busy, so callers wait and retry"
    );
    assert!(runtime.cancel_compaction(seat));
    assert!(token.is_cancelled());
    drop(guard);
    assert_eq!(runtime.compaction(seat), None);
    assert!(!runtime.cancel_compaction(seat));
    assert_eq!(changes.try_recv().ok(), Some(seat_change));
}

#[tokio::test]
async fn manual_compaction_supports_hull_chat() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(1));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: calls.clone(),
            observed_requests: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    let run = RunId::new();
    let seat = SeatId::HULL_LEAD;
    runtime
        .store_call(move |store| {
            store.begin_run(&hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Host,
                seat,
                route_id: "scripted-route".into(),
                model: "model".into(),
            })?;
            Ok(())
        })
        .await
        .unwrap();
    for text in ["Goal", "Decision", "Next"] {
        runtime
            .persist_transcript(
                run,
                AttemptId::FIRST,
                Message::from_text(Role::User, format!("{text} {}", "history ".repeat(1800))),
            )
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.finish_run(run, RunState::Cancelled, seat, None)?;
            Ok(())
        })
        .await
        .unwrap();
    let count = runtime
        .compact_context(CompactContextInput {
            project: None,
            seat,
            route: Some(RouteId::from("scripted-route")),
            what_to_keep: None,
            effort: None,
            max_output_tokens: None,
            cancellation: CancellationToken::new(),
        })
        .await
        .unwrap();
    assert!(count > 0);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(
        runtime
            .load_transcript_history(run)
            .await
            .unwrap()
            .iter()
            .any(|m| m.covered_up_to().is_some())
    );
}
