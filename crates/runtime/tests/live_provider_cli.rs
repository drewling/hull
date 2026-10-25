use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use hull_core::{CommandId, DeliveryPolicy, ProjectId, SeatId, ViewAvailability};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
const PROVIDER_ROUTE: &str = "luna";

fn copy_saved_oauth_configuration(source: &Path, destination: &Path) {
    for file in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(source.join(file), destination.join(file))
            .unwrap_or_else(|error| panic!("copy saved OAuth {file} metadata: {error}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            destination.join("provider-auth.json"),
            fs::Permissions::from_mode(0o600),
        )
        .expect("restrict copied OAuth profile metadata permissions");
    }
}

fn write_proof_skill(project_root: &Path) {
    let skill_dir = project_root.join(".agents/skills/proof-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: proof-skill\ndescription: Load this tiny skill when asked to invoke the proof skill.\n---\nInclude the exact marker SKILL_PROOF_MARKER in your final answer.",
    )
    .unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn optional_openai_luna_smoke_uses_hull_cli_and_disposable_data() {
    if env::var("HULL_RUN_REAL_PROVIDER_ACCEPTANCE")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!(
            "skipped live provider check: set HULL_RUN_REAL_PROVIDER_ACCEPTANCE=1 with saved Hull OAuth sign-in metadata"
        );
        return;
    }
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
    for file in ["provider-routes.json", "provider-auth.json"] {
        assert!(
            auth_dir.join(file).is_file(),
            "saved OAuth metadata missing {file}"
        );
    }
    let directory = tempfile::Builder::new()
        .prefix("hull-v2-slice01-live-skill-")
        .tempdir_in(scratch_root)
        .expect("create isolated proof data under scratch");
    let data_dir = directory.path();
    copy_saved_oauth_configuration(&auth_dir, data_dir);

    let project = ProjectId::new();
    let seat = SeatId::new();
    let project_root = data_dir.join("skill-project");
    write_proof_skill(&project_root);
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
            root: Some(project_root),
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
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let seat = seat.to_string();
    let binary = env!("CARGO_BIN_EXE_hull");
    let send = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .args([
            "--json",
            "seat",
            &seat,
            "send",
            "Use the proof-skill and follow its instruction exactly.",
            "--route",
            PROVIDER_ROUTE,
            "--effort",
            "low",
            "--max-output-tokens",
            "32",
        ])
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
    let rendered_transcript = transcript.to_string();
    assert!(
        rendered_transcript.contains("SKILL_PROOF_MARKER"),
        "live Runtime transcript did not contain the proof skill's private marker: {rendered_transcript}"
    );
    assert!(
        transcript["messages"]
            .as_array()
            .is_some_and(|messages| !messages.is_empty())
    );
    println!("Live Luna skill invocation: {rendered_transcript}");
}
