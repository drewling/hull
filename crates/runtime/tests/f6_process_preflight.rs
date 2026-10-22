//! F6 preflight proving Store-owned `SQLite` durability across OS processes.
//!
//! This is deliberately not the final F6 Runtime acceptance test. The child writes through the
//! public Store API, is killed after a committed task checkpoint, and a fresh process reopens the
//! same database. Once the merged F5b Runtime launch/recovery contract is available, extend this
//! path to start the production Runtime facade in the child and assert its recovered run/effect
//! state. The coordinator test verifies exclusive ownership, not concurrent multi-writer support.

use hull_core::{CommandId, ProjectId, QueueItemId, SeatId, TaskId};
use hull_store::{Store, StoreError};
use std::{
    env,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use tempfile::TempDir;

#[path = "support/kill_harness.rs"]
mod kill_harness;

const CHILD_MODE: &str = "HULL_F6_CHILD_MODE";
const DATABASE_PATH: &str = "HULL_F6_DATABASE_PATH";
const PROJECT_ID: &str = "HULL_F6_PROJECT_ID_JSON";
const TASK_ID: &str = "HULL_F6_TASK_ID_JSON";

fn child_command(mode: &str, database: &Path) -> Command {
    let mut command = Command::new(env::current_exe().expect("test executable path"));
    command
        .arg("--exact")
        .arg("f6_child_process_entrypoint")
        .arg("--nocapture")
        .env(CHILD_MODE, mode)
        .env(DATABASE_PATH, database);
    command
}

#[test]
fn f6_child_process_entrypoint() {
    let Ok(mode) = env::var(CHILD_MODE) else {
        return;
    };
    let database = env::var_os(DATABASE_PATH).expect("child database path is set");

    match mode.as_str() {
        "write-checkpoint-and-wait" => {
            let project: ProjectId =
                serde_json::from_str(&env::var(PROJECT_ID).expect("child project ID is set"))
                    .expect("child project ID is valid JSON");
            let task: TaskId =
                serde_json::from_str(&env::var(TASK_ID).expect("child task ID is set"))
                    .expect("child task ID is valid JSON");
            let store = Store::open(database).expect("child opens the database coordinator");
            store
                .create_project(CommandId::new(), project, "F6 process restart")
                .expect("commit project before checkpoint");
            store
                .create_task(
                    CommandId::new(),
                    project,
                    task,
                    "committed before process kill",
                    QueueItemId::new(),
                    SeatId::new(),
                )
                .expect("commit task before checkpoint");
            println!("F6_CHECKPOINT_COMMITTED project={project} task={task}");
            io::stdout().flush().expect("flush checkpoint marker");
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "open-second-coordinator" => match Store::open_with_lock_wait(database, Duration::ZERO) {
            Err(StoreError::CoordinatorAlreadyRunning) => {
                println!("F6_SECOND_COORDINATOR_REJECTED");
            }
            Err(error) => panic!("expected coordinator lock error, got {error:?}"),
            Ok(_store) => panic!("second process unexpectedly acquired coordinator lock"),
        },
        "verify-reopened-checkpoint" => {
            let project: ProjectId =
                serde_json::from_str(&env::var(PROJECT_ID).expect("child project ID is set"))
                    .expect("child project ID is valid JSON");
            let task: TaskId =
                serde_json::from_str(&env::var(TASK_ID).expect("child task ID is set"))
                    .expect("child task ID is valid JSON");
            let store = Store::open(database).expect("recovery child opens the database");
            let snapshot = store.snapshot(project).expect("read recovered snapshot");
            assert!(snapshot.tasks.iter().any(|stored| stored.id == task));
            println!("F6_RECOVERED project={project} task={task}");
        }
        _ => panic!("unknown F6 child mode: {mode}"),
    }
}

#[test]
fn committed_store_checkpoint_survives_kill_and_reopen_in_a_new_process() {
    let root = TempDir::new().expect("temporary project root");
    let database = root.path().join("store.sqlite");
    let project = ProjectId::new();
    let task = TaskId::new();
    let mut command = child_command("write-checkpoint-and-wait", &database);
    command
        .env(
            PROJECT_ID,
            serde_json::to_string(&project).expect("serialize project ID"),
        )
        .env(
            TASK_ID,
            serde_json::to_string(&task).expect("serialize task ID"),
        );

    let mut child = kill_harness::KillHarness::spawn(&mut command)
        .expect("start isolated Store checkpoint process");
    let marker = format!("F6_CHECKPOINT_COMMITTED project={project} task={task}");
    child
        .wait_for_output(&marker, Duration::from_secs(10))
        .expect("observe committed checkpoint before crash");
    let status = child
        .kill9_and_wait()
        .expect("kill and reap the checkpoint process");
    assert!(!status.success(), "the checkpoint writer must be killed");

    let output = child_command("verify-reopened-checkpoint", &database)
        .env(
            PROJECT_ID,
            serde_json::to_string(&project).expect("serialize project ID"),
        )
        .env(
            TASK_ID,
            serde_json::to_string(&task).expect("serialize task ID"),
        )
        .output()
        .expect("start a new process to reopen the database");
    assert!(
        output.status.success(),
        "recovery child must observe committed task; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let recovered = format!("F6_RECOVERED project={project} task={task}");
    assert!(String::from_utf8_lossy(&output.stdout).contains(&recovered));
}

#[test]
fn second_process_cannot_open_a_database_with_a_live_coordinator() {
    let root = TempDir::new().expect("temporary project root");
    let database = root.path().join("store.sqlite");
    let coordinator = Store::open(&database).expect("parent owns coordinator lock");

    let output = child_command("open-second-coordinator", &database)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("launch independent process against same database");

    assert!(
        output.status.success(),
        "child must report expected exclusive-coordinator rejection; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("F6_SECOND_COORDINATOR_REJECTED"));
    coordinator
        .verify_durability()
        .expect("parent coordinator remains usable after second-process rejection");
}
