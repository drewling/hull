use hull_core::{CreateWorkInput, Message, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, Runtime, SeatMessageExecution,
    ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
use std::sync::Arc;

async fn open_runtime(root: &std::path::Path, provider: &Arc<ScriptedProvider>) -> Runtime {
    let (routes, providers) = crate::scripted_registry(
        "hull-route",
        "hull-provider",
        "scripted-model",
        provider.clone(),
    );
    let runtime = Runtime::open_with_tools(root, routes, providers, Vec::new(), None)
        .await
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            configured_routes: vec![RouteId::from("hull-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}

/// Hull chat with no project yet adds two folders, repeats one and tries a bad path.
#[tokio::test]
async fn hull_chat_adds_a_folder_once_before_any_project_exists() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("garden");
    let second_folder = root.path().join("orchard");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&second_folder).unwrap();
    let path = folder.canonicalize().unwrap();
    let second_path = second_folder.canonicalize().unwrap();
    let call =
        |id: &str, path: &str| tool_turn(id, "add_project", serde_json::json!({"path": path}));
    // A script parses the first add's result, which also wrote the team file.
    let script = format!(
        "return [(await tools.add_project({})).json, (await tools.add_project({})).json];",
        serde_json::json!({"path": path}),
        serde_json::json!({"path": second_path}),
    );
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("first", "code_mode", serde_json::json!({"code": script})),
        call("again", path.to_str().unwrap()),
        call("relative", "garden"),
        text_turn("Done"),
        text_turn("On it"),
    ]));
    let runtime = open_runtime(root.path(), &provider).await;
    assert!(
        runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .is_empty()
    );
    crate::tell_seat(
        &runtime,
        runtime.hull_seat_id(),
        RunId::new(),
        "Add the garden folder",
    )
    .await;

    let projects = runtime.list_projects(0, 10).await.unwrap().projects;
    assert_eq!(projects.len(), 2);
    // Newest first.
    assert_eq!(projects[1].name, "garden");
    let project = projects[1].id;
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    // The user's own message moves a project to the top, and the order survives a restart.
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Water the beds".into(), lead)
        .await
        .unwrap();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: lead,
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                max_output_tokens: None,
            },
            message: Message::from_text(Role::User, "Water the beds"),
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let reopened = open_runtime(root.path(), &provider).await;
    let listed = reopened.list_projects(0, 10).await.unwrap().projects;
    assert_eq!(listed[0].id, project);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();

    provider.requests(|requests| {
        assert_eq!(requests.len(), 5);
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
        // The result that wrote the team file into the folder says so; adding it again did not.
        let written = format!(
            "Hull saved this team change to {}",
            path.join(".hull/team.toml").display()
        );
        assert_eq!(results.matches(&written).count(), 1, "{results}");
        let second_written = format!(
            "Hull saved this team change to {}",
            second_path.join(".hull/team.toml").display()
        );
        assert_eq!(results.matches(&second_written).count(), 1, "{results}");
    });
    assert!(path.join(".hull/team.toml").is_file());
    assert!(second_path.join(".hull/team.toml").is_file());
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
    let runtime = open_runtime(root.path(), &provider).await;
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
        let message = Message::from_text(Role::User, "Do the work");
        runtime
            .create_work(CreateWorkInput {
                task,
                scope: Scope::of_project(project),
                title: "Fresh delegation".into(),
                outcome: "Done".into(),
                done_condition: Some("Answer".into()),
                owner: seat,
                input: vec![message.clone()],
            })
            .await
            .unwrap();
        runtime
            .send_to_seat(DeliverSeatMessageInput {
                steer_busy: false,
                seat,
                message,
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    max_output_tokens: None,
                },
            })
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

/// A team seat cannot add a project, and a null `project_id` means its own project.
#[tokio::test]
async fn a_team_seat_reads_an_outside_folder_without_adding_a_project() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("garden");
    let outside = root.path().join("shed");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let outside = outside.canonicalize().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "shell",
            "shell",
            serde_json::json!({"command": "echo ran-fine", "project_id": null}),
        ),
        tool_turn("add", "add_project", serde_json::json!({"path": outside})),
        text_turn("Done"),
    ]));
    let runtime = open_runtime(root.path(), &provider).await;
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
    let task = TaskId::new();
    let message = Message::from_text(Role::User, "Review the shed folder");
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Review".into(),
            outcome: "Done".into(),
            done_condition: Some("Answer".into()),
            owner: lead,
            input: vec![message.clone()],
        })
        .await
        .unwrap();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: lead,
            message,
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(project), task)),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(
        runtime.list_projects(0, 10).await.unwrap().projects.len(),
        1
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    provider.requests(|requests| {
        assert!(
            !requests[0]
                .tools
                .iter()
                .any(|tool| tool.name == "add_project")
        );
        let results = format!("{:?}", requests[2].messages);
        assert!(results.contains("ran-fine"), "{results}");
        assert!(!results.contains("project_id must identify"), "{results}");
    });
}
