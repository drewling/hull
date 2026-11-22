use super::*;
use hull_core::CreateRoutineInput;
use hull_core::{
    ArtifactRef, ContentHash, MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey,
    PinnedRoutineWork, ProjectRelativePath, Recurrence, RoutineDefinition, RoutineId,
    RoutineRevision, Timestamp,
};

#[tokio::test]
async fn seat_can_cancel_only_its_routine_without_dispatching_or_leaking_foreign_data() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let other_seat = SeatId::new();
    let task = TaskId::new();
    let own_routine = RoutineId::new();
    let foreign_routine = RoutineId::new();
    let cancel = |call_id: &str, routine: RoutineId| {
        tool_turn(
            call_id,
            "project.cancel_own_routine",
            serde_json::json!({ "routine_id": routine.to_string() }),
        )
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        cancel("routine-cancel-0", foreign_routine),
        cancel("routine-cancel-1", RoutineId::new()),
        cancel("routine-cancel-2", own_routine),
        text_turn("routine cancellation checks complete"),
    ]));
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_cancel_own_routine(project)],
    );
    create_project_and_task(&runtime, project, seat, task).await;
    create_test_seat(&runtime, project, other_seat).await;

    let own_definition = routine_definition(project, seat, own_routine, "My private routine");
    let foreign_definition = routine_definition(
        project,
        other_seat,
        foreign_routine,
        "Another seat's private routine",
    );
    runtime
        .store_call(move |store| {
            store.create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: own_definition,
            })?;
            store.create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: foreign_definition,
            })?;
            Ok(())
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
        "Cancel the requested routine only if it belongs to your seat",
        Some(32),
    )
    .await
    .unwrap();
    assert_eq!(provider.request_count(), 4);

    assert_tool_results(&provider, foreign_routine);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_persisted_cancellation(root.path(), project, own_routine, foreign_routine);
}

#[tokio::test]
async fn admitted_routine_tools_finish_during_drain() {
    let root = tempfile::tempdir().unwrap();
    let (project, seat, task, own_routine) = (
        ProjectId::new(),
        SeatId::new(),
        TaskId::new(),
        RoutineId::new(),
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_calls_turn(&[
                ("list", "project.list_own_routines", serde_json::json!({})),
                (
                    "cancel",
                    "project.cancel_own_routine",
                    serde_json::json!({ "routine_id": own_routine.to_string() }),
                ),
                (
                    "create",
                    "project.create_own_routine",
                    serde_json::json!({
                        "title": "Check later",
                        "instruction": "Look at the board.",
                        "at": "2099-02-01T00:00:00Z",
                    }),
                ),
            ]),
            text_turn("done"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![
            ToolRegistration::project_list_own_routines(project),
            ToolRegistration::project_cancel_own_routine(project),
            ToolRegistration::project_create_own_routine(project),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;
    let definition = routine_definition(project, seat, own_routine, "My routine");
    runtime
        .store_call(move |store| {
            store.create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition,
            })
        })
        .await
        .unwrap();
    let running = runtime.clone();
    let turn = tokio::spawn(async move {
        generate_command(
            &running,
            CommandId::new(),
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Tidy my routines",
            Some(32),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let shutdown = runtime.shutdown(ShutdownMode::Drain);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    let results = provider.requests(|requests| tool_results(&requests[1]));
    let outcomes: Vec<&str> = results.iter().map(|(code, _)| code.as_str()).collect();
    assert_eq!(outcomes, ["success", "success", "success"], "{results:?}");
    release.notify_one();
    turn.await.unwrap().unwrap();
    shutdown.await.unwrap();
}

fn assert_tool_results(provider: &ScriptedProvider, foreign_routine: RoutineId) {
    let results = provider.requests(|requests| tool_results(&requests[3]));
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].0, "routine_not_found_or_not_owned");
    assert_eq!(results[0], results[1]);
    assert!(!results[0].1.contains(&foreign_routine.to_string()));
    assert!(!results[0].1.contains("Another seat's private routine"));
    assert!(
        results[2]
            .1
            .contains("No further scheduled runs will be admitted")
    );
    assert!(
        results[2]
            .1
            .contains("Work already admitted or running is not interrupted")
    );
}

fn assert_persisted_cancellation(
    data_dir: &std::path::Path,
    project: ProjectId,
    own_routine: RoutineId,
    foreign_routine: RoutineId,
) {
    let store = Store::open(data_dir.join("store.sqlite")).unwrap();
    assert!(
        store
            .routine(project, own_routine)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    );
    assert!(
        store
            .routine(project, foreign_routine)
            .unwrap()
            .unwrap()
            .deleted_at
            .is_none()
    );
}

fn tool_results(request: &RecordedRequest) -> Vec<(String, String)> {
    request
        .messages
        .iter()
        .flat_map(hull_core::Message::content)
        .filter_map(|block| {
            let ContentBlock::ToolResult(result) = block else {
                return None;
            };
            match result.outcome() {
                ToolOutcome::Error { code, message } => Some((code.clone(), message.clone())),
                ToolOutcome::Success { content } => Some((
                    "success".to_owned(),
                    content
                        .iter()
                        .filter_map(|block| match block {
                            ContentBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                )),
                _ => Some(("other".to_owned(), String::new())),
            }
        })
        .collect()
}

fn routine_definition(
    project: ProjectId,
    target: SeatId,
    id: RoutineId,
    outcome: &str,
) -> RoutineDefinition {
    let revision = RoutineRevision::FIRST;
    let at = Timestamp::from_utc("2099-01-01T00:00:00Z".parse().unwrap()).unwrap();
    let path = ProjectRelativePath::new(format!(".hull/work-inputs/{id}.json")).unwrap();
    RoutineDefinition {
        id,
        revision,
        scope: Scope::new(project, None, None).unwrap(),
        target,
        work: PinnedRoutineWork {
            outcome: outcome.to_owned(),
            done_condition: "The routine is complete".into(),
            payload: ArtifactRef {
                path: path.clone(),
                content_hash: ContentHash::sha256(outcome.as_bytes()),
                media_type: Some("application/json".into()),
                integrity_commitment: None,
            },
        },
        recurrence: Recurrence::OneOff { at },
        enabled: true,
        missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
        paused_ranges: Vec::new(),
        next_due: Some(NextDue {
            nominal: NominalScheduledOccurrenceKey::OneOff {
                routine: id,
                revision,
                at,
            },
            resolved_at: Some(at),
        }),
    }
}
