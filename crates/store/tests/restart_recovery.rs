use hull_core::{
    AttemptId, AttemptRouteSnapshot, AttemptState, CommandId, ContentBlock, ContentHash, EffectId,
    Message, MessageId, ProjectId, ProjectRelativePath, QueueItemId, Role, RunContext, RunId,
    RunState, Scope, SeatId, SourceRevision, TaskId, ToolCall, ToolCallId, ToolOutcome, ToolResult,
};
use hull_store::{Store, StoreError};
use serde_json::json;
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId, SeatId, AttemptRouteSnapshot) {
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
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"instructions"),
    );
    let run = RunId::new();
    store
        .begin_run(RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            vec![source_revision.clone()],
        ))
        .unwrap();
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "fixture-model".into(),
        source_revision,
        credential_ref: None,
    };
    (project, run, seat, route)
}

#[test]
fn restart_mid_tool_appends_interrupted_result_and_never_reruns_tool() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, owner, route) = setup(&store);
    let attempt = AttemptId::new();
    store
        .start_attempt(run, attempt, route.clone(), None)
        .unwrap();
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
        None,
        ToolOutcome::Success { content: vec![] },
    ));
    store
        .append_transcript(
            run,
            attempt,
            Message::new(MessageId::new(), Role::Tool, vec![finished]),
        )
        .unwrap();
    let effect = EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            interrupted_call,
            "fixture_tool",
            ContentHash::sha256(b"arguments"),
            owner,
        )
        .unwrap();
    store
        .mark_effect_dispatched(CommandId::new(), effect, owner)
        .unwrap();
    drop(store);

    let store = Store::open(&database).unwrap();
    let retry = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(retry.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        retry.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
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
    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, owner),
        Err(StoreError::InvalidTransition)
    ));
    store
        .start_attempt(run, AttemptId::new(), route, None)
        .unwrap();
}
