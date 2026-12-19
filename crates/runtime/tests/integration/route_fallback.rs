use hull_core::{ContentBlock, ProjectId, RunId, RunState, Scope, SeatId, TaskId};
use hull_providers::{ProviderError, ProviderEvent, ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    ShutdownMode,
    testing::{ScriptedProvider, Turn, text_turn, tool_turn},
};
use std::{sync::Arc, time::Duration};

async fn runtime(
    root: &std::path::Path,
    aliases: usize,
    turns: Vec<Turn>,
    fallback_turns: Vec<Turn>,
) -> (Runtime, Arc<ScriptedProvider>, Arc<ScriptedProvider>) {
    let primary = Arc::new(ScriptedProvider::new(turns));
    let fallback = Arc::new(ScriptedProvider::new(fallback_turns));
    let providers = [("primary", primary.clone()), ("fallback", fallback.clone())];
    let mut routes: Vec<_> = providers
        .iter()
        .map(|(name, _)| {
            Route::new(
                RouteId::from(*name),
                ProviderId::from(*name),
                format!("https://{name}.invalid"),
                "scripted-model",
                None,
            )
        })
        .collect();
    for index in 0..aliases {
        routes.insert(
            1,
            Route::new(
                RouteId::from(format!("alias-{index}").as_str()),
                ProviderId::from("primary"),
                "https://primary.invalid/",
                format!("model-{index}"),
                None,
            ),
        );
    }
    let configured_routes = routes.iter().map(|route| route.id.clone()).collect();
    let registrations = providers
        .into_iter()
        .map(|(name, adapter)| ProviderRegistration {
            id: ProviderId::from(name),
            name: name.into(),
            adapter,
        })
        .collect();
    let runtime = Runtime::open_with_providers(root, routes, registrations)
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("primary")),
            configured_routes,
            request_defaults: [("primary", "low", 250), ("fallback", "high", 900)]
                .map(|(id, effort, max)| {
                    (
                        RouteId::from(id),
                        hull_runtime::ProviderRequestDefaults {
                            effort: Some(effort.to_owned()),
                            max_output_tokens: Some(max),
                        },
                    )
                })
                .into(),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    (runtime, primary, fallback)
}

fn message(run: RunId, seat: SeatId) -> DeliverSeatMessageInput {
    crate::chat_input(seat, "primary", run, "Hello")
}

