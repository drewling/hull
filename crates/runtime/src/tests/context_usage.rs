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
        ..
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
    let hull = runtime.hull_seat_id();
    assert_eq!(
        runtime.context_usage(hull, first_run),
        *context_updates(&first_events).last().unwrap(),
        "a view that missed the stream can still read the finished run's usage"
    );

    let second_run = RunId::new();
    let (result, second_events) =
        generate_hull_response(&runtime, second_run, "start response without usage").await;
    result.unwrap();
    assert_eq!(
        context_updates(&second_events),
        vec![ContextUsageState::Unknown, ContextUsageState::Unknown]
    );
    for run in [first_run, second_run] {
        assert_eq!(
            runtime.context_usage(hull, run),
            ContextUsageState::Unknown,
            "an earlier run's reading is never reused"
        );
    }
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
async fn reasoning_summary_streams_live_and_is_saved_with_the_reply() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::ReasoningSummaryDelta("Check ".to_owned())),
        Ok(ProviderEvent::ReasoningSummaryDelta(
            "the parser.".to_owned(),
        )),
        Ok(ProviderEvent::TextDelta("answer".to_owned())),
        Ok(ProviderEvent::Completed),
    ]]));
    let runtime = runtime_with_context_model(root.path(), provider);
    let run = RunId::new();
    let (result, events) = generate_hull_response(&runtime, run, "think first").await;
    result.unwrap();
    let live: String = events
        .iter()
        .map(|event| event.reasoning.as_str())
        .collect();
    assert_eq!(live, "Check the parser.");
    let page = runtime
        .transcript_page(None, run, None, 100, 64 * 1024)
        .await
        .unwrap();
    let reply = page
        .blocks
        .iter()
        .map(|block| &block.message)
        .find(|message| message.role() == hull_core::Role::Assistant)
        .expect("saved reply");
    assert_eq!(reply.reasoning_summary(), Some("Check the parser."));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
