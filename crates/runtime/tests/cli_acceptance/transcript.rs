use super::*;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_send_and_transcript_use_runtime_facade_and_survive_runtime_restart() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = new_runtime(directory.path(), &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "CLI acceptance".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(CommandId::new(), project, seat, 0, DeliveryPolicy::Paused)
        .await
        .unwrap();

    let projects = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Projects,
    )
    .await
    .unwrap();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(projects["projects"][0]["id"], project.to_string());
    assert_eq!(projects["next_offset"], serde_json::Value::Null);

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let request = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();
    let blocked_option_cases = [
        vec!["--route", "cli-test-route"],
        vec!["--source", "Cargo.toml"],
        vec!["--effort", "low"],
        vec!["--max-output-tokens", "64"],
    ];
    for options in blocked_option_cases {
        let mut arguments = vec!["seat".into(), seat_argument.clone(), "send".into()];
        arguments.extend(options.into_iter().map(str::to_owned));
        arguments.extend(["Say hello".into(), "--json".into()]);
        let request = parse_args(&arguments).unwrap();
        let error = cli::execute(
            &runtime,
            project,
            &directory.path().join("artifacts"),
            &request.command,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("delivery is paused"));
        assert!(error.contains("no task was created"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    let blocked_request = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();

    let blocked_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &blocked_request.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(blocked_error.contains("delivery is paused"));
    assert!(blocked_error.contains("no task was created"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let seat_view = projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(revision) = seat_view.delivery.control_revision else {
        panic!("new seat has a known control revision");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    // Model delivery becoming paused after CLI preflight but before the command's
    // transactional Generate admission. The admission must reject rather than
    // dispatching under the now-invalid automatic-delivery state.
    let automatic_projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let automatic_seat = automatic_projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(automatic_revision) = automatic_seat.delivery.control_revision
    else {
        panic!("seat control revision is available after handback");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            automatic_revision,
            DeliveryPolicy::Paused,
        )
        .await
        .unwrap();
    let race_task = TaskId::new();
    let race_route_source = SourceRevision::new(
        ProjectRelativePath::new("Cargo.toml").unwrap(),
        ContentHash::sha256(b"cli acceptance route fixture"),
    );
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: race_task,
            title: "CLI control change race".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task: race_task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("cli-test-route"),
                route_source: race_route_source,
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "race must not dispatch".into(),
                    }],
                )],
                max_output_tokens: None,
                effort: None,
            })
            .await,
        Err(hull_runtime::RuntimeError::Store(
            hull_store::StoreError::ControlBlocked
        ))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let paused_projection = runtime.seat_view_snapshot(project, 500).await.unwrap();
    let paused_seat = paused_projection
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(paused_revision) = paused_seat.delivery.control_revision else {
        panic!("seat control revision is available after pause");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            paused_revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();
    let before_unavailable_route = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .next_cursor;
    let unavailable_route_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "Must not create an orphan assignment".into(),
        "--json".into(),
    ])
    .unwrap();
    let unavailable_route_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &unavailable_route_command.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(unavailable_route_error.contains("selected route is unavailable"));
    assert!(unavailable_route_error.contains("no task was created"));
    assert_eq!(
        runtime
            .events_after(project, before_unavailable_route)
            .await
            .unwrap()
            .events,
        Vec::new(),
        "an unavailable saved route must fail before task or queue-item creation"
    );

    let before_invalid_source = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .next_cursor;
    let invalid_source_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        format!("missing-route-source-{}.toml", CommandId::new()),
        "Must fail before assignment".into(),
        "--json".into(),
    ])
    .unwrap();
    let invalid_source_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &invalid_source_command.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(invalid_source_error.contains("read route source"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        runtime
            .events_after(project, before_invalid_source)
            .await
            .unwrap()
            .events,
        Vec::new(),
        "an unreadable explicit source must not record a task or assignment"
    );

    let send_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap();
    assert!(
        send_result.get("held").is_none(),
        "successful seat sends omit the obsolete held field"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let work_list = parse_args(&["work".into(), "list".into(), "--json".into()]).unwrap();
    let work_list_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &work_list.command,
    )
    .await
    .unwrap();
    let sent_task = send_result["task"].as_str().unwrap();
    assert!(
        work_list_result["works"]
            .as_array()
            .unwrap()
            .iter()
            .all(|work| work["task"] != sent_task),
        "plain seat sends must not appear in the work list"
    );
    let work_status = parse_args(&[
        "work".into(),
        "status".into(),
        sent_task.to_owned(),
        "--json".into(),
    ])
    .unwrap();
    let status_error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &work_status.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(status_error.contains("work was not found in this project"));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let reopened = new_runtime(directory.path(), &calls);
    let transcript = cli::execute(
        &reopened,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument.clone(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&transcript)
            .unwrap()
            .contains("CLI e2e response")
    );

    let transcript_run: RunId = serde_json::from_value(transcript["run"].clone()).unwrap();
    let snapshot_cursor: EventCursor =
        serde_json::from_value(transcript["snapshot_cursor"].clone()).unwrap();
    let high_water_sequence = transcript["high_water_sequence"].as_u64().unwrap();
    let invalid_cursor = TranscriptCursor::new(
        project,
        transcript_run,
        Some(high_water_sequence + 1),
        high_water_sequence,
        snapshot_cursor,
    );
    let invalid_cursor_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "transcript".into(),
        "--cursor".into(),
        serde_json::to_string(&invalid_cursor).unwrap(),
    ])
    .unwrap();
    let invalid_cursor_result = cli::execute(
        &reopened,
        project,
        &directory.path().join("artifacts"),
        &invalid_cursor_command.command,
    )
    .await
    .unwrap();
    assert_eq!(
        invalid_cursor_result["partial_error"],
        "transcript_cursor_invalid"
    );
    assert!(invalid_cursor_result["restart_required"].as_bool().unwrap());
    assert_ne!(invalid_cursor_result["has_more"], true);
    assert!(!invalid_cursor_result["complete"].as_bool().unwrap());
    assert_eq!(
        invalid_cursor_result["next_cursor"],
        serde_json::Value::Null
    );
    assert_eq!(
        invalid_cursor_result["messages"]
            .as_array()
            .unwrap()
            .as_slice(),
        &[] as &[serde_json::Value]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This proves the public CLI cursor round-trip across a real page boundary."
)]
async fn transcript_cli_cursor_resumes_after_the_returned_page_without_duplicates() {
    let directory = TempDir::new().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(directory.path().join("hull.sqlite")).unwrap();
    let runtime = Runtime::new(
        store.clone(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Transcript CLI pagination".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();

    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"CLI transcript pagination fixture"),
    );
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Transcript pagination",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    store
        .begin_run(hull_core::RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source_revision.clone()],
        ))
        .unwrap();
    store
        .start_attempt(
            run,
            attempt,
            hull_core::AttemptRouteSnapshot {
                provider: "fixture".into(),
                route: "fixture-route".into(),
                model: "fixture-model".into(),
                source_revision,
                credential_ref: None,
            },
            None,
        )
        .unwrap();
    for sequence in 0..=100 {
        store
            .append_transcript(
                run,
                attempt,
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: format!("transcript message {sequence}"),
                    }],
                ),
            )
            .unwrap();
    }
    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let first_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "transcript".into(),
        "--json".into(),
    ])
    .unwrap();
    let first = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &first_command.command,
    )
    .await
    .unwrap();
    let first_messages = first["messages"].as_array().unwrap();
    assert_eq!(first_messages.len(), 100);
    assert_eq!(first_messages.first().unwrap()["sequence"], 0);
    assert_eq!(first_messages.last().unwrap()["sequence"], 99);
    assert!(first["has_more"].as_bool().unwrap());
    assert!(!first["complete"].as_bool().unwrap());
    assert_eq!(first["high_water_sequence"], 100);

    store
        .append_transcript(
            run,
            attempt,
            Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "transcript message 101".into(),
                }],
            ),
        )
        .unwrap();
    let cursor_argument = serde_json::to_string(&first["next_cursor"]).unwrap();
    let second_command = parse_args(&[
        "seat".into(),
        seat_argument,
        "transcript".into(),
        "--cursor".into(),
        cursor_argument,
        "--json".into(),
    ])
    .unwrap();
    let second = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &second_command.command,
    )
    .await
    .unwrap();
    let second_messages = second["messages"].as_array().unwrap();
    assert_eq!(second_messages.len(), 1);
    assert_eq!(second_messages[0]["sequence"], 100);
    assert_eq!(second["started_after_sequence"], 99);
    assert_eq!(second["run"], first["run"]);
    assert_eq!(second["snapshot_cursor"], first["snapshot_cursor"]);
    assert_eq!(second["high_water_sequence"], first["high_water_sequence"]);
    assert!(!second["has_more"].as_bool().unwrap());
    assert!(second["complete"].as_bool().unwrap());
    assert_eq!(second["next_cursor"], serde_json::Value::Null);
    let sequences = first_messages
        .iter()
        .chain(second_messages)
        .map(|message| message["sequence"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(sequences, (0..=100).collect::<Vec<_>>());
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptState::Completed,
            seat,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Completed, seat)
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn overflowed_transcript_cursor_requires_restart_without_losing_messages() {
    let directory = TempDir::new().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = new_runtime(directory.path(), &calls);
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Transcript cursor overflow".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            0,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();

    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let send = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "Say hello".into(),
        "--json".into(),
    ])
    .unwrap();
    cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &send.command,
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let transcript = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument.clone(),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let run: RunId = serde_json::from_value(transcript["run"].clone()).unwrap();
    let snapshot_cursor: EventCursor =
        serde_json::from_value(transcript["snapshot_cursor"].clone()).unwrap();
    let overflow_cursor =
        TranscriptCursor::new(project, run, Some(u64::MAX), u64::MAX, snapshot_cursor);
    let overflow_command = parse_args(&[
        "seat".into(),
        seat_argument.clone(),
        "transcript".into(),
        "--cursor".into(),
        serde_json::to_string(&overflow_cursor).unwrap(),
    ])
    .unwrap();
    let overflow_result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &overflow_command.command,
    )
    .await
    .unwrap();

    assert_eq!(
        overflow_result["partial_error"],
        "transcript_cursor_invalid"
    );
    assert!(overflow_result["restart_required"].as_bool().unwrap());
    assert_eq!(overflow_result["next_cursor"], serde_json::Value::Null);
    assert_eq!(overflow_result["snapshot_cursor"], serde_json::Value::Null);
    assert_eq!(
        overflow_result["high_water_sequence"],
        serde_json::Value::Null
    );
    assert_eq!(overflow_result["messages"], serde_json::json!([]));

    let reread = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::SeatTranscript {
            seat: seat_argument,
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(reread["run"], transcript["run"]);
    assert_eq!(reread["messages"], transcript["messages"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