#[tokio::test(start_paused = true)]
async fn connection_backoff_takes_a_correction_or_stop_before_retrying() {
    for stop in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            0,
            vec![vec![Err(ProviderError::Transient)], text_turn("Recovered")],
            vec![],
        )
        .await;
        let seat = runtime.hull_seat_id();
        let run = RunId::new();
        let mut activity = runtime.prepare_tool_activity(run).unwrap();
        let delivery = runtime
            .send_to_seat_with_cancellation(
                message(run, seat),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        let retry = activity
            .receiver_mut()
            .wait_for(|snapshot| snapshot.description.is_some())
            .await
            .unwrap()
            .clone();
        assert_eq!(retry.description.as_deref(), Some("Retry 1 after 5s"));
        assert_eq!(primary.request_count(), 1);
        if stop {
            runtime.cancel(run).await.unwrap();
            assert!(delivery.wait_for_completion().await.is_err());
            assert_eq!(primary.request_count(), 1);
        } else {
            let correction = RunId::new();
            let queued = runtime
                .send_to_seat_with_cancellation(
                    crate::chat_input(seat, "primary", correction, "Use the corrected figures"),
                    tokio_util::sync::CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(runtime.steer_queued_seat_message(correction).unwrap());
            tokio::time::advance(Duration::from_secs(5)).await;
            delivery.wait_for_completion().await.unwrap();
            assert!(matches!(
                queued.admitted.await.unwrap(),
                Err(hull_runtime::RuntimeError::RunSteered)
            ));
            primary.requests(|requests| {
                assert_eq!(requests.len(), 2);
                assert_eq!(requests[1].messages.iter().flat_map(|message| message.content()).filter(|block| matches!(block, ContentBlock::Text {text} if text.contains("Use the corrected figures"))).count(), 1);
            });
        }
        assert_eq!(fallback.request_count(), 0);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn project_task_fallback_preserves_task_lineage_and_records_notice() {
    // Retries that fit the recovery budget come first; a Retry-After beyond it switches at once.
    let long_wait = ProviderError::RateLimited {
        retry_after: Some(Duration::from_secs(300)),
    };
    for (failures, primary_requests) in
        [(vec![ProviderError::Transient; 5], 5), (vec![long_wait], 1)]
    {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            40,
            failures.into_iter().map(|error| vec![Err(error)]).collect(),
            vec![text_turn("Recovered")],
        )
        .await;
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        runtime
            .create_project(project, "Project".into(), root.path().to_path_buf())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .create_task(project, task, "Work".into(), seat)
            .await
            .unwrap();
        let run = RunId::new();
        let mut input = message(run, runtime.hull_seat_id());
        input.seat = seat;
        input.execution.work = Some((Scope::new(project, None, None).unwrap(), task));
        runtime
            .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
        let record = runtime
            .run_record(Some(project), run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.attempt.get(), 2);
        assert_eq!(record.route_id, "fallback");
        assert_eq!(record.state, RunState::Completed);
        assert_eq!(
            (primary.request_count(), fallback.request_count()),
            (primary_requests, 1)
        );
        let transcript = runtime
            .transcript_page(Some(project), run, None, 100, 65536)
            .await
            .unwrap();
        assert!(transcript.blocks.iter().flat_map(|block| block.message.content()).any(|content| matches!(content, ContentBlock::Text { text } if text.contains("Hull couldn't get a response from scripted-model"))));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn fallback_continues_after_earlier_tool_work_without_replaying_it() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        0,
        vec![
            tool_turn("dispatched", "list_projects", serde_json::json!({})),
            vec![Err(ProviderError::MaxTokens {
                max_output_tokens: 32,
            })],
        ],
        vec![text_turn("Recovered")],
    )
    .await;
    let run = RunId::new();
    runtime
        .send_to_seat_with_cancellation(
            message(run, runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!((primary.request_count(), fallback.request_count()), (2, 1));
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.state, RunState::Completed);
    assert_eq!(record.attempt.get(), 2);
    primary.requests(|requests| {
        assert_eq!(requests[1].max_output_tokens, Some(250));
        assert_eq!(requests[1].effort.as_deref(), Some("low"));
    });
    fallback.requests(|requests| {
        assert_eq!(requests[0].max_output_tokens, Some(900));
        assert_eq!(requests[0].effort.as_deref(), Some("high"));
        let results = requests[0]
            .messages
            .iter()
            .flat_map(|message| message.content())
            .filter(|block| matches!(block, ContentBlock::ToolResult(_)))
            .count();
        assert_eq!(results, 1, "the completed tool result is kept, not rerun");
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn fallback_never_replays_an_attempt_after_output_or_tool_activity() {
    let error = || Err(ProviderError::Transient);
    let mut partial_tool = tool_turn("pending", "list_projects", serde_json::json!({}));
    partial_tool.truncate(1);
    partial_tool.push(error());
    let scenarios = [
        vec![vec![
            Ok(ProviderEvent::TextDelta("partial".into())),
            error(),
        ]],
        vec![partial_tool],
    ];
    for turns in scenarios {
        let root = tempfile::tempdir().unwrap();
        let expected_calls = turns.len();
        let (runtime, primary, fallback) =
            runtime(root.path(), 0, turns, vec![text_turn("Recovered")]).await;
        let run = RunId::new();
        let _result = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await;
        assert_eq!(primary.request_count(), expected_calls);
        assert_eq!(fallback.request_count(), 0);
        let record = runtime.run_record(None, run).await.unwrap().unwrap();
        assert_eq!(record.attempt.get(), 1);
        assert_ne!(record.state, RunState::Completed);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn authentication_and_cancellation_do_not_fall_back() {
    for error in [ProviderError::Authentication, ProviderError::Cancelled] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            0,
            vec![vec![Err(error)]],
            vec![text_turn("Recovered")],
        )
        .await;
        let run = RunId::new();
        let _result = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await;
        assert_eq!(primary.request_count(), 1);
        assert_eq!(fallback.request_count(), 0);
        assert_ne!(
            runtime.run_record(None, run).await.unwrap().unwrap().state,
            RunState::Completed
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn cancelling_a_held_provider_never_dispatches_fallback() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let primary = Arc::new(
        ScriptedProvider::new(vec![vec![Err(ProviderError::Transient)]])
            .with_gate(started.clone(), release),
    );
    let fallback = Arc::new(ScriptedProvider::new(vec![text_turn("Recovered")]));
    let providers = [("primary", primary.clone()), ("fallback", fallback.clone())];
    let routes = providers
        .iter()
        .map(|(name, _)| {
            Route::new(
                RouteId::from(*name),
                ProviderId::from(*name),
                format!("https://{name}.invalid"),
                "scripted-model",
                None,
            )
        })
        .collect();
    let registrations = providers
        .into_iter()
        .map(|(name, adapter)| ProviderRegistration {
            id: ProviderId::from(name),
            name: name.into(),
            adapter,
        })
        .collect();
    let runtime = Runtime::open_with_providers(root.path(), routes, registrations)
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("primary")),
            configured_routes: vec![RouteId::from("primary"), RouteId::from("fallback")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let run = RunId::new();
    let input = message(run, runtime.hull_seat_id());
    let sending = runtime.clone();
    let task = tokio::spawn(async move {
        sending
            .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
            .await?
            .wait_for_completion()
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), started.notified())
        .await
        .unwrap();
    runtime.cancel(run).await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(primary.request_count(), 1);
    assert_eq!(fallback.request_count(), 0);
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.state, RunState::Cancelled);
    assert_eq!(record.attempt.get(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
#[tokio::test]
async fn failed_notice_does_not_advance_or_dispatch_the_fallback() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        0,
        vec![vec![Err(ProviderError::MaxTokens {
            max_output_tokens: 32,
        })]],
        vec![text_turn("Recovered")],
    )
    .await;
    let connection = rusqlite::Connection::open(root.path().join("hull.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_fallback_notice BEFORE INSERT ON transcripts
         WHEN NEW.attempt = 2 BEGIN SELECT RAISE(ABORT, 'injected notice failure'); END;",
        )
        .unwrap();
    let run = RunId::new();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            message(run, runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(delivery.wait_for_completion().await.is_err());
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.attempt.get(), 1);
    assert_eq!(record.route_id, "primary");
    assert_eq!(record.state, RunState::Failed);
    assert_eq!(primary.request_count(), 1);
    assert_eq!(fallback.request_count(), 0);
    let transcript = runtime
        .transcript_page(None, run, None, 100, 65536)
        .await
        .unwrap();
    assert!(!transcript.blocks.iter().any(|block| {
        block.message.content().iter().any(|content| {
            matches!(
                content, ContentBlock::Text { text } if text.contains("Hull couldn't get a response from scripted-model")
            )
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn server_waits_are_cancellable_and_long_waits_stop_once_routes_run_out() {
    for (rate_limited, seconds) in [(true, 60), (false, 60), (true, 300), (false, 300)] {
        let error = || {
            let retry_after = Duration::from_secs(seconds);
            if rate_limited {
                ProviderError::RateLimited {
                    retry_after: Some(retry_after),
                }
            } else {
                ProviderError::ServiceUnavailable { retry_after }
            }
        };
        let long = seconds > 60;
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            0,
            vec![vec![Err(error())]],
            if long {
                vec![vec![Err(error())]]
            } else {
                vec![text_turn("should not run")]
            },
        )
        .await;
        let run = RunId::new();
        let mut activity = runtime.prepare_tool_activity(run).unwrap();
        let delivery = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        if long {
            // The wait is too long, so the fallback runs; when it must wait as long, the run stops.
            assert!(delivery.wait_for_completion().await.is_err());
            let record = runtime.run_record(None, run).await.unwrap().unwrap();
            assert!(
                record
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("300"))
            );
        } else {
            let retry = activity
                .receiver_mut()
                .wait_for(|snapshot| snapshot.description.is_some())
                .await
                .unwrap()
                .clone();
            assert_eq!(retry.description.as_deref(), Some("Retry 1 after 60s"));
            runtime.cancel(run).await.unwrap();
            assert!(delivery.wait_for_completion().await.is_err());
        }
        assert_eq!(
            (primary.request_count(), fallback.request_count()),
            (1, usize::from(long))
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
