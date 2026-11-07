use super::*;
use crate::{CompactContextInput, RuntimeCommand, ShutdownMode};
use hull_core::{DomainEvent, EventCursor};

#[tokio::test]
async fn empty_cli_seat_send_creates_no_task() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Empty send test".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();

    let error = send(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &seat.to_string(),
        " \n\t ",
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("no task was created"));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(
        !events
            .events
            .iter()
            .any(|event| matches!(event.event, DomainEvent::TaskCreated { .. }))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_reports_when_another_hull_owns_the_store() {
    let directory = tempfile::tempdir().unwrap();
    let store = hull_store::Store::open(directory.path().join("hull.sqlite")).unwrap();

    let error = match open_runtime(directory.path()).await {
        Err(error) => error,
        Ok((runtime, _)) => {
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            panic!("a second CLI Runtime must not open the owned Store");
        }
    };
    assert_eq!(error.to_string(), STORE_COORDINATOR_BUSY_MESSAGE);
    let help_error = match open_help_runtime(directory.path()).await {
        Err(error) => error,
        Ok((runtime, _)) => {
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            panic!("local help must not open a Store owned by another Hull");
        }
    };
    assert_eq!(help_error.to_string(), STORE_COORDINATOR_BUSY_MESSAGE);
    drop(store);
}

#[tokio::test]
async fn cli_compact_requires_a_target_seat_and_does_not_create_a_task() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let artifact_root = directory.path().join("artifacts");

    let error = send(
        &runtime,
        project,
        &artifact_root,
        "not-a-seat-id",
        "/compact Preserve the unresolved migration decision",
        None,
        None,
        None,
        None,
    )
    .await
    .expect_err("compact must not fall through to task creation");

    assert!(error.to_string().to_lowercase().contains("seat"));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(
        !events
            .events
            .iter()
            .any(|event| matches!(event.event, DomainEvent::TaskCreated { .. }))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn undo_rejects_a_missing_seat() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let missing_seat = SeatId::new().to_string();

    let error = undo(&runtime, project, directory.path(), &missing_seat)
        .await
        .expect_err("undo for a missing seat must fail");

    assert_eq!(error.to_string(), "seat was not found in this project");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn compact_without_a_default_route_reports_the_compact_requirement() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Compact target".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let artifact_root = directory.path().join("artifacts");

    let error = send(
        &runtime,
        project,
        &artifact_root,
        &seat.to_string(),
        "/compact",
        None,
        None,
        None,
        None,
    )
    .await
    .expect_err("compact without a route must fail before provider dispatch");

    assert_eq!(
        error.to_string(),
        "compact needs a default route in provider-routes.json or --route ID"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn failed_compact_releases_its_acquired_owner_for_the_next_send() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::tests::test_runtime(directory.path());
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "failed-compact-owner-release".into(),
            root: Some(directory.path().to_path_buf()),
        })
        .await
        .unwrap();
    let seat = SeatId::new();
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

    let command = CommandId::new();
    let (owner, holder) =
        seat_send::acquire_compact_owner(&runtime, project, seat, command, Timestamp::now())
            .await
            .unwrap();
    let _error = compact::start(
        &runtime,
        CompactContextInput {
            command_id: command,
            project,
            seat,
            owner,
            route: hull_providers::RouteId::from("scripted-route"),
            what_to_keep: None,
            effort: None,
            max_output_tokens: None,
            cancellation: CancellationToken::new(),
        },
        Some(holder),
    )
    .await
    .expect_err("an empty completed history should fail compact without provider dispatch");

    let (next_owner, next_holder) = seat_send::acquire_compact_owner(
        &runtime,
        project,
        seat,
        CommandId::new(),
        Timestamp::now(),
    )
    .await
    .expect("a failed compact must not block the seat's next send");
    runtime
        .release_owner(project, next_owner, next_holder)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn compact_cli_recovers_reopened_project_before_acquiring_owner() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (runtime, reopened_project) = open_runtime(directory.path()).await.unwrap();
    assert_eq!(reopened_project, project);
    let (owner, holder) = seat_send::acquire_compact_owner(
        &runtime,
        project,
        seat,
        CommandId::new(),
        Timestamp::now(),
    )
    .await
    .expect("compact startup recovery should open the project before owner admission");
    runtime.release_owner(project, owner, holder).await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_workspace_uses_the_launch_directory_as_its_project_root() {
    let data_dir = tempfile::tempdir().unwrap();
    let launch_directory = env::current_dir().unwrap();
    let (runtime, project) = open_runtime(data_dir.path()).await.unwrap();
    let roster = runtime.project_roster(project, 1).await.unwrap();
    assert_eq!(
        roster.project.root.as_deref(),
        Some(launch_directory.as_path())
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn overlapping_cli_startup_setup_keeps_one_workspace_identity() {
    let data_dir = tempfile::tempdir().unwrap();
    let first_dir = data_dir.path().to_path_buf();
    let second_dir = first_dir.clone();

    let (first, second) = tokio::join!(
        tokio::task::spawn_blocking(move || load_or_create_project_id(&first_dir)),
        tokio::task::spawn_blocking(move || load_or_create_project_id(&second_dir)),
    );

    assert_eq!(first.unwrap().unwrap(), second.unwrap().unwrap());
}

#[tokio::test]
async fn cli_seat_turn_limit_updates_and_clears_durable_setting() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let seat = SeatId::new();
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
    let run = |value: &'static str| {
        let runtime = runtime.clone();
        let seat = seat.to_string();
        let artifact_root = directory.path().join("artifacts");
        async move {
            execute(
                &runtime,
                project,
                &artifact_root,
                &CliCommand::SeatTurnLimit {
                    seat,
                    limit: match value {
                        "default" => None,
                        "unlimited" => Some(SeatTurnLimit::Unlimited),
                        _ => Some(SeatTurnLimit::Limited(value.parse().unwrap())),
                    },
                },
            )
            .await
            .unwrap()
        }
    };

    assert_eq!(run("7").await["turn_limit"]["rounds"], 7);
    assert_eq!(run("unlimited").await["turn_limit"]["mode"], "unlimited");
    let default_setting = run("default").await["turn_limit"].clone();
    assert_eq!(default_setting, json!({ "mode": "default" }));
    assert_eq!(runtime.seat_turn_limit(seat).await.unwrap(), None);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_slash_send_uses_runtime_discovery_and_keeps_the_original_message() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    fs::create_dir_all(workspace.path().join(".agents/commands")).unwrap();
    fs::write(
        workspace.path().join(".agents/commands/review.md"),
        "Review the project request: $ARGUMENTS\n---\nThen summarize the findings.",
    )
    .unwrap();
    let (runtime, _) = open_runtime(data_dir.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Command fixture".to_owned(),
            root: Some(workspace.path().to_path_buf()),
        })
        .await
        .unwrap();

    let message = message_for_send(&runtime, project, "/review inspect logging")
        .await
        .unwrap();
    assert_eq!(message.content().len(), 2);
    assert!(matches!(
        &message.content()[0],
        ContentBlock::Text { text } if text.contains("Review the project request: inspect logging")
            && text.contains("Then summarize the findings.")
    ));
    assert!(matches!(
        &message.content()[1],
        ContentBlock::Text { text } if text == "/review inspect logging"
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_seat_send_reports_malformed_command_definition_before_creating_task() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let command_path = workspace.path().join(".agents/commands/broken.md");
    fs::create_dir_all(command_path.parent().unwrap()).unwrap();
    fs::write(
        &command_path,
        "---\ndescription: missing closing delimiter\n",
    )
    .unwrap();
    let invalid_name_path = workspace.path().join(".agents/commands/Bad.md");
    fs::write(&invalid_name_path, "This command has an invalid filename.").unwrap();
    let (runtime, _) = open_runtime(data_dir.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Malformed command fixture".to_owned(),
            root: Some(workspace.path().to_path_buf()),
        })
        .await
        .unwrap();
    let seat = SeatId::new();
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

    let error = seat_send_error(
        &runtime,
        project,
        &data_dir.path().join("artifacts"),
        &seat.to_string(),
        "/broken run this",
    )
    .await
    .to_string();
    assert!(error.contains("/broken"));
    assert!(error.contains(&command_path.display().to_string()));
    assert!(
        error.contains("command frontmatter has an opening delimiter without a closing delimiter")
    );
    let invalid_name_error = seat_send_error(
        &runtime,
        project,
        &data_dir.path().join("artifacts"),
        &seat.to_string(),
        "/bad run this",
    )
    .await
    .to_string();
    assert!(invalid_name_error.contains("/bad"));
    assert!(invalid_name_error.contains(&invalid_name_path.display().to_string()));
    assert!(invalid_name_error.contains("command filename must use lowercase letters"));
    let unknown_error = seat_send_error(
        &runtime,
        project,
        &data_dir.path().join("artifacts"),
        &seat.to_string(),
        "/unknown run this",
    )
    .await
    .to_string();
    assert_eq!(unknown_error, "command is not available");
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(
        !events
            .events
            .iter()
            .any(|event| matches!(event.event, DomainEvent::TaskCreated { .. }))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn seat_send_error(
    runtime: &Runtime,
    project: ProjectId,
    artifact_root: &std::path::Path,
    seat: &str,
    input: &str,
) -> CliError {
    send(
        runtime,
        project,
        artifact_root,
        seat,
        input,
        None,
        None,
        None,
        None,
    )
    .await
    .unwrap_err()
}

#[tokio::test]
async fn cli_send_rejects_paused_seat_without_held_artifact() {
    let data_dir = tempfile::tempdir().unwrap();
    let (runtime, project) = open_runtime(data_dir.path()).await.unwrap();
    let seat = SeatId::new();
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
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                DeliveryPolicy::Paused,
            )
        })
        .await
        .unwrap();

    let artifact_root = data_dir.path().join("artifacts");
    let error = send(
        &runtime,
        project,
        &artifact_root,
        &seat.to_string(),
        "Keep this request until delivery resumes",
        None,
        None,
        None,
        None,
    )
    .await
    .expect_err("paused sends must not be staged as held deliveries");

    assert!(error.to_string().contains("delivery is paused"));
    assert!(!artifact_root.join("cli/held").exists());
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(
        !events
            .events
            .iter()
            .any(|event| matches!(event.event, DomainEvent::TaskCreated { .. }))
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn open_runtime_loads_host_provider_routes_without_credentials() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        crate::host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
    )
    .unwrap();

    let (runtime, project) = open_runtime(directory.path()).await.unwrap();
    let status = execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &CliCommand::Status,
    )
    .await
    .unwrap();
    assert_eq!(status["project"], project.to_string());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pipe_start_ensures_native_seat_for_one_shot_delivery() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        crate::host_provider_routes_path(directory.path()),
        r#"{"default_route":"main","routes":[{"id":"main","provider_id":"openai-main","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6"}]}"#,
    )
    .unwrap();
    let (runtime, project) = open_runtime(directory.path()).await.unwrap();

    let seat = runtime
        .ensure_native_seat_for_start(crate::EnsureNativeSeatForStart {
            request_id: CommandId::new(),
            project,
            candidate_seat: SeatId::new(),
            explicitly_selected_seat: None,
        })
        .await
        .unwrap()
        .seat;
    let snapshot = runtime
        .seat_view_snapshot(project, ROSTER_LIMIT)
        .await
        .unwrap();
    let view = snapshot
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    assert_eq!(
        view.delivery.desired_policy,
        ViewAvailability::Available(DeliveryPolicy::Automatic)
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn pipe_input_combines_piped_context_and_prompt_without_accepting_empty_input() {
    assert_eq!(
        resolve_pipe_input(Some("review this"), " diff ").unwrap(),
        "Context from stdin:\ndiff\n\nreview this"
    );
    assert_eq!(resolve_pipe_input(None, " hi ").unwrap(), "hi");
    let error = resolve_pipe_input(Some("  "), "\n").unwrap_err();
    assert_eq!(
        error.to_string(),
        "pipe mode needs a non-empty prompt or stdin input"
    );
}

#[test]
fn pipe_usage_delta_reads_tagged_available_seat_usage() {
    let before = json!({
        "availability": "available",
        "value": {
            "status": "known",
            "token_coverage": "complete",
            "tokens": {"input": 2, "output": 3, "cache_read": 0, "cache_write": 0},
            "cost_coverage": "complete",
            "costs": [{"currency": "USD", "micros": 10}]
        }
    });
    let after = json!({
        "availability": "available",
        "value": {
            "status": "known",
            "token_coverage": "complete",
            "tokens": {"input": 5, "output": 8, "cache_read": 1, "cache_write": 0},
            "cost_coverage": "complete",
            "costs": [{"currency": "USD", "micros": 25}]
        }
    });
    let delta = usage_delta(&before, &after);
    assert_eq!(delta["tokens"]["input"], 3);
    assert_eq!(delta["tokens"]["output"], 5);
    assert_eq!(delta["costs"][0]["micros"], 15);
}

#[test]
fn pipe_usage_delta_omits_counters_when_the_previous_value_is_unknown() {
    let before = json!({
        "availability": "available",
        "value": {
            "tokens": {"input": 4, "output": 2, "cache_read": null}
        }
    });
    let after = json!({
        "availability": "available",
        "value": {
            "tokens": {"input": 7, "output": 3, "cache_read": 5}
        }
    });

    let delta = usage_delta(&before, &after);

    assert_eq!(delta["tokens"]["input"], 3);
    assert_eq!(delta["tokens"]["output"], 1);
    assert!(delta["tokens"].get("cache_read").is_none());
}
