use super::*;
use hull_runtime::testing::ScriptedProvider;

#[tokio::test]
async fn cli_send_reports_output_limit_without_publishing_partial_answer() {
    let directory = TempDir::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![vec![
        Ok(ProviderEvent::TextDelta("unfinished response".into())),
        Ok(ProviderEvent::Usage(hull_core::TokenUsage {
            input: 7,
            output: 16,
            ..Default::default()
        })),
        Err(ProviderError::MaxTokens {
            max_output_tokens: 16,
        }),
    ]]));
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-test-provider"),
            name: "Truncation fixture".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Output limit".into(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Builder".into(),
            "implementer".into(),
        )
        .await
        .unwrap();
    let request = parse_args(&[
        "seat".into(),
        seat.to_string(),
        "send".into(),
        "--route".into(),
        "cli-test-route".into(),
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
    assert_eq!(
        provider.requests(|requests| requests[0].max_output_tokens),
        Some(16)
    );
    assert!(error.contains("was created with the full request saved"));
    assert!(error.contains(
        "execution outcome is unknown: provider operation failed: The response reached its 16-token limit. Increase the output limit or ask for a shorter response."
    ));
    assert!(error.contains("before resubmitting"));
    assert!(
        !error.contains("The provider returned an unexpected response. Try again in a moment.")
    );
    let usage = runtime
        .usage_totals(project, hull_core::UsageBy::Seat)
        .await
        .unwrap();
    assert!(usage.iter().any(|totals| totals.output_tokens == 16));
    if let Some(run) = runtime
        .latest_run_for_seat(Some(project), seat)
        .await
        .unwrap()
    {
        let transcript = runtime
            .transcript_page(Some(project), run, None, 100, 64 * 1024)
            .await
            .unwrap();
        assert!(transcript.records.is_empty());
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
