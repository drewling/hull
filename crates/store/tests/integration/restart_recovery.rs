use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, QueueItemId, Role, RunId,
    RunState, RunTarget, SeatId, TaskId, ToolCall, ToolCallId, ToolOutcome, ToolResult,
};
use hull_store::Store;
use serde_json::json;
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            "Restart recovery",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Worker", "worker")
        .unwrap();
    store
        .create_task(
            CommandId::new(),
            project,
            task,
            "Work",
            QueueItemId::new(),
            seat,
        )
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    (project, run)
}

#[test]
fn restart_mid_tool_appends_interrupted_result_and_never_reruns_tool() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run) = setup(&store);
    let attempt = AttemptId::FIRST;
    let finished_call = ToolCallId::new();
    let interrupted_call = ToolCallId::new();
    let calls = [finished_call, interrupted_call]
        .map(|id| ContentBlock::ToolCall(ToolCall::new(id, "fixture_tool", json!({})).unwrap()));
    store
        .append_transcript(
            run,
            attempt,
            Message::new(MessageId::new(), Role::Assistant, calls.to_vec()),
        )
        .unwrap();
    let finished = ContentBlock::ToolResult(ToolResult::new(
        finished_call,
        ToolOutcome::Success { content: vec![] },
    ));
    store
        .append_transcript(
            run,
            attempt,
            Message::new(MessageId::new(), Role::Tool, vec![finished]),
        )
        .unwrap();
    drop(store);

    let store = Store::open(&database).unwrap();
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Interrupted);
    assert_eq!(record.attempt, attempt);
    let transcript = store.transcripts_for_run(run).unwrap();
    assert_eq!(transcript.len(), 3, "only the unmatched call gets a result");
    assert_eq!(transcript[2].message.role(), Role::Tool);
    let [ContentBlock::ToolResult(result)] = transcript[2].message.content() else {
        panic!("the last message is the synthetic tool result");
    };
    assert_eq!(result.call_id(), interrupted_call);
    assert!(matches!(
        result.outcome(),
        ToolOutcome::Error { message, .. } if message.starts_with("Interrupted by app restart")
    ));
}
