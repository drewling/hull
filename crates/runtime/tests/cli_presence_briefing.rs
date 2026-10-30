use super::cli_help::{command, succeeded};
use hull_core::{CommandId, QueueItemId, Scope, SeatId, TaskId, Timestamp};
use hull_runtime::{RuntimeCommand, ShutdownMode, cli};
use hull_store::CreateWorkInput;
use serde_json::Value;
use std::fs;
use tempfile::TempDir;

fn fixture() -> TempDir {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("project")).unwrap();
    fs::create_dir_all(root.path().join("data")).unwrap();
    root
}

#[tokio::test]
async fn presence_commands_brief_work_created_during_away_without_provider_work() {
    let root = fixture();
    let initial = command(root.path())
        .args(["briefing", "--json"])
        .output()
        .unwrap();
    assert!(!initial.status.success());
    assert!(
        String::from_utf8_lossy(&initial.stderr).contains("run `hull presence set away` first")
    );

    let away = command(root.path())
        .args(["presence", "set", "away", "--json"])
        .output()
        .unwrap();
    let away: Value = serde_json::from_str(succeeded(&away)).unwrap();
    assert_eq!(away["policy"]["mode"], "away");
    let interval = away["policy"]["active_interval"].clone();
    assert!(interval.is_string());

    let repeated_away = command(root.path())
        .args(["presence", "set", "away", "--json"])
        .output()
        .unwrap();
    let repeated_away: Value = serde_json::from_str(succeeded(&repeated_away)).unwrap();
    assert_eq!(
        repeated_away["policy"]["revision"],
        away["policy"]["revision"]
    );
    assert_eq!(repeated_away["policy"]["active_interval"], interval);

    let (runtime, project) = cli::open_help_runtime(&root.path().join("data"))
        .await
        .unwrap();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Away-period worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let task = TaskId::new();
    let item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Continue project work".into(),
                outcome: "Record progress during Away".into(),
                done_condition: "The work is completed and verified".into(),
                first_obligation: item,
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            "presence-briefing-cli-test".into(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let snapshot = runtime.work_snapshot(project, task, 32).await.unwrap();
    let obligation = snapshot
        .obligations
        .iter()
        .find(|obligation| obligation.id == item)
        .unwrap();
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item,
            expected_queue_version: obligation.queue_version,
            fence: owner.fence,
            reason: Some("waiting for review while the owner is away".into()),
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let briefing = command(root.path())
        .args(["briefing", "--json"])
        .output()
        .unwrap();
    let briefing: Value = serde_json::from_str(succeeded(&briefing)).unwrap();
    assert_eq!(briefing["interval"], interval);
    assert_eq!(briefing["page_limit"], 100);
    let waiting = briefing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["task"] == task.to_string())
        .expect("work blocked during Away appears in the briefing");
    assert_eq!(waiting["kind"], "waiting");

    let present = command(root.path())
        .args(["presence", "set", "present", "--json"])
        .output()
        .unwrap();
    let present: Value = serde_json::from_str(succeeded(&present)).unwrap();
    assert_eq!(present["policy"]["mode"], "present");
    assert!(present["policy"]["active_interval"].is_null());
}
