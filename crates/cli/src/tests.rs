use super::*;
use hull_runtime::ShutdownMode;

mod foreground_routines;

#[cfg(unix)]
#[tokio::test]
async fn init_rejects_a_project_root_replaced_by_a_symlink() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let (runtime, _) = open_runtime(directory.path()).await.unwrap();
    let root = directory.path().join("project");
    let outside = directory.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("AGENTS.md"), "private instructions").unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Preview".into(), root.clone())
        .await
        .unwrap();
    fs::rename(&root, directory.path().join("original")).unwrap();
    symlink(&outside, &root).unwrap();

    let error = init::dispatch(&runtime, project, None, "/init")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("read project root"));
    assert!(!error.to_string().contains("private instructions"));
    assert_eq!(
        fs::read_to_string(outside.join("AGENTS.md")).unwrap(),
        "private instructions"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cli_slash_send_uses_runtime_discovery_and_keeps_the_original_message() {
    let data_dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    fs::create_dir_all(workspace.path().join(".agents/commands")).unwrap();
    fs::write(
        workspace.path().join(".agents/commands/review.md"),
        "Review the project request: $ARGUMENTS\n---\nThen summarize the findings.",
    )
    .unwrap();
    let (runtime, _) = open_runtime(data_dir.path()).await.unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(
            project,
            "Command fixture".to_owned(),
            workspace.path().to_path_buf(),
        )
        .await
        .unwrap();

    let message = message_for_send(&runtime, project, "/review inspect logging")
        .await
        .unwrap();
    assert_eq!(message.content().len(), 2);
    assert!(matches!(
        &message.content()[0],
        hull_core::ContentBlock::Text { text } if text.contains("Review the project request: inspect logging")
            && text.contains("Then summarize the findings.")
    ));
    assert!(matches!(
        &message.content()[1],
        hull_core::ContentBlock::Text { text } if text == "/review inspect logging"
    ));
    assert_eq!(
        message_for_send(&runtime, project, "/compact 'unclosed")
            .await
            .unwrap_err()
            .to_string(),
        "built-in command /compact is not supported by seat send; use /help for available CLI operations"
    );
    assert_eq!(
        message_for_send(&runtime, project, "/help")
            .await
            .unwrap_err()
            .to_string(),
        "built-in command /help is not supported by seat send; use /help for available CLI operations"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[test]
fn pipe_usage_delta_reports_cost_only_when_every_response_was_priced() {
    let seat = hull_core::UsageSubject::Seat(hull_core::SeatId::new());
    let mut before = hull_core::UsageTotals::empty(seat);
    before.input_tokens = 2;
    before.responses = 1;
    before.priced_responses = 1;
    before.cost_microusd = 10;
    let mut after = before;
    after.input_tokens = 5;
    after.output_tokens = 8;
    after.responses = 2;
    after.priced_responses = 2;
    after.cost_microusd = 25;

    let delta = usage_delta(&before, &after);
    assert_eq!(delta["tokens"]["input"], 3);
    assert_eq!(delta["tokens"]["output"], 8);
    assert_eq!(delta["cost_microusd"], 15);

    after.priced_responses = 1;
    assert!(usage_delta(&before, &after)["cost_microusd"].is_null());
}
