use hull_core::{
    Actor, ArtifactRef, CommandId, ContentBlock, ContentHash, Message, MessageId, ProjectId,
    ProjectRelativePath, QueueItemId, Role, Scope, SeatId, TaskId, Timestamp,
};
use hull_runtime::{
    Runtime, RuntimeCommand, ShutdownMode, WorkExecutionInputV1, load_host_provider_routes,
};
use hull_store::{CreateWorkInput, Store};
use serde_json::Value;
use std::{
    env, fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

const AUTH_DATA_DIR: &str = "HULL_REAL_PROVIDER_AUTH_DATA_DIR";
const RUN_ACCEPTANCE: &str = "HULL_RUN_REAL_PROVIDER_ACCEPTANCE";
const ROUTE_ID: &str = "luna";

fn run_count(database: &Path, project: ProjectId) -> usize {
    let output = Command::new("sqlite3")
        .arg("-readonly")
        .arg(database)
        .arg(format!(
            "SELECT count(*) FROM runs WHERE project_id='{project}' AND state='completed';"
        ))
        .output()
        .expect(
            "sqlite3 must be available to observe the live run without opening a second Runtime",
        );
    assert!(
        output.status.success(),
        "could not inspect disposable Runtime database"
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("sqlite3 returned a run count")
}

fn kill9(child: &mut Child) {
    child.kill().expect("send SIGKILL to hull run");
    let status = child.wait().expect("reap killed hull run");
    assert!(!status.success(), "hull run should have been killed");
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This acceptance test exercises one real provider run across process kill and restart."
)]
async fn real_luna_wake_survives_hull_run_kill_and_restart() {
    if env::var(RUN_ACCEPTANCE).ok().as_deref() != Some("1") {
        eprintln!(
            "skipped real-provider restart acceptance; set {RUN_ACCEPTANCE}=1 to run the single live 'hi' prompt"
        );
        return;
    }
    let source_data = env::var_os(AUTH_DATA_DIR)
        .map(std::path::PathBuf::from)
        .expect("set HULL_REAL_PROVIDER_AUTH_DATA_DIR to the Hull data dir with the signed-in Luna route");
    let temp = TempDir::new().expect("isolated test data directory");
    let data_dir = temp.keep();
    for file in ["provider-routes.json", "provider-auth.json"] {
        fs::copy(source_data.join(file), data_dir.join(file))
            .unwrap_or_else(|_| panic!("could not copy Hull {file} metadata"));
    }

    let configured = load_host_provider_routes(&data_dir).expect("load copied Hull OAuth route");
    assert!(
        configured
            .default_route
            .as_ref()
            .is_some_and(|route| route.as_str() == ROUTE_ID)
    );
    assert!(
        configured
            .routes
            .iter()
            .any(|route| route.id.as_str() == ROUTE_ID)
    );

    let database = data_dir.join("hull.sqlite");
    let project = ProjectId::new();
    let first_owner = SeatId::new();
    let target = SeatId::new();
    let task = TaskId::new();
    let obligation = QueueItemId::new();
    let runtime = Runtime::new(
        Store::open(&database).expect("open disposable Runtime store"),
        data_dir.join("artifacts"),
        configured.routes,
        configured.providers,
    )
    .expect("create Runtime with Hull's configured OAuth provider");

    let seed = async {
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "Disposable live-provider restart acceptance".into(),
                root: None,
            })
            .await
            .unwrap();
        for (seat, name) in [(first_owner, "handoff-source"), (target, "luna-target")] {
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
        }
        runtime
            .submit(RuntimeCommand::CreateWork {
                input: CreateWorkInput {
                    command_id: CommandId::new(),
                    task,
                    scope: Scope::new(project, None, None).unwrap(),
                    title: "Reply to hi".into(),
                    outcome: "A short greeting is persisted".into(),
                    done_condition: "The assistant response is present in the transcript".into(),
                    first_obligation: obligation,
                    owner: first_owner,
                    source_revision: None,
                },
            })
            .await
            .unwrap();
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text { text: "hi".into() }],
        );
        let bytes = serde_json::to_vec(&WorkExecutionInputV1 {
            version: 1,
            messages: vec![message],
        })
        .unwrap();
        let input = ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work/input.json")).unwrap(),
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".into()),
        };
        let input_path = data_dir.join("artifacts").join(input.path.as_str());
        fs::create_dir_all(input_path.parent().unwrap()).unwrap();
        fs::write(input_path, bytes).unwrap();
        runtime
            .submit(RuntimeCommand::SetWorkExecutionInput {
                command_id: CommandId::new(),
                project,
                task,
                actor: Actor::User,
                expected_revision: 0,
                input,
            })
            .await
            .unwrap();
        let now = Timestamp::now();
        let holder = "live-provider-seed-owner".to_owned();
        let lease = runtime
            .acquire_owner(
                first_owner,
                holder.clone(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2)),
            )
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::HandoffWork {
                command_id: CommandId::new(),
                task,
                source: obligation,
                successor: QueueItemId::new(),
                from_owner: first_owner,
                to_owner: target,
                fence: lease.fence,
            })
            .await
            .unwrap();
        runtime.release_owner(lease.fence, holder).await.unwrap();
    };
    seed.await;
    fs::write(data_dir.join("project-id"), project.as_uuid().to_string()).unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let binary = env!("CARGO_BIN_EXE_hull");
    let mut child = Command::new(binary)
        .args(["run"])
        .env("HULL_DATA_DIR", &data_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start hull run with the real Luna route");
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut completed = false;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("poll hull run") {
            panic!("hull run exited before completing the authored wake: {status}");
        }
        if run_count(&database, project) > 0 {
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    if !completed {
        kill9(&mut child);
        panic!("Luna did not complete the single 'hi' wake before timeout");
    }
    kill9(&mut child);

    let transcript = Command::new(binary)
        .args(["--json", "seat", &target.to_string(), "transcript"])
        .env("HULL_DATA_DIR", &data_dir)
        .output()
        .expect("read transcript after restarting Runtime");
    assert!(
        transcript.status.success(),
        "transcript read after restart failed"
    );
    let transcript: Value = serde_json::from_slice(&transcript.stdout).expect("JSON transcript");
    assert!(
        transcript["messages"].as_array().is_some_and(|messages| {
            messages
                .iter()
                .any(|block| block["message"]["role"] == "assistant")
        }),
        "completed real-provider transcript must survive the process kill"
    );
    let completed_runs = run_count(&database, project);
    assert_eq!(
        completed_runs, 1,
        "exactly one provider run should be persisted"
    );

    let mut resumed = Command::new(binary)
        .args(["run"])
        .env("HULL_DATA_DIR", &data_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("resume hull run from the same durable data directory");
    thread::sleep(Duration::from_secs(7));
    kill9(&mut resumed);
    assert_eq!(
        run_count(&database, project),
        completed_runs,
        "restart must not redispatch the completed wake"
    );
    println!(
        "Real Luna acceptance passed: one 'hi' wake completed, transcript persisted through SIGKILL, restart did not redispatch. Transcript: {}",
        transcript["messages"]
    );
    fs::remove_dir_all(data_dir).expect("remove disposable live-provider test data");
}
