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
    let endpoint = "https://primary.invalid";
    runtime_at(endpoint, root, aliases, turns, fallback_turns).await
}

async fn runtime_at(
    primary_endpoint: &str,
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
                match *name {
                    "primary" => primary_endpoint.to_owned(),
                    name => format!("https://{name}.invalid"),
                },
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
async fn a_run_waits_out_a_lost_connection_without_repeating_a_tool() {
    for stop in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            0,
            vec![
                tool_turn("list", "list_projects", serde_json::json!({})),
                vec![Err(ProviderError::Transient)],
                text_turn("Recovered"),
            ],
            vec![],
        )
        .await;
        let (network, path) = tokio::sync::watch::channel(false);
        runtime.follow_network(path);
        let run = RunId::new();
        let mut activity = runtime.prepare_tool_activity(run).unwrap();
        let delivery = runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        activity
            .receiver_mut()
            .wait_for(|snapshot| {
                snapshot.description.as_deref() == Some("Waiting for your internet connection")
            })
            .await
            .unwrap();
        // Far past what a failing provider gets.
        tokio::time::advance(Duration::from_secs(600)).await;
        assert_eq!(primary.request_count(), 2);
        if stop {
            runtime.cancel(run).await.unwrap();
            assert!(delivery.wait_for_completion().await.is_err());
            assert_eq!(primary.request_count(), 2);
        } else {
            network.send(true).unwrap();
            delivery.wait_for_completion().await.unwrap();
            primary.requests(|requests| {
                assert_eq!(requests.len(), 3);
                let results = requests[2]
                    .messages
                    .iter()
                    .flat_map(|message| message.content())
                    .filter(|block| matches!(block, ContentBlock::ToolResult(_)))
                    .count();
                assert_eq!(results, 1);
            });
        }
        assert_eq!(fallback.request_count(), 0);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_provider_on_this_mac_is_retried_with_no_internet() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, _fallback) = runtime_at(
        "http://127.0.0.1:11434/v1",
        root.path(),
        0,
        vec![vec![Err(ProviderError::Transient)], text_turn("Recovered")],
        vec![],
    )
    .await;
    let (_network, path) = tokio::sync::watch::channel(false);
    runtime.follow_network(path);
    let delivery = runtime
        .send_to_seat_with_cancellation(
            message(RunId::new(), runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(60), delivery.wait_for_completion())
        .await
        .expect("the run waited for the internet")
        .unwrap();
    assert_eq!(primary.request_count(), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
            assert!(runtime.steer_queued_seat_message(correction).await.unwrap());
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
async fn project_task_long_rate_limit_fails_on_its_selected_route() {
    // A wait beyond the recovery budget remains an honest failure on the selected route.
    let long_wait = ProviderError::RateLimited {
        retry_after: Some(Duration::from_secs(300)),
    };
    let root = tempfile::tempdir().unwrap();
    let (runtime, primary, fallback) = runtime(
        root.path(),
        40,
        vec![vec![Err(long_wait)]],
        vec![text_turn("must not run")],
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
    assert!(
        runtime
            .send_to_seat_with_cancellation(input, tokio_util::sync::CancellationToken::new())
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .is_err()
    );
    let record = runtime
        .run_record(Some(project), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.attempt.get(), 1);
    assert_eq!(record.route_id, "primary");
    assert_eq!(record.state, RunState::Failed);
    assert_eq!((primary.request_count(), fallback.request_count()), (1, 0));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn max_tokens_after_earlier_tool_work_stays_on_selected_route() {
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
        vec![text_turn("must not run")],
    )
    .await;
    let run = RunId::new();
    assert!(
        runtime
            .send_to_seat_with_cancellation(
                message(run, runtime.hull_seat_id()),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .is_err()
    );
    assert_eq!((primary.request_count(), fallback.request_count()), (3, 0));
    let record = runtime.run_record(None, run).await.unwrap().unwrap();
    assert_eq!(record.state, RunState::Failed);
    assert_eq!(record.attempt.get(), 1);
    primary.requests(|requests| {
        assert_eq!(requests[1].max_output_tokens, Some(250));
        assert_eq!(requests[1].effort.as_deref(), Some("low"));
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_overload_mid_reply_is_retried_without_running_the_cut_off_tool() {
    let error = || Err(ProviderError::Transient);
    let mut partial_tool = tool_turn("pending", "list_projects", serde_json::json!({}));
    partial_tool.truncate(1);
    partial_tool.push(error());
    let scenarios = [
        vec![Ok(ProviderEvent::TextDelta("partial".into())), error()],
        partial_tool,
    ];
    for cut_off in scenarios {
        let root = tempfile::tempdir().unwrap();
        let (runtime, primary, fallback) = runtime(
            root.path(),
            0,
            vec![cut_off, text_turn("Recovered")],
            vec![],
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
        assert_eq!((primary.request_count(), fallback.request_count()), (2, 0));
        primary.requests(|requests| {
            assert!(
                !requests[1]
                    .messages
                    .iter()
                    .flat_map(|message| message.content())
                    .any(|block| matches!(
                        block,
                        ContentBlock::ToolCall(_) | ContentBlock::ToolResult(_)
                    ))
            );
        });
        let record = runtime.run_record(None, run).await.unwrap().unwrap();
        assert_eq!(record.attempt.get(), 1);
        assert_eq!(record.state, RunState::Completed);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}

#[tokio::test]
async fn authentication_and_cancellation_do_not_change_routes() {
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

#[tokio::test(start_paused = true)]
async fn a_quiet_provider_is_said_in_the_chat_until_it_answers() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let primary = Arc::new(
        ScriptedProvider::new(vec![text_turn("Recovered")])
            .with_gate(started.clone(), release.clone()),
    );
    let route = Route::new(
        RouteId::from("primary"),
        ProviderId::from("primary"),
        "https://primary.invalid",
        "scripted-model",
        None,
    );
    let runtime = Runtime::open_with_providers(
        root.path(),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("primary"),
            name: "primary".into(),
            adapter: primary,
        }],
    )
    .await
    .unwrap();
    let run = RunId::new();
    let mut activity = runtime.prepare_tool_activity(run).unwrap();
    let delivery = runtime
        .send_to_seat_with_cancellation(
            message(run, runtime.hull_seat_id()),
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    let sent = tokio::time::Instant::now();
    let quiet = activity
        .receiver_mut()
        .wait_for(|snapshot| snapshot.description.is_some())
        .await
        .unwrap()
        .description
        .clone();
    assert!(quiet.unwrap().starts_with("Nothing from the provider"));
    assert!(sent.elapsed() >= Duration::from_secs(60));
    release.notify_one();
    activity
        .receiver_mut()
        .wait_for(|snapshot| snapshot.description.is_none())
        .await
        .unwrap();
    delivery.wait_for_completion().await.unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_a_held_provider_never_changes_routes() {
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
#[tokio::test(start_paused = true)]
async fn server_waits_are_cancellable_and_long_waits_fail_on_the_selected_route() {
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
            vec![text_turn("must not run")],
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
            // The wait is too long, so this selected route stops.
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
        assert_eq!((primary.request_count(), fallback.request_count()), (1, 0));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
