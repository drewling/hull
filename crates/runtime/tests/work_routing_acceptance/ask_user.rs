use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ask_user_generate_replay_records_one_decision_and_dispatches_one_continuation() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let provider_id = ProviderId::from("ask-user-generate-provider");
    let route_id = RouteId::from("ask-user-generate-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "ask-user-generate-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new(
        store.clone(),
        &artifacts,
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "Ask User fake provider".into(),
            adapter: Arc::new(AskUserProvider(calls.clone())),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = TaskId::new();
    let project_root = directory.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Ask User Generate proof".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat: owner,
            name: "Proof worker".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Continue after an answer".into(),
                outcome: "The user answer is applied once".into(),
                done_condition: "One continuation run completes".into(),
                first_obligation: obligation,
                owner,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let input = WorkExecutionInputV1 {
        version: 1,
        messages: vec![Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Ask before continuing.".into(),
            }],
        )],
    };
    let input_bytes = serde_json::to_vec(&input).unwrap();
    let mut work_input = artifact(project, "work/continuation-input.json", &input_bytes);
    work_input.media_type = Some("application/json".into());
    persist_artifact(&artifacts, &work_input, &input_bytes);
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input: work_input,
        })
        .await
        .unwrap();

    let command_id = CommandId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let message_id = MessageId::new();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/ask-user-generate.toml").unwrap(),
        ContentHash::sha256(b"Ask User Generate route revision"),
    );
    let generate = || RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope: Scope::new(project, None, None).unwrap(),
        owner,
        route: route_id.clone(),
        route_source: route_source.clone(),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "Ask the user, then continue.".into(),
            }],
        )],
        effort: None,
        max_output_tokens: Some(64),
    };
    runtime.submit(generate()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = &inbox.decisions[0];
    let decision_id = decision.request.id;
    assert_eq!(decision.source_run, Some(run));
    assert_eq!(decision.request.origin.task, Some(task));
    let source_obligation = decision
        .request
        .origin
        .obligation
        .expect("Ask User must retain the work obligation that started Generate");
    let work = store.work_snapshot(project, task, 10).unwrap();
    let source = work
        .obligations
        .iter()
        .find(|item| item.id == source_obligation)
        .expect("the decision obligation must belong to the generated task");
    assert!(
        source
            .blocked_reason
            .as_deref()
            .is_some_and(|reason| { reason.contains(&decision.request.id.to_string()) })
    );

    runtime.submit(generate()).await.unwrap();
    let replayed_inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(replayed_inbox.decisions.len(), 1);
    assert_eq!(replayed_inbox.decisions[0].request.id, decision_id);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let decision = &replayed_inbox.decisions[0].request;
    runtime
        .submit(RuntimeCommand::AnswerDecision(AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision: decision.id,
                expected_revision: decision.revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: decision.response_options[0].id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Continue".into()),
                },
                proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: Some(WakeId::new()),
        }))
        .await
        .unwrap();
    let answered_inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(
        answered_inbox.decisions,
        [] as [hull_core::DecisionSnapshot; 0]
    );

    let now = Timestamp::now();
    let wakes = runtime.pending_wakes_due(project, now, 10).await.unwrap();
    assert_eq!(wakes.len(), 1);
    let wake = wakes.into_iter().next().unwrap();
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            generate_command_id: CommandId::new(),
            route: Some(route_id),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake: dispatched, .. } if dispatched == wake.id
    ));
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 10)
            .await
            .unwrap(),
        [] as [hull_runtime::WakeIntent; 0]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_answer_to_queue_less_ask_user_wakes_owner_and_continues() {
    let directory = TempDir::new().unwrap();
    let artifacts = directory.path().join("artifacts");
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let provider_id = ProviderId::from("ask-user-queue-less-provider");
    let route_id = RouteId::from("ask-user-queue-less-route");
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "ask-user-queue-less-model",
        None,
        RouteCapabilities {
            required: CapabilityRequirements::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
            available: CapabilityAvailability::from_iter([
                Capability::Streaming,
                Capability::ToolCalls,
            ]),
        },
    );
    let runtime = Runtime::new(
        store.clone(),
        &artifacts,
        vec![route],
        vec![hull_runtime::ProviderRegistration {
            id: provider_id.clone(),
            name: "Ask User queue-less fake provider".into(),
            adapter: Arc::new(AskUserProvider(calls.clone())),
        }],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Queue-less ask_user continuation".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Queue-less worker".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();

    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Ask the user before continuing.".into(),
        }],
    );
    let input_bytes = serde_json::to_vec(&WorkExecutionInputV1 {
        version: 1,
        messages: vec![message.clone()],
    })
    .unwrap();
    let mut input = artifact(project, "cli/queue-less-input.json", &input_bytes);
    input.media_type = Some("application/json".into());
    persist_artifact(&artifacts, &input, &input_bytes);
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "Ask before continuing".into(),
            queue_item: None,
            owner: seat,
            input,
        })
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/ask-user-queue-less.toml").unwrap(),
        ContentHash::sha256(b"queue-less ask_user route"),
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: route_id.clone(),
            route_source: route_source.clone(),
            messages: vec![message],
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();

    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            8,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = &inbox.decisions[0];
    assert_eq!(decision.source_run, Some(run));
    assert!(decision.blocker_pin.is_none());
    let decision_id = decision.request.id;
    let option_id = decision.request.response_options[0].id;
    let answer = parse_args(&[
        "inbox".into(),
        "answer".into(),
        decision_id.to_string(),
        option_id.to_string(),
        "Continue".into(),
        "--json".into(),
    ])
    .unwrap();
    let answered = cli::execute(&runtime, project, &artifacts, &answer.command)
        .await
        .unwrap();
    assert_eq!(answered["answered"], true);
    let wakes = runtime
        .pending_wakes_due(project, Timestamp::now(), 8)
        .await
        .unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].task, task);
    assert_eq!(wakes[0].target, seat);

    let wake = wakes.into_iter().next().unwrap();
    let outcome = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            generate_command_id: CommandId::new(),
            route: Some(route_id),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(64),
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WakeDispatchOutcome::Dispatched { wake: dispatched, .. } if dispatched == wake.id
    ));
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 8)
            .await
            .unwrap()
            .len(),
        0
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let transcript = cli::execute(
        &runtime,
        project,
        &artifacts,
        &CliCommand::SeatTranscript {
            seat: seat.to_string(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains("Continued after the user answered.")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
