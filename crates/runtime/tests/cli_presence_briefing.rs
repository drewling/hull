use super::cli_help::{command, succeeded};
use hull_core::{
    AwayIntervalId, CommandId, OwnerFence, QueueItemId, Scope, SeatId, TaskId, Timestamp,
};
use hull_runtime::{DecisionReadContext, Runtime, RuntimeCommand, ShutdownMode, cli};
use hull_store::CreateWorkInput;
use serde_json::Value;
use std::{fs, path::Path};
use tempfile::TempDir;

fn fixture() -> TempDir {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("project")).unwrap();
    fs::create_dir_all(root.path().join("data")).unwrap();
    root
}

fn set_presence(root: &Path, mode: &str) -> Value {
    let output = command(root)
        .args(["presence", "set", mode, "--json"])
        .output()
        .unwrap();
    serde_json::from_str(succeeded(&output)).unwrap()
}

async fn seed_waiting_tasks(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    titles: &[&str],
) -> Vec<TaskId> {
    runtime.reconcile_startup(project, 100).await.unwrap();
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
    let owner = runtime
        .acquire_owner(
            project,
            seat,
            "presence-briefing-cli-test".into(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let mut tasks = Vec::with_capacity(titles.len());
    for title in titles {
        tasks.push(create_waiting_task(runtime, project, seat, owner.fence, title).await);
    }
    tasks
}

async fn create_waiting_task(
    runtime: &Runtime,
    project: hull_core::ProjectId,
    seat: SeatId,
    fence: OwnerFence,
    title: &str,
) -> TaskId {
    let task = TaskId::new();
    let item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: title.into(),
                outcome: "Record progress during Away".into(),
                done_condition: "The work is completed and verified".into(),
                first_obligation: item,
                owner: seat,
                source_revision: None,
            },
        })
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
            fence,
            reason: Some(format!("waiting for review: {title}")),
        })
        .await
        .unwrap();
    task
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
        String::from_utf8_lossy(&initial.stderr)
            .contains("No completed Away interval is available for a briefing yet")
    );

    let away = set_presence(root.path(), "away");
    assert_eq!(away["policy"]["mode"], "away");
    let interval = away["policy"]["active_interval"].clone();
    assert!(interval.is_string());
    let repeated_away = set_presence(root.path(), "away");
    assert_eq!(
        repeated_away["policy"]["revision"],
        away["policy"]["revision"]
    );
    assert_eq!(repeated_away["policy"]["active_interval"], interval);

    let (runtime, project) = cli::open_help_runtime(&root.path().join("data"))
        .await
        .unwrap();
    let tasks = seed_waiting_tasks(&runtime, project, &["Continue project work"]).await;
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
        .find(|item| item["task"] == tasks[0].to_string())
        .expect("work blocked during Away appears in the briefing");
    assert_eq!(waiting["kind"], "waiting");

    let present = set_presence(root.path(), "present");
    assert_eq!(present["policy"]["mode"], "present");
    assert!(present["policy"]["active_interval"].is_null());

    let returned_briefing = command(root.path())
        .args(["briefing", "--json"])
        .output()
        .unwrap();
    let returned_briefing: Value = serde_json::from_str(succeeded(&returned_briefing)).unwrap();
    assert_eq!(returned_briefing["interval"], interval);
    assert_eq!(returned_briefing["page_limit"], 100);
    let waiting = returned_briefing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["task"] == tasks[0].to_string())
        .expect("the latest returned Away interval remains available in the briefing");
    assert_eq!(waiting["kind"], "waiting");
}

#[tokio::test]
async fn briefing_cli_continues_pages_and_rejects_invalid_or_foreign_cursors() {
    let root = fixture();
    let away = set_presence(root.path(), "away");
    let interval = away["policy"]["active_interval"].clone();
    let interval_id: AwayIntervalId = serde_json::from_value(interval.clone()).unwrap();
    let (runtime, project) = cli::open_help_runtime(&root.path().join("data"))
        .await
        .unwrap();
    let tasks = seed_waiting_tasks(
        &runtime,
        project,
        &["First waiting item", "Second waiting item"],
    )
    .await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let first_page = runtime
        .briefing_page(&context, interval_id, None, 1)
        .await
        .unwrap();
    assert_eq!(first_page.items.len(), 1);
    let first_task = first_page.items[0].task.unwrap();
    let cursor = first_page
        .next
        .expect("second waiting task creates a continuation");
    assert!(tasks.contains(&first_task));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let second_page = command(root.path())
        .args(["briefing", "--json", "--cursor", cursor.as_encoded()])
        .output()
        .unwrap();
    let second_page: Value = serde_json::from_str(succeeded(&second_page)).unwrap();
    assert_eq!(second_page["interval"], interval);
    assert_eq!(second_page["items"].as_array().unwrap().len(), 1);
    let second_task = second_page["items"][0]["task"].as_str().unwrap();
    assert!(tasks.iter().any(|task| task.to_string() == second_task));
    assert_ne!(second_task, first_task.to_string());

    let malformed_cursor = command(root.path())
        .args(["briefing", "--json", "--cursor", "not-a-valid-cursor"])
        .output()
        .unwrap();
    assert!(!malformed_cursor.status.success());
    assert!(
        String::from_utf8_lossy(&malformed_cursor.stderr).contains("briefing cursor is invalid")
    );

    set_presence(root.path(), "present");
    let next_away = set_presence(root.path(), "away");
    assert_ne!(next_away["policy"]["active_interval"], interval);
    let active_briefing = command(root.path())
        .args(["briefing", "--json"])
        .output()
        .unwrap();
    let active_briefing: Value = serde_json::from_str(succeeded(&active_briefing)).unwrap();
    assert_eq!(
        active_briefing["interval"],
        next_away["policy"]["active_interval"]
    );
    let foreign_cursor = command(root.path())
        .args(["briefing", "--json", "--cursor", cursor.as_encoded()])
        .output()
        .unwrap();
    assert!(!foreign_cursor.status.success());
    assert!(String::from_utf8_lossy(&foreign_cursor.stderr).contains("briefing cursor is invalid"));
}
