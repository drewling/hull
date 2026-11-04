use super::*;

struct TruncatedReplyProvider;

impl Provider for TruncatedReplyProvider {
    fn capabilities(&self, _: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        assert_eq!(request.max_output_tokens(), Some(16));
        let max_output_tokens = request.max_output_tokens().unwrap_or_default();
        Box::pin(async move {
            Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("unfinished response".into())),
                Ok(ProviderEvent::Usage(hull_core::TokenUsage {
                    input: 7,
                    output: 16,
                    ..Default::default()
                })),
                Err(ProviderError::MaxTokens { max_output_tokens }),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn cli_send_reports_output_limit_without_publishing_partial_answer() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "Truncation fixture".into(),
            adapter: Arc::new(TruncatedReplyProvider),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Output limit".into(),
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
    let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
    let row = &snapshot.seats[0];
    let ViewAvailability::Available(generation) = row.generation else {
        panic!("fixture seat generation unavailable");
    };
    let ViewAvailability::Available(revision) = row.delivery.control_revision else {
        panic!("fixture seat revision unavailable");
    };
    runtime
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            generation,
            revision,
            DeliveryPolicy::Automatic,
        )
        .await
        .unwrap();
    let request = parse_args(&[
        "seat".into(),
        seat.to_string(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "--max-output-tokens".into(),
        "16".into(),
        "hi".into(),
        "--json".into(),
    ])
    .unwrap();
    let error = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &request.command,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("was created with the full request saved"));
    assert!(error.contains(
        "execution outcome is unknown: provider operation failed: The response reached its 16-token limit. Increase the output limit or ask for a shorter response."
    ));
    assert!(error.contains("before resubmitting"));
    assert!(
        !error.contains("The provider returned an unexpected response. Try again in a moment.")
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(events.events.iter().any(|envelope| matches!(
        &envelope.event,
        hull_core::DomainEvent::UsageRecorded { usage, .. }
            if usage.tokens.is_some_and(|tokens| tokens.output == 16)
    )));
    assert!(!events.events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::TranscriptCommitted { .. }
    )));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
