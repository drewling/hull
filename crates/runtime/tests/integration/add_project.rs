use hull_core::{
    ContentBlock, CreateWorkInput, Message, MessageId, Role, RunId, Scope, SeatId, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration, Runtime,
    SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::sync::Arc;

/// Hull chat with no project yet adds a folder twice and a bad path; one project appears.
#[tokio::test]
async fn hull_chat_adds_a_folder_once_before_any_project_exists() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("garden");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.canonicalize().unwrap();
    let call =
        |id: &str, path: &str| tool_turn(id, "add_project", serde_json::json!({"path": path}));
    let provider = Arc::new(ScriptedProvider::new(vec![
        call("first", path.to_str().unwrap()),
        call("again", path.to_str().unwrap()),
        call("relative", "garden"),
        text_turn("Done"),
    ]));
    let provider_id = ProviderId::from("hull-provider");
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            RouteId::from("hull-route"),
            provider_id.clone(),
            "https://example.invalid",
            "scripted-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("hull-route")),
            configured_routes: vec![RouteId::from("hull-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    assert!(
        runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .is_empty()
    );
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Add the garden folder".into(),
                    }],
                ),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("hull-route"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();

    let projects = runtime.list_projects(0, 10).await.unwrap().projects;
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "garden");
    let project = projects[0].id;
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 4);
        assert!(
            requests[0]
                .tools
                .iter()
                .any(|tool| tool.name == "add_project")
        );
        let results = format!("{:?}", requests[3].messages);
        let added = format!(r#"\"id\":\"{project}\""#);
        assert_eq!(results.matches(&added).count(), 2, "{results}");
        assert!(
            results.contains(&format!(r#"\"lead_id\":\"{lead}\""#)),
            "{results}"
        );
        assert!(results.contains(r#"\"created\":true"#), "{results}");
        assert!(results.contains(r#"\"created\":false"#), "{results}");
        assert!(results.contains("invalid_path"), "{results}");
    });
}

/// Freshly delegated project runs install their project context before their first tool catalog.
#[tokio::test]
async fn fresh_project_seats_receive_project_tools_without_opening_the_project() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("garden");
    std::fs::create_dir_all(&folder).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Done"),
        text_turn("Done"),
    ]));
    let provider_id = ProviderId::from("hull-provider");
    let runtime = Runtime::open_with_tools(
        root.path(),
        vec![Route::new(
            RouteId::from("hull-route"),
            provider_id.clone(),
            "https://example.invalid",
            "scripted-model",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
        Vec::new(),
        None,
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("hull-route")),
            configured_routes: vec![RouteId::from("hull-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let project = match runtime
        .add_folder_as_project(folder.canonicalize().unwrap())
        .await
        .unwrap()
    {
        hull_runtime::ProjectFolderAdded::Created { project, .. } => project,
        outcome => panic!("expected a fresh project, got {outcome:?}"),
    };
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    let worker = SeatId::new();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();

    for seat in [lead, worker] {
        let task = TaskId::new();
        runtime
            .create_work(CreateWorkInput {
                task,
                scope: Scope::of_project(project),
                title: "Fresh delegation".into(),
                outcome: "Done".into(),
                done_condition: "Answer".into(),
                owner: seat,
                input: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Do the work".into(),
                    }],
                )],
            })
            .await
            .unwrap();
        runtime
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat,
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Do the work".into(),
                        }],
                    ),
                    execution: SeatMessageExecution {
                        run: RunId::new(),
                        work: Some((Scope::of_project(project), task)),
                        route: RouteId::from("hull-route"),
                        max_output_tokens: None,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap()
            .wait_for_completion()
            .await
            .unwrap();
    }

    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert!(
                request
                    .tools
                    .iter()
                    .any(|tool| tool.name == "project.read_file"),
                "fresh project seat omitted project.read_file"
            );
            assert!(
                request
                    .tools
                    .iter()
                    .any(|tool| tool.name == "project.write_file"),
                "fresh project seat omitted project.write_file"
            );
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
