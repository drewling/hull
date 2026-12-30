use super::*;
use hull_core::CreateRoutineInput;
use hull_core::{
    MissedRunPolicy, NextDue, NominalScheduledOccurrenceKey, PinnedRoutineWork, Recurrence,
    RoutineDefinition, RoutineId, RoutineRevision, Timestamp,
};

#[tokio::test]
async fn routine_target_accepts_a_project_seat_name_or_id_only() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
    );
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let builder = SeatId::new();
    let outsider = SeatId::new();
    fs::create_dir(root.path().join("project")).unwrap();
    fs::create_dir(root.path().join("other")).unwrap();
    runtime
        .create_project(
            project,
            "routine fixture".into(),
            root.path().join("project"),
        )
        .await
        .unwrap();
    runtime
        .create_project(
            other_project,
            "other fixture".into(),
            root.path().join("other"),
        )
        .await
        .unwrap();
    runtime
        .create_seat(project, builder, "Builder".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .create_seat(other_project, outsider, "Outsider".into(), "worker".into())
        .await
        .unwrap();

    for (target, found) in [
        (" builder ".to_owned(), Some(builder)),
        (builder.to_string(), Some(builder)),
        ("missing".to_owned(), None),
        (outsider.to_string(), None),
    ] {
        let resolved =
            crate::tools::routine::resolve_routine_target(&runtime, project, &target).await;
        assert_eq!(resolved.unwrap(), found, "{target}");
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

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
                scheduled_at: Timestamp::now(),
                definition: own_definition,
            })?;
            store.create_routine(CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition: foreign_definition,
            })?;
            Ok(())
        })
        .await
        .unwrap();

    run_task(
        &runtime,
        RunId::new(),
        project,
        task,
        seat,
        "Cancel the requested routine only if it belongs to your seat",
        32,
    )
    .await
    .unwrap();
    assert_eq!(provider.request_count(), 4);

    assert_tool_results(&provider, foreign_routine);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_persisted_cancellation(root.path(), project, own_routine, foreign_routine);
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
    RoutineDefinition {
        runs_started: 0,
        id,
        revision,
        scope: Scope::of_project(project),
        target,
        work: PinnedRoutineWork {
            outcome: outcome.to_owned(),
            done_condition: Some("The routine is complete".into()),
            instruction: "Review the work".into(),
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
        report_requested: false,
    }
}

#[tokio::test]
async fn chat_changes_only_the_selected_duplicate_and_rejects_a_stale_delete() {
    use crate::{DeliverSeatMessageInput, SeatMessageExecution};
    let root = tempfile::tempdir().unwrap();
    let (project, seat, other) = (ProjectId::new(), SeatId::new(), SeatId::new());
    let (id, duplicate) = (RoutineId::new(), RoutineId::new());
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "list",
            "code_mode",
            serde_json::json!({"code":"return (await tools.list_routines({})).json"}),
        ),
        tool_turn(
            "edit",
            "change_routine",
            serde_json::json!({"routine_id":id,"revision":1,"action":"edit","title":"Friday review","report_requested":true,"schedule":{"schedule_kind":"weekly","weekdays":[5],"time":"09:00","timezone":"UTC"},"runs":6}),
        ),
        tool_turn(
            "stale",
            "change_routine",
            serde_json::json!({"routine_id":id,"revision":1,"action":"delete"}),
        ),
        text_turn("changed"),
        tool_turn(
            "delete",
            "change_routine",
            serde_json::json!({"routine_id":id,"revision":2,"action":"delete"}),
        ),
        text_turn("deleted"),
    ]));
    let runtime = test_runtime_with_tools(root.path(), provider.clone(), vec![]);
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    create_test_seat(&runtime, project, other).await;
    assert!(
        runtime
            .scope_tool(Some(project), "change_routine")
            .unwrap()
            .is_none()
    );
    for (seat, id) in [(seat, id), (other, duplicate)] {
        runtime
            .create_routine(CreateRoutineInput {
                scheduled_at: Timestamp::now(),
                definition: routine_definition(project, seat, id, "Weekly review"),
            })
            .await
            .unwrap();
    }
    runtime
        .set_routine_paused(hull_core::SetRoutinePausedInput {
            routine: id,
            paused_at: Timestamp::now(),
            paused: true,
        })
        .await
        .unwrap();
    let tell = async |text: &str| {
        runtime
            .send_to_seat(DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, text),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    max_output_tokens: None,
                },
            })
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
    };
    tell("Move that review to Friday and deliver six reports.").await;
    let selected = runtime.routine(project, id).await.unwrap().unwrap();
    assert!(selected.deleted_at.is_none());
    let d = selected.definition;
    assert_eq!(d.work.outcome, "Friday review");
    assert_eq!(d.work.instruction, "Review the work");
    assert!(d.report_requested && !d.enabled && d.next_due.is_some());
    assert_eq!(d.recurrence.limit(), hull_core::IntervalLimit::Runs(6));
    provider.requests(|requests| {
        let listed = format!("{:?}", requests[1].messages);
        assert!(
            listed.contains(&duplicate.to_string()) && listed.contains(&id.to_string()),
            "{listed}"
        );
        assert!(format!("{:?}", requests[3].messages).contains("routine_changed"));
    });
    tell("Delete that Friday review.").await;
    assert!(
        runtime
            .routine(project, id)
            .await
            .unwrap()
            .unwrap()
            .deleted_at
            .is_some()
    );
    let untouched = runtime.routine(project, duplicate).await.unwrap().unwrap();
    assert!(untouched.deleted_at.is_none());
    assert_eq!(untouched.definition.revision, RoutineRevision::FIRST);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
