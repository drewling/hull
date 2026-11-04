use super::take_read_hash;
use crate::{Runtime, ShutdownMode, Store, ToolRegistration};
use hull_core::{
    ContentBlock, Generation, OwnerFence, ProjectId, RunContext, RunId, Scope, SeatId, TaskId,
    ToolCall, ToolCallId, ToolOutcome,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn path_only_read_of_oversized_file_returns_a_truncated_prefix_without_edit_authority() {
    let directory = tempfile::tempdir().unwrap();
    let contents = "read me\n".repeat((3 * 1024 * 1024 / 8) + 1);
    std::fs::write(directory.path().join("large.txt"), &contents).unwrap();
    let project = ProjectId::new();
    let runtime = Runtime::new_with_tools(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        vec![ToolRegistration::project_file_read(
            project,
            directory.path(),
        )],
    )
    .unwrap();
    let seat = SeatId::new();
    let run = RunId::new();
    let context = RunContext::new(
        run,
        TaskId::new(),
        Scope::new(project, None, None).unwrap(),
        OwnerFence::new(seat, Generation::FIRST),
        vec![],
    );
    let call = ToolCall::new(
        ToolCallId::new(),
        "project.read_file",
        json!({"path":"large.txt"}),
    )
    .unwrap();

    let outcome = runtime
        .project_file_read(
            project,
            directory.path().into(),
            &context,
            1,
            &call,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let ToolOutcome::Success { content } = outcome else {
        panic!("expected a truncated prefix for an oversized path-only read")
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("expected text")
    };
    assert!(text.starts_with("read me\nread me\n"));
    assert!(text.contains("[Truncated: showing the first 65536 of"));
    assert_eq!(
        take_read_hash(&runtime, project, seat, run, 2, "large.txt"),
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
