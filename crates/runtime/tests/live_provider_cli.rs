use std::{env, fs, path::Path, process::Command};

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

#[tokio::test]
async fn optional_oauth_luna_and_haiku_smokes_use_hull_cli_and_disposable_data() {
    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!(
            "skipped OAuth live acceptance: set HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1 when signed in to both Hull OAuth routes"
        );
        return;
    }
    let Some(directory) = copy_oauth_test_metadata() else {
        return;
    };
    let data_dir = directory.path();
    let binary = env!("CARGO_BIN_EXE_hull");
    if !hull_oauth_routes_signed_in(binary, data_dir) {
        eprintln!("skipped OAuth live acceptance: both configured Hull routes must be signed in");
        return;
    }
    let seats = create_automatic_route_seats(data_dir).await;
    for (seat, route) in seats {
        run_hull_cli_smoke(binary, data_dir, seat, route);
    }
}

fn copy_oauth_test_metadata() -> Option<TempDir> {
    let Some(source_dir) = env::var_os("HULL_REAL_PROVIDER_AUTH_DIR") else {
        eprintln!(
            "skipped OAuth live acceptance: HULL_REAL_PROVIDER_AUTH_DIR is not set to the Hull data directory containing provider-routes.json and provider-auth.json"
        );
        return None;
    };
    let source_dir = Path::new(&source_dir);
    let directory = TempDir::new().unwrap();
    for name in ["provider-routes.json", "provider-auth.json"] {
        let source = source_dir.join(name);
        if !source.is_file() {
            eprintln!(
                "skipped OAuth live acceptance: {name} is missing from HULL_REAL_PROVIDER_AUTH_DIR"
            );
            return None;
        }
        fs::copy(source, directory.path().join(name)).unwrap();
    }
    Some(directory)
}

fn hull_oauth_routes_signed_in(binary: &str, data_dir: &Path) -> bool {
    let status = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .args(["auth", "status", "--json"])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "Hull auth status failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    ["luna", "haiku"].into_iter().all(|route| {
        status["providers"]
            .as_array()
            .and_then(|providers| providers.iter().find(|item| item["route"] == route))
            .and_then(|item| item["signed_in"].as_bool())
            == Some(true)
    })
}

async fn create_automatic_route_seats(data_dir: &Path) -> Vec<(SeatId, &'static str)> {
    let project = ProjectId::new();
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
            name: "Disposable OAuth provider acceptance".into(),
            root: None,
        })
        .await
        .unwrap();

    let mut seats = Vec::new();
    for (name, route) in [("Luna QA seat", "luna"), ("Haiku QA seat", "haiku")] {
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: name.into(),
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
        seats.push((seat, route));
    }
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string()).unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    seats
}

fn run_hull_cli_smoke(binary: &str, data_dir: &Path, seat: SeatId, route: &str) {
    let seat = seat.to_string();
    let send = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .args([
            "--json",
            "seat",
            &seat,
            "send",
            "--route",
            route,
            "--effort",
            "low",
            "--max-output-tokens",
            "128",
            "hi",
        ])
        .output()
        .unwrap();
    assert!(
        send.status.success(),
        "Hull {route} send failed: {}",
        String::from_utf8_lossy(&send.stderr)
    );
    let send_result: serde_json::Value = serde_json::from_slice(&send.stdout).unwrap();
    assert_ne!(
        send_result["held"], true,
        "Hull {route} send was held: {send_result}"
    );

    let transcript = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .args(["--json", "seat", &seat, "transcript"])
        .output()
        .unwrap();
    assert!(
        transcript.status.success(),
        "Hull {route} transcript failed: {}",
        String::from_utf8_lossy(&transcript.stderr)
    );
    let transcript: serde_json::Value = serde_json::from_slice(&transcript.stdout).unwrap();
    assert!(
        transcript["messages"]
            .as_array()
            .is_some_and(|messages| !messages.is_empty()),
        "Hull {route} transcript should contain the live response"
    );
    println!("Live {route} send: {}", send.stdout.escape_ascii());
    println!("Live {route} transcript: {transcript}");
}
