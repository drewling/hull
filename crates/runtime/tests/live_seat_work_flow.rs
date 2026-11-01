use hull_core::{
    Actor, CommandId, DeliveryPolicy, ProjectId, SeatId, TodoStatus, ViewAvailability,
};
use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode};
use hull_store::Store;
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[path = "support/live_auth.rs"]
mod live_auth;

const LIVE_ACCEPTANCE_ENV: &str = "HULL_RUN_REAL_PROVIDER_ACCEPTANCE";
const ROUTE: &str = "luna";
const EFFORT: &str = "low";
const MCP_FIXTURE: &str = "fixture slice12 flow";

struct Fixture {
    _scratch: tempfile::TempDir,
    data_dir: PathBuf,
    project_root: PathBuf,
    project: ProjectId,
    seat: SeatId,
}

fn write_mcp_config(project_root: &Path, data_dir: &Path) {
    let config = serde_json::json!({
        "mcpServers": {
            "slice12-fixture": {
                "type": "stdio",
                "command": "python3",
                "args": [
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../mcp/tests/fixtures/server.py"),
                    "stdio"
                ],
                "env": {
                    "MCP_CALL_LOG": data_dir.join("mcp-calls.jsonl"),
                    "MCP_EXIT_MARKER": data_dir.join("mcp-exited")
                }
            }
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).expect("serialize MCP config"),
    )
    .expect("write project MCP config");
}

#[allow(clippy::too_many_lines)]
async fn prepare_fixture() -> Fixture {
    let home = PathBuf::from(env::var_os("HOME").expect("real HOME is required"));
    let scratch_root = PathBuf::from(
        env::var_os("HULL_REAL_PROVIDER_SCRATCH_DIR")
            .expect("set HULL_REAL_PROVIDER_SCRATCH_DIR under ~/.jcode/scratch"),
    );
    let canonical_scratch = fs::canonicalize(&scratch_root).expect("scratch directory exists");
    let allowed_root = fs::canonicalize(home.join(".jcode/scratch"))
        .expect("approved Jcode scratch directory exists");
    assert!(
        canonical_scratch.starts_with(&allowed_root),
        "real-provider data must stay under ~/.jcode/scratch"
    );
    let auth_dir = PathBuf::from(
        env::var_os("HULL_REAL_PROVIDER_AUTH_DIR")
            .expect("set HULL_REAL_PROVIDER_AUTH_DIR to saved Hull auth metadata"),
    );
    for name in ["provider-routes.json", "provider-auth.json"] {
        assert!(
            auth_dir.join(name).is_file(),
            "saved metadata missing {name}"
        );
    }

    let scratch = tempfile::Builder::new()
        .prefix("hull-live-seat-work-flow-")
        .tempdir_in(canonical_scratch)
        .expect("create isolated acceptance scratch");
    let data_dir = scratch.path().join("hull-data");
    let project_root = data_dir.join("project");
    fs::create_dir_all(&project_root).expect("create isolated project root");
    live_auth::copy_saved_oauth_metadata(&auth_dir, &data_dir)
        .unwrap_or_else(|error| panic!("copy approved saved OAuth metadata: {error}"));
    fs::write(project_root.join("seed.md"), "ORIGINAL_MARKER\n")
        .expect("seed isolated project file");
    write_mcp_config(&project_root, &data_dir);

    let project = ProjectId::new();
    let seat = SeatId::new();
    let runtime = Runtime::new(
        Store::open(data_dir.join("hull.sqlite")).expect("open isolated Store"),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .expect("create seed Runtime");
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Live seat work flow proof".into(),
            root: Some(project_root.clone()),
        })
        .await
        .expect("seed project");
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Live proof seat".into(),
            role: "implementer".into(),
        })
        .await
        .expect("seed seat");
    let snapshot = runtime
        .seat_view_snapshot(project, 10)
        .await
        .expect("read seat delivery state");
    let seat_view = snapshot
        .seats
        .iter()
        .find(|entry| entry.seat == seat)
        .expect("seeded seat appears in projection");
    let ViewAvailability::Available(generation) = seat_view.generation else {
        panic!("seeded seat generation is available");
    };
    let ViewAvailability::Available(revision) = seat_view.delivery.control_revision else {
        panic!("seeded seat control revision is available");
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
        .expect("allow the seat to receive its CLI request");
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string())
        .expect("seed the CLI project identity");
    runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .expect("close the seed Runtime before CLI startup");

    Fixture {
        _scratch: scratch,
        data_dir,
        project_root,
        project,
        seat,
    }
}

fn cli_output(cli: &Path, data_dir: &Path, args: &[&str]) -> Output {
    Command::new(cli)
        .args(args)
        .env("HULL_DATA_DIR", data_dir)
        .env("HOME", env::var_os("HOME").expect("real HOME is required"))
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .expect("run signed Hull CLI against scratch data")
}

