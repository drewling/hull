use std::{env, fs, process::Command};

use hull_core::{CommandId, DeliveryPolicy, ProjectId, SeatId, ViewAvailability};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

const PROVIDER_ROUTES: &str = r#"{"default_route":"qa-luna","routes":[{"id":"qa-luna","provider_id":"qa-openai","provider":"openai","endpoint":"https://api.openai.com/v1","model":"gpt-6-luna","effort":"low","max_output_tokens":32}]}"#;

#[tokio::test]
async fn optional_openai_luna_smoke_uses_hull_cli_and_disposable_data() {
    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!(
            "skipped live provider check: set HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1 only when a valid OPENAI_API_KEY is available"
        );
        return;
    }
    if !env::var("OPENAI_API_KEY").is_ok_and(|key| !key.trim().is_empty()) {
        eprintln!("skipped live provider check: OPENAI_API_KEY is not set");
        return;
    }

    let directory = TempDir::new().unwrap();
    let data_dir = directory.path();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Disposable provider acceptance".into(),
            root: None,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "QA seat".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
    let seat_view = snapshot
        .seats
        .iter()
        .find(|item| item.seat == seat)
        .unwrap();
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat should have a known generation");
    };
    let ViewAvailability::Available(revision) = seat_view.delivery.control_revision else {
        panic!("new seat should have a known delivery revision");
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
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string()).unwrap();
    fs::write(data_dir.join("provider-routes.json"), PROVIDER_ROUTES).unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let seat = seat.to_string();
    let binary = env!("CARGO_BIN_EXE_hull");
    let send = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .args(["--json", "seat", &seat, "send", "hi"])
        .output()
        .unwrap();
    assert!(
        send.status.success(),
        "Hull CLI send failed: {}",
        String::from_utf8_lossy(&send.stderr)
    );
    let transcript = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .args(["--json", "seat", &seat, "transcript"])
        .output()
        .unwrap();
    assert!(
        transcript.status.success(),
        "Hull CLI transcript failed: {}",
        String::from_utf8_lossy(&transcript.stderr)
    );
    let transcript: serde_json::Value = serde_json::from_slice(&transcript.stdout).unwrap();
    assert!(
        transcript["messages"]
            .as_array()
            .is_some_and(|messages| !messages.is_empty())
    );
    println!("Live Luna transcript: {transcript}");
}
