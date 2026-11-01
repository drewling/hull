use super::take_read_hash;
use crate::{Runtime, ShutdownMode, Store, ToolRegistration};
use hull_core::{
    ContentBlock, ContentHash, Generation, OwnerFence, ProjectId, RunContext, RunId, Scope, SeatId,
    TaskId, ToolCall, ToolCallId, ToolOutcome,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn paged_runtime_reads_never_create_or_retain_whole_file_edit_authority() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("text.txt"), "abcdefgh").unwrap();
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
    let full = ToolCall::new(
        ToolCallId::new(),
        "project.read_file",
        json!({"path":"text.txt"}),
    )
    .unwrap();
    let outcome = runtime
        .project_file_read(
            project,
            directory.path().into(),
            &context,
            1,
            &full,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(outcome, ToolOutcome::Success { content } if matches!(&content[0], ContentBlock::Text {text} if text == "abcdefgh"))
    );
    assert_eq!(
        take_read_hash(&runtime, project, seat, run, 2, "text.txt"),
        Some(ContentHash::sha256(b"abcdefgh"))
    );
    // Re-establish a legacy receipt, then prove a partial read invalidates it.
    runtime
        .project_file_read(
            project,
            directory.path().into(),
            &context,
            1,
            &full,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let version = ContentHash::sha256(b"abcdefgh");
    for arguments in [
        json!({"path":"text.txt", "offset":0,"max_bytes":4}),
        json!({"path":"text.txt", "offset":4,"max_bytes":4,"version":version.as_str()}),
        json!({"path":"text.txt", "offset":0,"max_bytes":64}),
    ] {
        let call = ToolCall::new(ToolCallId::new(), "project.read_file", arguments).unwrap();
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
        assert!(matches!(outcome, ToolOutcome::Success { .. }));
        assert!(take_read_hash(&runtime, project, seat, run, 2, "text.txt").is_none());
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
