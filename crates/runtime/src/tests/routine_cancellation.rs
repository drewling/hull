use super::*;
use futures_util::stream;
use hull_core::{
    ArtifactRef, ContentHash, DomainEvent, EventCursor, MissedRunPolicy, NextDue,
    NominalScheduledOccurrenceKey, PinnedRoutineWork, ProjectRelativePath, Recurrence,
    RoutineDefinition, RoutineId, RoutineRevision, SourceRevision, Timestamp,
};
use hull_store::CreateRoutineInput;

struct RoutineCancellationProvider {
    calls: Arc<AtomicUsize>,
    own_routine: RoutineId,
    foreign_routine: RoutineId,
    observed_results: Arc<Mutex<Vec<(String, String)>>>,
}

impl Provider for RoutineCancellationProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        let own_routine = self.own_routine;
        let foreign_routine = self.foreign_routine;
        let observed_results = self.observed_results.clone();
        Box::pin(async move {
            if invocation == 3 {
                *observed_results
                    .lock()
                    .map_err(|_| ProviderError::Transient)? = tool_results(&request);
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta(
                        "routine cancellation checks complete".into(),
                    )),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }

            let routine = match invocation {
                0 => foreign_routine,
                1 => RoutineId::new(),
                _ => own_routine,
            };
            let name = "project.cancel_own_routine";
            if !request.tools().iter().any(|tool| tool.name == name) {
                return Err(ProviderError::Transient);
            }
            let arguments = serde_json::json!({ "routine_id": routine.to_string() });
            let provider_call_id = ProviderCallId::new(format!("routine-cancel-{invocation}"))
                .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.into(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: name.into(),
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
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
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_results = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(RoutineCancellationProvider {
        calls: calls.clone(),
        own_routine,
        foreign_routine,
        observed_results: observed_results.clone(),
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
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

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Cancel the requested routine only if it belongs to your seat",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    assert_tool_results(&observed_results, foreign_routine);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_persisted_cancellation(root.path(), project, seat, own_routine, foreign_routine);
}

fn assert_tool_results(
    observed_results: &Mutex<Vec<(String, String)>>,
    foreign_routine: RoutineId,
) {
    let results = observed_results.lock().unwrap();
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
    seat: SeatId,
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
    let deletion_events = store
        .events_after(project, EventCursor::ZERO, 10_000)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| {
            matches!(
                &event.event,
                DomainEvent::RoutineDeleted { routine, .. } if *routine == own_routine
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(deletion_events.len(), 1);
    assert_eq!(deletion_events[0].actor, Actor::Seat(seat));
    assert!(
        store
            .events_after(project, EventCursor::ZERO, 10_000)
            .unwrap()
            .events
            .into_iter()
            .all(|event| !matches!(
                &event.event,
                DomainEvent::RoutineDeleted { routine, .. } if *routine == foreign_routine
            ))
    );
}

fn tool_results(request: &ProviderRequest) -> Vec<(String, String)> {
    request
        .messages()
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
    let at = Timestamp::from_utc("2099-01-01T00:00:00Z".parse().unwrap());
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
            },
            source_revision: SourceRevision::new(
                ProjectRelativePath::new("plans/source.md").unwrap(),
                ContentHash::sha256(b"routine cancellation fixture"),
            ),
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
