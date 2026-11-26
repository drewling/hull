use super::*;

fn runtime_with_context_model(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let provider_id = ProviderId::from("openai");
    let route = Route::new(
        RouteId::from("scripted-route"),
        provider_id.clone(),
        "https://example.invalid",
        "gpt-6-luna",
        None,
    );
    let provider = ProviderRegistration {
        id: provider_id,
        name: "scripted context fixture".to_owned(),
        adapter,
    };
    Runtime::new(store, root.join("artifacts"), vec![route], vec![provider]).unwrap()
}

async fn generate_hull_response(
    runtime: &Runtime,
    run: RunId,
    text: &str,
) -> (Result<(), RuntimeError>, Vec<ProvisionalOutput>) {
    let delivery = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: hull_core::Message::new(
                    MessageId::new(),
                    hull_core::Role::User,
                    vec![hull_core::ContentBlock::Text {
                        text: text.to_owned(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run,
                    work: None,
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let crate::RunHandle {
        admitted,
        completion,
        mut deltas,
    } = delivery;
    let admission = admitted.await.unwrap();
    let result = match admission {
        Ok(_) => completion.await.unwrap(),
        Err(error) => Err(error),
    };
    let events = drain_provisional(&mut deltas);
    (result, events)
}

fn context_updates(events: &[ProvisionalOutput]) -> Vec<ContextUsageState> {
    events
        .iter()
        .filter_map(|event| event.context_usage)
        .collect()
}

fn drain_provisional(
    receiver: &mut tokio::sync::mpsc::Receiver<ProvisionalOutput>,
) -> Vec<ProvisionalOutput> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn provisional_sequence_increases_across_provider_responses_in_one_run() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("list", "list_projects", serde_json::json!({})),
        text_turn("finished"),
    ]));
    let runtime = runtime_with_context_model(root.path(), provider.clone());
    let (result, events) = generate_hull_response(&runtime, RunId::new(), "List projects").await;
    result.unwrap();
    assert_eq!(provider.request_count(), 2);
    assert!(events.len() >= 4);
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn context_usage_resets_at_response_boundaries_and_stays_unknown_when_usage_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let tokens = TokenUsage {
        input: 800_000,
        output: 24,
        cache_read: Some(100),
        cache_write: Some(0),
        cache_write_details: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![
        vec![
            Ok(ProviderEvent::TextDelta("measured".to_owned())),
            Ok(ProviderEvent::Usage(tokens)),
            Ok(ProviderEvent::Completed),
        ],
        vec![
            Ok(ProviderEvent::TextDelta("usage omitted".to_owned())),
            Ok(ProviderEvent::Completed),
        ],
    ]));
    let runtime = runtime_with_context_model(root.path(), provider);
    let first_run = RunId::new();
    let (result, first_events) =
        generate_hull_response(&runtime, first_run, "report response usage").await;
    result.unwrap();
    assert_eq!(
        context_updates(&first_events),
        vec![
            ContextUsageState::Unknown,
            ContextUsageState::Reported(ContextUsageSnapshot {
                tokens,
                context_window_tokens: Some(1_050_000),
            }),
        ]
    );

    let second_run = RunId::new();
    let (result, second_events) =
        generate_hull_response(&runtime, second_run, "start response without usage").await;
    result.unwrap();
    assert_eq!(
        context_updates(&second_events),
        vec![ContextUsageState::Unknown, ContextUsageState::Unknown]
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn context_usage_stays_unknown_when_response_is_interrupted() {
    let root = tempfile::tempdir().unwrap();
    let tokens = TokenUsage {
        input: 800_000,
        output: 24,
        cache_read: Some(100),
        cache_write: Some(0),
        cache_write_details: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::Usage(tokens)),
        Ok(ProviderEvent::Incomplete),
    ]]));
    let runtime = runtime_with_context_model(root.path(), provider);
    let (result, events) =
        generate_hull_response(&runtime, RunId::new(), "interrupt after usage").await;
    assert!(result.is_err());
    assert_eq!(context_updates(&events), vec![ContextUsageState::Unknown]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn context_usage_is_not_published_for_project_seat_responses() {
    let root = tempfile::tempdir().unwrap();
    let tokens = TokenUsage {
        input: 800_000,
        output: 24,
        cache_read: Some(100),
        cache_write: Some(0),
        cache_write_details: None,
    };
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::TextDelta("worker response".to_owned())),
        Ok(ProviderEvent::Usage(tokens)),
        Ok(ProviderEvent::Completed),
    ]]));
    let runtime = runtime_with_context_model(root.path(), provider);
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let delivery = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat,
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "respond as a project seat".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let crate::RunHandle {
        admitted,
        completion,
        mut deltas,
    } = delivery;
    admitted.await.unwrap().unwrap();
    completion.await.unwrap().unwrap();
    assert!(context_updates(&drain_provisional(&mut deltas)).is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
