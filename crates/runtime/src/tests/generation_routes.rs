use super::*;

#[tokio::test]
async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![with_usage(
            vec![Ok(ProviderEvent::Incomplete)],
            7,
            3,
        )])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(16),
            },
            Vec::new(),
            None,
        )
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .expect("the incomplete run remains readable");
    assert_eq!(record.state, RunState::Failed);
    let usage = runtime
        .usage_totals(project, hull_core::UsageBy::Seat)
        .await
        .unwrap();
    assert!(
        usage
            .iter()
            .any(|totals| totals.input_tokens == 7 && totals.output_tokens == 3)
    );
    let view = runtime.seat_view_snapshot(project, 10).await.unwrap();
    let seat_usage = view
        .seats
        .iter()
        .find(|view| view.seat == seat)
        .unwrap()
        .usage;
    assert_eq!(
        (seat_usage.responses, seat_usage.priced_responses),
        (1, 0),
        "an unpriced route reaches the seat view as tokens only"
    );
    let transcript = runtime
        .transcript_page(Some(project), run, None, 100, 64 * 1024)
        .await
        .unwrap();
    assert!(transcript.blocks.is_empty());
}

#[tokio::test]
async fn a_failed_task_can_be_explicitly_retried_with_its_history() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        vec![Ok(ProviderEvent::Incomplete)],
        durable_answer(),
    ]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let (project, seat, task) = (ProjectId::new(), SeatId::new(), TaskId::new());
    create_project_and_task(&runtime, project, seat, task).await;
    let execution = |run| crate::SeatMessageExecution {
        run,
        work: Some((Scope::new(project, None, None).unwrap(), task)),
        route: RouteId::from("scripted-route"),
        max_output_tokens: Some(16),
    };
    let first = RunId::new();
    assert!(matches!(
        runtime
            .generate(seat, execution(first), Vec::new(), None)
            .await,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    let second = RunId::new();
    runtime
        .generate(
            seat,
            execution(second),
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "retry after the recorded failure".into(),
                }],
            )],
            None,
        )
        .await
        .unwrap();
    let first_record = runtime
        .run_record(Some(project), first)
        .await
        .unwrap()
        .unwrap();
    let second_record = runtime
        .run_record(Some(project), second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_record.state, RunState::Failed);
    assert!(
        first_record
            .error
            .as_deref()
            .is_some_and(|reason| !reason.is_empty())
    );
    assert_eq!(second_record.state, RunState::Completed);
    let runs = runtime
        .store_call(move |store| store.seat_recent_runs(Some(project), seat, None, 10))
        .await
        .unwrap();
    assert_eq!(runs[0].run, second);
    assert_eq!(runs[0].retry_of, Some(first));
    assert_eq!(runs[1].run, first);
    assert_eq!(provider.request_count(), 2);
}

#[tokio::test]
async fn unconfigured_route_is_rejected_before_provider_dispatch_or_run_creation() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = RunId::new();
    let result = runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("not-configured"),
                max_output_tokens: Some(16),
            },
            Vec::new(),
            None,
        )
        .await;
    assert!(matches!(result, Err(RuntimeError::UnknownRoute)));
    assert_eq!(provider.request_count(), 0);
    assert!(
        runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn usage_rows_store_the_uncached_input_the_provider_reported_whatever_the_route_id() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![vec![
            Ok(ProviderEvent::Usage(hull_core::TokenUsage {
                input: 10,
                output: 3,
                cache_read: Some(90),
                cache_write: Some(0),
                cache_write_details: None,
            })),
            Ok(ProviderEvent::Incomplete),
        ]])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    drop(
        runtime
            .generate(
                seat,
                crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(16),
                },
                Vec::new(),
                None,
            )
            .await,
    );
    let totals = runtime
        .usage_totals(project, hull_core::UsageBy::Seat)
        .await
        .unwrap();
    assert_eq!(
        (totals[0].input_tokens, totals[0].cache_read_tokens),
        (10, 90)
    );
    assert_eq!(totals[0].cache_hit_percent(), Some(90));
}
