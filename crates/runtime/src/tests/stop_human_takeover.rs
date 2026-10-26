use super::*;
use hull_core::ViewAvailability;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};

fn write_hook_config(path: &std::path::Path, config: &serde_json::Value) {
    fs::write(path.join("hooks.json"), serde_json::to_vec(config).unwrap()).unwrap();
}

async fn create_controlled_seat(runtime: &Runtime, project: ProjectId, seat: SeatId, task: TaskId) {
    create_project_and_task(runtime, project, seat, task).await;
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "assistant".into(),
        })
        .await
        .unwrap();
}

async fn wait_for_stop_hook(ready: &std::path::Path) {
    timeout(Duration::from_secs(5), async {
        while !ready.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Stop hook should be active before takeover");
}

#[tokio::test]
async fn stop_continuation_does_not_override_a_human_takeover() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let ready = root.path().join("stop-hook-ready");
    let release = root.path().join("release-stop-hook");
    let command = format!(
        "cat >/dev/null; touch '{}'; while [ ! -f '{}' ]; do sleep 0.02; done; printf '%s' '{{\"hookSpecificOutput\":{{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}}}'",
        ready.display(),
        release.display()
    );
    write_hook_config(
        &project_root,
        &serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":command}]}]}}),
    );
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(StopContinuationProvider {
            calls: provider_calls.clone(),
            saw_reason: Arc::new(AtomicBool::new(false)),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_controlled_seat(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(generate_command(
                    CommandId::new(),
                    run,
                    AttemptId::new(),
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "Yield to a human before continuing",
                    Some(64),
                ))
                .await
        })
    };
    wait_for_stop_hook(&ready).await;
    let snapshot = runtime.seat_view_snapshot(project, 20).await.unwrap();
    let seat_view = snapshot
        .seats
        .iter()
        .find(|view| view.seat == seat)
        .unwrap();
    let ViewAvailability::Available(Some(generation_id)) = seat_view.generation else {
        panic!("active seat generation should be visible");
    };
    let ViewAvailability::Available(control_revision) = seat_view.delivery.control_revision else {
        panic!("active seat control revision should be visible");
    };
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expires_at = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(2));
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            seat,
            control_revision,
            Some(HumanControlLease {
                project,
                seat,
                generation: generation_id,
                control_revision: control_revision.saturating_add(1),
                expires_at,
            }),
        )
        .await
        .unwrap();
    fs::write(&release, "release").unwrap();
    let result = generation.await.unwrap();

    assert!(
        result.is_ok(),
        "generation failed after human takeover: {result:?}"
    );
    assert_eq!(
        provider_calls.load(Ordering::SeqCst),
        1,
        "Stop continuation must not dispatch after a human takes control"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
