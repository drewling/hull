#![allow(dead_code, unused_imports)]
//! Real seat-send and retry commands with isolated, absent OAuth metadata.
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
        assert_retry_remains_saved(&fixture);
    }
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
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Missing profile".into(),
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
        panic!("seat generation unavailable")
    };
    let ViewAvailability::Available(revision) = row.delivery.control_revision else {
        panic!("seat revision unavailable")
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

fn assert_retry_remains_saved(fixture: &MissingProfileFixture) {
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
    let task = events
        .events
        .iter()
        .find_map(|entry| match entry.event {
            DomainEvent::TaskCreated { task, .. } => Some(task),
            _ => None,
        })
        .expect("request must remain saved");
    for entry in &events.events {
        assert_only_hook_audit(&fixture.data, &entry.event);
    }
    drop(store);
    let retry = invoke(&["seat", &seat_text, "retry", &task.to_string()]);
    assert_missing_profile(&retry);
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
        1
    );
    for entry in &events.events {
        assert_only_hook_audit(&fixture.data, &entry.event);
    }
    assert!(!fixture.data.join("provider-auth.json").exists());
    assert!(!fixture.data.join("oauth-refresh-locks").exists());
}

fn assert_only_hook_audit(data: &Path, event: &DomainEvent) {
    if let DomainEvent::TranscriptCommitted { artifact, .. } = event {
        let message: Message = serde_json::from_slice(
            &fs::read(data.join("artifacts").join(artifact.path.as_str())).unwrap(),
        )
        .unwrap();
        // Real CLI startup registers hooks. Their durable completion audit is not a model reply.
        assert_eq!(
            message.role(),
            Role::System,
            "unexpected generated transcript: {message:?}"
        );
        assert!(
            matches!(message.content(), [ContentBlock::Text { text }]
            if text.starts_with("hull_hook.SessionStartComplete:")
                || text.starts_with("hull_hook.UserPromptSubmitComplete:")),
            "unexpected transcript content: {message:?}"
        );
    }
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
        stderr.contains("before deciding whether to retry"),
        "{stderr}"
    );
    assert!(!stderr.contains("expired"));
    assert_eq!(output.stdout.as_slice(), b"");
}
