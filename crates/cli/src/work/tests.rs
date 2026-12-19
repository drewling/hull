use hull_runtime::ShutdownMode;

#[tokio::test]
async fn work_list_continues_beyond_one_run_lookup_batch() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open CLI Runtime");
    let mut expected = std::collections::BTreeSet::new();
    {
        let mut connection = rusqlite::Connection::open(directory.path().join("hull.sqlite"))
            .expect("open fixture connection");
        let transaction = connection.transaction().expect("begin fixture transaction");
        for index in 0..10_001 {
            let task = hull_core::TaskId::new();
            let title = format!("Listed task {index}");
            transaction
                .execute(
                    "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![
                        task.to_string(),
                        project.to_string(),
                        title,
                        hull_core::SeatId::new().to_string()
                    ],
                )
                .expect("seed historical task");
            expected.insert((task.to_string(), title));
        }
        transaction.commit().expect("commit task fixture");
    }
    let mut after: Option<String> = None;
    let mut actual = std::collections::BTreeSet::new();
    let mut count = 0;
    loop {
        let result = super::work_list(&runtime, project, after.as_deref())
            .await
            .expect("list tasks beyond one batch");
        let works = result["works"].as_array().expect("work list");
        count += works.len();
        actual.extend(works.iter().map(|work| {
            assert!(work["run"].is_null());
            (
                work["task"].as_str().expect("task ID").to_owned(),
                work["title"].as_str().expect("task title").to_owned(),
            )
        }));
        after = result["next_after"].as_str().map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    assert_eq!(count, expected.len(), "no duplicate or missing tasks");
    assert_eq!(actual, expected);
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn work_accept_requires_completion_and_reports_acceptance() {
    let directory = tempfile::tempdir().expect("temporary CLI data directory");
    let (runtime, project) = crate::open_runtime(directory.path())
        .await
        .expect("open Runtime");
    let task = hull_core::TaskId::new();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite"))
        .expect("open fixture connection");
    connection
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner) VALUES(?1,?2,'Review result',?3)",
            rusqlite::params![
                task.to_string(),
                project.to_string(),
                hull_core::SeatId::new().to_string()
            ],
        )
        .expect("seed task");
    let arguments = vec!["work".into(), "accept".into(), task.to_string()];
    let command = crate::parse_args(&arguments).expect("parse acceptance action");
    let artifacts = directory.path().join("artifacts");
    assert!(
        crate::execute(&runtime, Some(project), &artifacts, &command.command)
            .await
            .is_err()
    );
    connection
        .execute(
            "UPDATE tasks SET state='completed' WHERE id=?1",
            [task.to_string()],
        )
        .expect("seed completed result");
    let accepted = crate::execute(&runtime, Some(project), &artifacts, &command.command)
        .await
        .expect("accept completed work");
    assert_eq!(accepted["status"], "completed");
    assert!(accepted["accepted_at"].is_string());
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("drain Runtime");
}

#[tokio::test]
async fn detached_work_without_a_route_reports_why_it_cannot_start() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, project) = crate::open_runtime(directory.path()).await.unwrap();
    let seat = hull_core::SeatId::new();
    runtime
        .create_seat(project, seat, "Reviewer".into(), "reviewer".into())
        .await
        .unwrap();
    let created = super::work_create(
        &runtime,
        project,
        Some(&seat.to_string()),
        "Review",
        true,
        &directory.path().join("artifacts"),
    )
    .await
    .unwrap();
    assert_eq!(created["status"], "blocked");
    let status = super::work_status(&runtime, project, created["task"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(status["status"], "blocked");
    assert_eq!(status["blocked_reason"], created["start_reason"]);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_work_and_seat_messages_use_each_fallback_routes_defaults() {
    use hull_runtime::{
        HostProviderRouteSettings, ProviderError, ProviderId, ProviderRegistration,
        ProviderRequestDefaults, Route, RouteId,
        testing::{ScriptedProvider, text_turn},
    };
    use std::sync::Arc;

    for scenario in [
        "work",
        "work-detached",
        "seat-work",
        "send",
        "send-selected",
        "send-override",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let primary = Arc::new(ScriptedProvider::new(vec![vec![Err(
            ProviderError::MaxTokens {
                max_output_tokens: 250,
            },
        )]]));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let mut scripted_fallback = ScriptedProvider::new(vec![text_turn("Done")]);
        if scenario == "work-detached" {
            scripted_fallback = scripted_fallback.with_gate(started.clone(), release.clone());
        }
        let fallback = Arc::new(scripted_fallback);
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
        let runtime =
            hull_runtime::Runtime::open_with_providers(directory.path(), routes, registrations)
                .await
                .unwrap();
        runtime
            .set_initial_host_provider_route_settings(HostProviderRouteSettings {
                default_route: Some(RouteId::from("primary")),
                configured_routes: vec![RouteId::from("primary"), RouteId::from("fallback")],
                request_defaults: [("primary", "low", 250), ("fallback", "high", 900)]
                    .map(|(id, effort, max)| {
                        (
                            RouteId::from(id),
                            ProviderRequestDefaults {
                                effort: Some(effort.into()),
                                max_output_tokens: Some(max),
                            },
                        )
                    })
                    .into(),
                ..HostProviderRouteSettings::default()
            })
            .unwrap();
        std::fs::write(directory.path().join("provider-routes.json"), serde_json::json!({
            "default_route": "primary", "routes": [
                {"id":"primary", "provider_id":"primary", "provider":"chat_completions", "endpoint":"https://primary.invalid", "model":"scripted-model", "effort":"low", "max_output_tokens":250},
                {"id":"fallback", "provider_id":"fallback", "provider":"chat_completions", "endpoint":"https://fallback.invalid", "model":"scripted-model", "effort":"high", "max_output_tokens":900}
            ]
        }).to_string()).unwrap();
        let project = hull_core::ProjectId::new();
        let seat = hull_core::SeatId::new();
        runtime
            .create_project(project, "Fallback".into(), directory.path().to_owned())
            .await
            .unwrap();
        runtime
            .create_seat(project, seat, "Worker".into(), "worker".into())
            .await
            .unwrap();
        let artifacts = directory.path().join("artifacts");
        if scenario.starts_with("work") || scenario == "seat-work" {
            let seat_text = seat.to_string();
            super::work_create(
                &runtime,
                project,
                (scenario == "seat-work").then_some(seat_text.as_str()),
                "Hello",
                scenario == "work-detached",
                &artifacts,
            )
            .await
            .unwrap();
        } else {
            let request = crate::seat_send::SeatTurnRequest {
                seat,
                text: "Hello",
                route: (scenario != "send-selected").then_some("primary"),
                effort: (scenario == "send-override").then(|| "medium".into()),
                max_output_tokens: (scenario == "send-override").then_some(300),
            };
            crate::seat_send::send_message(
                &runtime,
                project,
                &request,
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        }
        if scenario == "work-detached" {
            tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
                .await
                .unwrap();
        }
        fallback.requests(|requests| {
            assert_eq!(requests.len(), 1, "{scenario}");
            assert_eq!(
                requests[0].max_output_tokens,
                Some(if scenario == "send-override" {
                    300
                } else {
                    900
                }),
                "{scenario}"
            );
            assert_eq!(
                requests[0].effort.as_deref(),
                Some(if scenario == "send-override" {
                    "medium"
                } else {
                    "high"
                }),
                "{scenario}"
            );
        });
        release.notify_one();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }
}
