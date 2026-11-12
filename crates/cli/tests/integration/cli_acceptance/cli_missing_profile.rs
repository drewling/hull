//! Real seat-send commands with isolated, absent OAuth metadata.
use super::*;
use hull_core::DomainEvent;
use serde_json::json;
use std::path::PathBuf;

#[tokio::test]
async fn cli_send_reports_missing_oauth_profile_without_partial_answer() {
    for (provider, auth, endpoint, model) in [
        (
            "openai",
            "openai_siwc",
            "https://api.openai.com/v1",
            "gpt-6",
        ),
        (
            "anthropic",
            "anthropic_subscription_oauth",
            "https://api.anthropic.com",
            "claude-haiku-5-5",
        ),
    ] {
        let fixture = create_fixture(provider, auth, endpoint, model).await;
        assert_send_remains_saved(&fixture);
    }
}

#[tokio::test]
async fn cli_send_to_an_unknown_route_creates_no_task() {
    let fixture = create_fixture(
        "openai",
        "openai_siwc",
        "https://api.openai.com/v1",
        "gpt-6",
    )
    .await;
    let output = Command::new(env!("CARGO_BIN_EXE_hull"))
        .current_dir(&fixture.project_root)
        .env("HOME", &fixture.home)
        .env("HULL_DATA_DIR", &fixture.data)
        .args([
            "seat",
            &fixture.seat.to_string(),
            "send",
            "--route",
            "nope",
            "hi",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no task was created"));
    let store = Store::open(fixture.data.join("hull.sqlite")).unwrap();
    let events = store
        .events_after(fixture.project, EventCursor::ZERO, 1000)
        .unwrap();
    assert!(
        !events
            .events
            .iter()
            .any(|entry| matches!(entry.event, DomainEvent::TaskCreated { .. }))
    );
}

struct MissingProfileFixture {
    _root: TempDir,
    data: PathBuf,
    home: PathBuf,
    project_root: PathBuf,
    project: ProjectId,
    seat: SeatId,
}

async fn create_fixture(
    provider: &str,
    auth: &str,
    endpoint: &str,
    model: &str,
) -> MissingProfileFixture {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    let home = root.path().join("home");
    let project_root = root.path().join("project");
    for directory in [&data, &home, &project_root] {
        fs::create_dir(directory).unwrap();
    }
    fs::write(
        data.join("provider-routes.json"),
        json!({
            "default_route":"main", "routes":[{"id":"main", "provider_id":"fixture",
                "provider":provider,"auth":auth,"endpoint":endpoint,"model":model}]
        })
        .to_string(),
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    fs::write(data.join("project-id"), project.as_uuid().to_string()).unwrap();
    let runtime = Runtime::new(
        Store::open(data.join("hull.sqlite")).unwrap(),
        data.join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Missing profile".into(),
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    MissingProfileFixture {
        _root: root,
        data,
        home,
        project_root,
        project,
        seat,
    }
}

fn assert_send_remains_saved(fixture: &MissingProfileFixture) {
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hull"))
            .current_dir(&fixture.project_root)
            .env("HOME", &fixture.home)
            .env("HULL_DATA_DIR", &fixture.data)
            .args(args)
            .output()
            .unwrap()
    };
    let seat_text = fixture.seat.to_string();
    let output = invoke(&["seat", &seat_text, "send", "--route", "main", "hi"]);
    assert_missing_profile(&output);
    let store = Store::open(fixture.data.join("hull.sqlite")).unwrap();
    let events = store
        .events_after(fixture.project, EventCursor::ZERO, 1000)
        .unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|entry| matches!(entry.event, DomainEvent::TaskCreated { .. }))
            .count(),
        1,
        "the request must remain saved exactly once"
    );
    if let Some(run) = store
        .latest_run_for_seat(Some(fixture.project), fixture.seat)
        .unwrap()
    {
        let transcript = store
            .transcript_page(Some(fixture.project), run, None, 100, 64 * 1024)
            .unwrap();
        for record in transcript.records {
            assert_only_hook_notes(&record.message);
        }
    }
    drop(store);
    assert!(!fixture.data.join("provider-auth.json").exists());
    assert!(!fixture.data.join("oauth-refresh-locks").exists());
}

fn assert_only_hook_notes(message: &hull_core::Message) {
    // Real CLI startup registers hooks. Their durable completion audit is not a model reply.
    assert_eq!(
        message.role(),
        Role::HookNote,
        "unexpected generated transcript: {message:?}"
    );
    assert!(
        matches!(message.content(), [ContentBlock::Text { text }]
        if text.starts_with("SessionStart: completed")
            || text.starts_with("UserPromptSubmit: ")),
        "unexpected transcript content: {message:?}"
    );
}

fn assert_missing_profile(output: &std::process::Output) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no saved sign-in profile for this OAuth route"),
        "{stderr}"
    );
    assert!(stderr.contains("hull auth login"), "{stderr}");
    assert!(stderr.contains("full request saved"), "{stderr}");
    assert!(
        stderr.contains("Sign in with `hull auth login`, then resubmit the message"),
        "{stderr}"
    );
    assert!(!stderr.contains("expired"));
    assert_eq!(output.stdout.as_slice(), b"");
}
