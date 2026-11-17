use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState,
    RunTarget, SeatId, TaskId, ToolCall, ToolCallId, ToolOutcome, ToolResult,
};
use hull_store::Store;
use serde_json::json;
use tempfile::TempDir;

fn setup(store: &Store) -> (ProjectId, RunId, SeatId) {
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
        .create_task(CommandId::new(), project, task, "Work", seat)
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
    (project, run, seat)
}

#[test]
fn restart_mid_tool_appends_interrupted_result_and_never_reruns_tool() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, _) = setup(&store);
    let attempt = AttemptId::FIRST;
    let finished_call = ToolCallId::new();
    let interrupted_call = ToolCallId::new();
    let calls = [finished_call, interrupted_call]
        .map(|id| ContentBlock::ToolCall(ToolCall::new(id, "fixture_tool", json!({})).unwrap()));
    store
        .append_transcript(
            run,
            attempt,
            &Message::new(MessageId::new(), Role::Assistant, calls.to_vec()),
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
            &Message::new(MessageId::new(), Role::Tool, vec![finished]),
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

#[test]
fn restart_does_not_replay_unconfirmed_rename_over_a_newer_edit() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, seat) = setup(&store);
    let call_id = ToolCallId::new();
    let call = ToolCall::new(
        call_id,
        "project.rename_seat",
        json!({"seat": seat, "name": "First"}),
    )
    .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            &Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call)],
            ),
        )
        .unwrap();
    store
        .rename_seat_for_run_owner(
            hull_core::RenameSeatInput {
                project,
                seat,
                name: "First".into(),
                actor: hull_core::Actor::Seat(seat),
            },
            run,
            seat,
        )
        .unwrap();
    store
        .rename_seat(hull_core::RenameSeatInput {
            project,
            seat,
            name: "Later".into(),
            actor: hull_core::Actor::User,
        })
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let roster = store.project_roster(project, 10).unwrap();
    assert_eq!(
        roster
            .seats
            .iter()
            .find(|record| record.id == seat)
            .unwrap()
            .name,
        "Later"
    );
    let transcript = store.transcripts_for_run(run).unwrap();
    let [ContentBlock::ToolResult(result)] = transcript.last().unwrap().message.content() else {
        panic!("expected interrupted result");
    };
    assert_eq!(result.call_id(), call_id);
    assert!(matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "interrupted"));
    assert_eq!(
        store.run_record(Some(project), run).unwrap().unwrap().state,
        RunState::Interrupted
    );
}