fn assert_flow_transcript(transcript: &Value) -> String {
    let rendered = transcript.to_string();
    for tool in [
        "todo",
        "project.read_file",
        "project.edit",
        "project.grep",
        "project.glob",
        "project.list_dir",
        "shell",
        "echo",
    ] {
        assert!(
            rendered.contains(&format!("\"name\":\"{tool}\"")),
            "signed CLI transcript omitted {tool}: {rendered}"
        );
    }
    for evidence in [
        "ORIGINAL_MARKER",
        "EDITED_MARKER",
        "SHELL_MARKER",
        MCP_FIXTURE,
    ] {
        assert!(
            rendered.contains(evidence),
            "signed CLI transcript omitted {evidence}: {rendered}"
        );
    }
    rendered
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn signed_cli_seat_finishes_saved_todo_plan_through_project_tools_and_mcp() {
    if env::var(LIVE_ACCEPTANCE_ENV).ok().as_deref() != Some("1") {
        eprintln!("skipped live seat work flow: set {LIVE_ACCEPTANCE_ENV}=1 to opt in");
        return;
    }

    let cli = PathBuf::from(
        env::var_os("HULL_SIGNED_HULL_CLI")
            .expect("set HULL_SIGNED_HULL_CLI to the signed Hull executable"),
    );
    assert!(cli.is_file(), "signed Hull CLI path does not exist");
    let fixture = prepare_fixture().await;
    let seat = fixture.seat.to_string();
    let prompt = r#"Use these three todo IDs/titles exactly: {"id":"10000000-0000-4000-8000-000000000001","title":"Inspect seed","status":"in_progress"}, {"id":"10000000-0000-4000-8000-000000000002","title":"Update seed","status":"pending"}, {"id":"10000000-0000-4000-8000-000000000003","title":"Verify project tools and command","status":"pending"}. Replace todo revision 0 with them. Read seed.md, then in a later tool round edit ORIGINAL_MARKER to EDITED_MARKER. Grep EDITED_MARKER, glob *.md, list the project root without a path, run shell command printf SHELL_MARKER, and call configured MCP echo with text fixture slice12 flow. If all succeed, replace the latest todo revision with the same IDs/titles, all completed. Do not invent results. Final answer exactly SEAT_FLOW_OK."#;
    let send_output = cli_output(
        &cli,
        &fixture.data_dir,
        &[
            "--json",
            "seat",
            &seat,
            "send",
            prompt,
            "--route",
            ROUTE,
            "--effort",
            EFFORT,
            "--max-output-tokens",
            "256",
        ],
    );
    assert!(
        send_output.status.success(),
        "signed CLI send failed; stdout={} stderr={}",
        String::from_utf8_lossy(&send_output.stdout),
        String::from_utf8_lossy(&send_output.stderr)
    );

    let transcript_output = cli_output(
        &cli,
        &fixture.data_dir,
        &["--json", "seat", &seat, "transcript"],
    );
    assert!(
        transcript_output.status.success(),
        "signed CLI transcript failed: {}",
        String::from_utf8_lossy(&transcript_output.stderr)
    );
    let transcript: Value =
        serde_json::from_slice(&transcript_output.stdout).expect("CLI returns transcript JSON");
    let rendered = assert_flow_transcript(&transcript);
    assert!(
        String::from_utf8_lossy(&send_output.stdout).contains("SEAT_FLOW_OK")
            || rendered.contains("SEAT_FLOW_OK"),
        "seat did not return the requested completion marker: {rendered}"
    );
    assert_eq!(
        fs::read_to_string(fixture.project_root.join("seed.md")).expect("read edited project file"),
        "EDITED_MARKER\n"
    );

    let store = Store::open(fixture.data_dir.join("hull.sqlite")).expect("open saved Store");
    let plan = store
        .get_seat_todo_plan(
            Actor::User,
            &[fixture.project],
            fixture.project,
            fixture.seat,
        )
        .expect("read the seat's persisted plan as the local user");
    assert!(
        plan.items.len() >= 3,
        "saved plan should contain at least three items, got {:?}; transcript: {rendered}",
        plan.items
    );
    assert!(
        plan.items
            .iter()
            .all(|item| item.status == TodoStatus::Completed),
        "saved plan should be entirely complete: {:?}",
        plan.items
    );
    for item in &plan.items {
        assert!(
            rendered.contains(&item.title),
            "transcript lacks saved item {}",
            item.title
        );
    }

    let call_log = fs::read_to_string(fixture.data_dir.join("mcp-calls.jsonl"))
        .expect("configured MCP server recorded its call");
    let calls = call_log.lines().collect::<Vec<_>>();
    assert_eq!(calls.len(), 1, "the seat should call MCP exactly once");
    let call: Value = serde_json::from_str(calls[0]).expect("MCP call log entry is JSON");
    assert_eq!(call["name"], "echo");
    assert_eq!(call["arguments"]["text"], MCP_FIXTURE);

    println!(
        "Live signed CLI proof passed: route={ROUTE}, effort={EFFORT}, seat={seat}, saved_todos={}, project_tools=read/edit/grep/glob/list_dir/shell, configured_mcp_calls=1, final=SEAT_FLOW_OK",
        plan.items.len()
    );
    println!(
        "Live signed CLI output: {}",
        String::from_utf8_lossy(&send_output.stdout).trim()
    );
}
