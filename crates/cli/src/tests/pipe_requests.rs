use std::{path::Path, sync::Arc};

use hull_core::{CreateWorkInput, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_runtime::{
    DeliverSeatMessageInput, HostProviderRouteSettings, Provider, ProviderId, ProviderRegistration,
    Route, RouteId, Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn, tool_turn},
};
struct ForegroundFixture {
    runtime: Runtime,
    project: ProjectId,
    seat: SeatId,
    provider: Arc<ScriptedProvider>,
}

async fn foreground_fixture(directory: &Path, scripted: ScriptedProvider) -> ForegroundFixture {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let route_id = RouteId::from("foreground-test-route");
    let provider_id = ProviderId::from("foreground-test-provider");
    let scripted = Arc::new(scripted);
    let adapter: Arc<dyn Provider> = scripted.clone();
    let route = Route::new(
        route_id.clone(),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
    );
    let provider = ProviderRegistration {
        id: provider_id,
        name: "foreground-test-provider".into(),
        adapter: adapter.clone(),
    };
    let runtime = Runtime::open_with_providers(directory, vec![route.clone()], vec![provider])
        .await
        .expect("construct fake-provider Runtime");
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            configured_routes: vec![route_id.clone()],
            ..HostProviderRouteSettings::default()
        })
        .expect("set fake-provider route selection");
    runtime
        .create_project(project, "Foreground test".into(), directory.to_path_buf())
        .await
        .expect("create project");
    runtime
        .create_seat(project, seat, "Worker".into(), "worker".into())
        .await
        .expect("create seat");

    ForegroundFixture {
        runtime,
        project,
        seat,
        provider: scripted,
    }
}

#[tokio::test]
async fn pipe_waits_for_the_same_request_and_keeps_delegation_in_the_stream() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    std::fs::write(
        data.join("provider-routes.json"),
        r#"{"default_route":"foreground-test-route","routes":[{
            "id":"foreground-test-route","provider_id":"foreground-test-provider",
            "provider":"chat_completions","endpoint":"https://example.invalid","model":"test-model"
        }]}"#,
    )
    .unwrap();
    let assignment = || {
        tool_turn(
            "delegate",
            "send_message",
            serde_json::json!({
                "to": "Checker", "text": "Check permissions", "wait_for_reply": true
            }),
        )
    };
    let resuming = Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new(vec![
        assignment(),
        text_turn("0755"),
        text_turn("Executable"),
        assignment(),
        text_turn("0644"),
        vec![Err(hull_runtime::ProviderError::Authentication)],
        assignment(),
        hull_runtime::testing::scripted_question(),
        assignment(),
        text_turn("0755"),
        hull_runtime::testing::scripted_question(),
        assignment(),
        text_turn("0755"),
        text_turn("Should be cancelled"),
    ])
    .with_gate_at_call(13, resuming.clone(), Arc::new(tokio::sync::Notify::new()));
    let fixture = foreground_fixture(data, provider).await;
    let runtime = &fixture.runtime;
    runtime
        .create_seat(
            fixture.project,
            SeatId::new(),
            "Checker".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    runtime
        .register_host_project_context(data, fixture.project)
        .await
        .unwrap();
    let cancellation = tokio_util::sync::CancellationToken::new();
    let ask = || {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            crate::run_pipe_prompt(runtime, fixture.project, data, "Ask Checker", &cancellation),
        )
    };
    let result = ask().await.unwrap().unwrap();
    assert_eq!(result["answer"], "Executable");
    let events = result["events"].as_array().unwrap();
    assert_eq!(events.len(), 4, "{events:?}");
    assert_eq!(events[1]["name"], "send_message");
    assert_eq!(events[2]["text"], "Executable");
    assert_eq!(fixture.provider.request_count(), 3);
    let failed = ask().await.unwrap().unwrap_err().to_string();
    assert!(failed.contains("sign-in"), "{failed}");
    let question = ask().await.unwrap().unwrap_err().to_string();
    assert!(question.contains("Inbox"), "{question}");
    let resumed_question = ask().await.unwrap().unwrap_err().to_string();
    assert!(resumed_question.contains("Inbox"), "{resumed_question}");
    let cancel = async {
        resuming.notified().await;
        cancellation.cancel();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(ask(), cancel)
    })
    .await
    .unwrap();
    assert!(result.unwrap().unwrap_err().to_string().contains("cancel"));
    assert_eq!(fixture.provider.request_count(), 14);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn hull_run_outlasts_its_idle_timeout_for_a_background_command_and_then_exits() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path();
    #[cfg(unix)]
    let command = "sleep 3";
    #[cfg(windows)]
    // Use the native timer without importing a PowerShell module. The marker tells
    // a slow child apart from a lost wake, even when the foreground loop times out.
    let command =
        "[System.Threading.Thread]::Sleep(3000); [System.IO.File]::WriteAllText('slept', 'done')";
    let provider = ScriptedProvider::new(vec![
        tool_turn(
            "start",
            "shell",
            serde_json::json!({"action":"start","wake_on_exit":true,"command":command}),
        ),
        text_turn("Waiting"),
        text_turn("It finished"),
    ]);
    let fixture = foreground_fixture(data, provider).await;
    let runtime = &fixture.runtime;
    #[cfg(unix)]
    let (shell, inherited) = (
        Path::new("/bin/sh").to_path_buf(),
        vec![("HOME".into(), data.as_os_str().to_owned())],
    );
    #[cfg(windows)]
    let (shell, inherited) = {
        let (shell, mut inherited) = hull_runtime::startup_shell_inputs();
        inherited.push(("USERPROFILE".into(), data.as_os_str().to_owned()));
        (shell.expect("native Windows shell"), inherited)
    };
    runtime.replace_shell_environment(
        hull_runtime::capture_login_shell_environment(
            &shell,
            inherited,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap(),
    );
    runtime
        .register_host_project_context(data, fixture.project)
        .await
        .unwrap();
    let task = TaskId::new();
    let message = Message::from_text(Role::User, "Run it");
    runtime
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(fixture.project),
            title: "Run it".into(),
            outcome: "Done".into(),
            done_condition: Some("Answer".into()),
            owner: fixture.seat,
            input: vec![message.clone()],
        })
        .await
        .unwrap();
    runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: fixture.seat,
            message,
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: Some((Scope::of_project(fixture.project), task)),
                max_output_tokens: None,
            },
        })
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    assert_eq!(fixture.provider.request_count(), 2);

    // The command outlasts the one-second idle timeout, and its wake turn runs before the exit.
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        crate::run_foreground(runtime, fixture.project, data, Some(1)),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "idle timeout: provider requests={}, working seats={}, outstanding={}, command live={}, marker={}",
            fixture.provider.request_count(),
            runtime.working_seats().len(),
            runtime.has_outstanding_work(),
            runtime.has_running_commands(),
            data.join("slept").exists(),
        )
    })
    .unwrap();
    #[cfg(windows)]
    assert_eq!(std::fs::read(data.join("slept")).unwrap(), b"done");
    assert_eq!(fixture.provider.request_count(), 3);
}
