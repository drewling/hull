#![allow(dead_code, unused_imports)]
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "support/live_auth.rs"]
mod live_auth;

use hull_core::{CommandId, DeliveryPolicy, ProjectId};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;








#[tokio::test]
async fn optional_saved_haiku_route_compacts_through_cli_and_recovers_checkpoint_after_restart() {
    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!("skipped live compaction check: set HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1");
        return;
    }
    let route = env::var("HULL_REAL_COMPACTION_ROUTE").unwrap_or_else(|_| "haiku".into());
    let effort = env::var("HULL_REAL_PROVIDER_EFFORT").unwrap_or_else(|_| "low".into());
    let directory = live_compaction_scratch();
    let data_dir = directory.path();
    let (project, seat_id) = create_live_compaction_project(data_dir).await;
    let seat = seat_id.to_string();
    let binary = env!("CARGO_BIN_EXE_hull");
    let child_home = data_dir.to_path_buf();
    let run_cli = |args: &[&str]| {
        Command::new(binary)
            .env("HULL_DATA_DIR", data_dir)
            .env("HOME", &child_home)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .args(args)
            .output()
            .unwrap()
    };
    let initial = run_cli(&[
        "--json",
        "seat",
        &seat,
        "send",
        "hi",
        "--route",
        &route,
        "--effort",
        &effort,
        "--max-output-tokens",
        "32",
    ]);
    assert!(
        initial.status.success(),
        "short CLI seed turn failed: {}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let compacted = run_cli(&[
        "--json",
        "seat",
        &seat,
        "send",
        "/compact Keep the user's exact request and the assistant's response.",
        "--route",
        &route,
        "--effort",
        &effort,
        "--max-output-tokens",
        "32",
    ]);
    assert!(
        compacted.status.success(),
        "manual CLI compaction failed: {}",
        String::from_utf8_lossy(&compacted.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&compacted.stdout).unwrap();
    assert_eq!(receipt["compacted"], true);
    assert_eq!(receipt["seat"], seat);

    let transcript = run_cli(&["--json", "seat", &seat, "transcript"]);
    assert!(
        transcript.status.success(),
        "fresh CLI Runtime could not reopen the transcript: {}",
        String::from_utf8_lossy(&transcript.stderr)
    );
    let runtime = Runtime::new(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let references = runtime
        .context_checkpoint_references(project, seat_id)
        .await
        .unwrap();
    assert!(
        references.iter().any(|reference| reference.path.is_file()),
        "fresh Runtime did not discover the admitted checkpoint after CLI restart"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    println!(
        "Live manual compaction passed: route={route}; effort={effort}; CLI receipt and fresh-Runtime admitted artifact discovery verified"
    );
}

fn live_compaction_scratch() -> tempfile::TempDir {
    let Some(auth_dir) = env::var_os("HULL_REAL_PROVIDER_AUTH_DIR").map(PathBuf::from) else {
        panic!("HULL_REAL_PROVIDER_AUTH_DIR must point to saved Hull OAuth metadata");
    };
    let Some(scratch_root) = env::var_os("HULL_REAL_PROVIDER_SCRATCH_DIR").map(PathBuf::from)
    else {
        panic!("HULL_REAL_PROVIDER_SCRATCH_DIR must point inside ~/.jcode/scratch");
    };
    assert!(
        scratch_root.starts_with(
            PathBuf::from(env::var_os("HOME").expect("home directory is available"))
                .join(".jcode/scratch")
        )
    );
    let directory = tempfile::Builder::new()
        .prefix("hull-manual-compaction-live-")
        .tempdir_in(scratch_root)
        .expect("create isolated compaction data under scratch");
    live_auth::copy_saved_oauth_metadata(&auth_dir, directory.path())
        .unwrap_or_else(|error| panic!("copy approved saved OAuth metadata: {error}"));
    directory
}

async fn create_live_compaction_project(data_dir: &Path) -> (ProjectId, hull_core::SeatId) {
    let project = ProjectId::new();
    let seat = hull_core::SeatId::new();
    let project_root = data_dir.join("compaction-project");
    fs::create_dir_all(&project_root).unwrap();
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
            name: "Disposable manual compaction acceptance".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Compaction seat".into(),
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
    let hull_core::ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("new seat should have a known generation");
    };
    let hull_core::ViewAvailability::Available(revision) = seat_view.delivery.control_revision
    else {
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (project, seat)
}
