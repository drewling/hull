use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "support/live_auth.rs"]
mod live_auth;

use hull_core::{CommandId, DeliveryPolicy, ProjectId, SeatId, ViewAvailability};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
const PROVIDER_ROUTE: &str = "luna";

fn write_proof_skill(project_root: &Path) {
    let skill_dir = project_root.join(".agents/skills/proof-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: proof-skill\ndescription: Load this tiny skill when asked to invoke the proof skill.\n---\nInclude the exact marker SKILL_PROOF_MARKER in your final answer.",
    )
    .unwrap();
}

fn write_proof_command(project_root: &Path) -> PathBuf {
    let command_dir = project_root.join(".agents/commands");
    fs::create_dir_all(&command_dir).unwrap();
    let source = command_dir.join("triage.md");
    fs::write(
        &source,
        "---\ndescription: Expand a ticket triage request using project notes.\n---\nFor $1, use @context.md and load proof-skill. Your final answer must be exactly READY.",
    )
    .unwrap();
    fs::write(project_root.join("context.md"), "ONLY_CONTEXT_MARKER").unwrap();
    source
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn optional_saved_oauth_route_skill_and_command_use_hull_cli_and_disposable_data() {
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
    let provider_route =
        env::var("HULL_REAL_PROVIDER_ROUTE").unwrap_or_else(|_| PROVIDER_ROUTE.into());
    let provider_effort = env::var("HULL_REAL_PROVIDER_EFFORT").unwrap_or_else(|_| "low".into());
    let max_output_tokens =
        env::var("HULL_REAL_PROVIDER_MAX_OUTPUT_TOKENS").unwrap_or_else(|_| "32".into());
    let Some(auth_dir) = env::var_os("HULL_REAL_PROVIDER_AUTH_DIR").map(PathBuf::from) else {
        panic!("HULL_REAL_PROVIDER_AUTH_DIR must point to saved Hull OAuth metadata");
    };
    let Some(scratch_root) = env::var_os("HULL_REAL_PROVIDER_SCRATCH_DIR").map(PathBuf::from)
    else {
        panic!("HULL_REAL_PROVIDER_SCRATCH_DIR must point inside HULL_SCRATCH_DIR");
    };
    let Some(allowed_root) = env::var_os("HULL_SCRATCH_DIR").map(PathBuf::from) else {
        panic!("HULL_SCRATCH_DIR must point to the Hull scratch directory");
    };
    let allowed_root = fs::canonicalize(allowed_root).expect("Hull scratch directory exists");
    let scratch_root =
        fs::canonicalize(&scratch_root).expect("real-provider scratch directory exists");
    assert!(
        scratch_root.starts_with(&allowed_root),
        "real-provider data must stay under HULL_SCRATCH_DIR"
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
    live_auth::copy_saved_oauth_metadata(&auth_dir, data_dir)
        .unwrap_or_else(|error| panic!("copy approved saved OAuth metadata: {error}"));

    let project = ProjectId::new();
    let seat = SeatId::new();
    let project_root = data_dir.join("skill-project");
    write_proof_skill(&project_root);
    let command_proof = env::var("HULL_REAL_PROVIDER_COMMAND_PROOF").as_deref() == Ok("1");
    let command_source = command_proof.then(|| write_proof_command(&project_root));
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
    let child_home = env::var_os("HULL_REAL_PROVIDER_CHILD_HOME")
        .map_or_else(|| data_dir.to_path_buf(), PathBuf::from);
    let mut send_command = Command::new(binary);
    send_command
        .env("HULL_DATA_DIR", data_dir)
        .env("HOME", &child_home)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .args([
            "--json",
            "seat",
            &seat,
            "send",
            if command_proof {
                "/triage urgent"
            } else {
                "Use the proof-skill and follow its instruction exactly."
            },
            "--route",
            &provider_route,
        ]);
    if provider_effort != "unset" {
        send_command.args(["--effort", &provider_effort]);
    }
    send_command.args(["--max-output-tokens", &max_output_tokens]);
    let send = send_command.output().unwrap();
    assert!(
        send.status.success(),
        "Hull CLI send failed: {}",
        String::from_utf8_lossy(&send.stderr)
    );
    let transcript = Command::new(binary)
        .env("HULL_DATA_DIR", data_dir)
        .env("HOME", &child_home)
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
    if command_proof {
        assert!(
            rendered_transcript.contains("ONLY_CONTEXT_MARKER"),
            "expanded command did not lead to reading its context file: {rendered_transcript}"
        );
        assert!(
            rendered_transcript.contains("SKILL_PROOF_MARKER"),
            "expanded command did not lead to loading its skill: {rendered_transcript}"
        );
        assert!(
            rendered_transcript.contains("\"name\":\"skill\"")
                && rendered_transcript.contains("\"name\":\"project.read_file\"")
                && rendered_transcript.contains("\"path\":\"context.md\""),
            "transcript is missing the expected skill and context tool calls: {rendered_transcript}"
        );
        assert!(
            rendered_transcript.contains("READY"),
            "assistant did not follow the command's final-answer instruction: {rendered_transcript}"
        );
        assert!(
            command_source
                .as_ref()
                .is_some_and(|source| source.is_file())
        );
        println!(
            "Live custom command and skill proof passed: route={provider_route}; source=.agents/commands/triage.md; observed=skill invocation, context read, READY"
        );
    } else {
        println!("Live saved-OAuth {provider_route} skill invocation: {rendered_transcript}");
    }
}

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
        panic!("HULL_REAL_PROVIDER_SCRATCH_DIR must point inside HULL_SCRATCH_DIR");
    };
    let Some(allowed_root) = env::var_os("HULL_SCRATCH_DIR").map(PathBuf::from) else {
        panic!("HULL_SCRATCH_DIR must point to the Hull scratch directory");
    };
    let allowed_root = fs::canonicalize(allowed_root).expect("Hull scratch directory exists");
    let scratch_root =
        fs::canonicalize(&scratch_root).expect("real-provider scratch directory exists");
    assert!(
        scratch_root.starts_with(&allowed_root),
        "real-provider data must stay under HULL_SCRATCH_DIR"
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
