use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunId, RunState, RunTarget,
    SeatId, TaskId, ToolCall, ToolCallId, ToolOutcome, ToolResult,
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
            project,
            "Restart recovery",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    store.create_task(project, task, "Work", seat).unwrap();
    let run = RunId::new();
    crate::begin_run(store, run, RunTarget::Project { project, task }, seat);
    (project, run, seat)
}

#[test]
fn restart_mid_tool_marks_run_interrupted_without_changing_transcript() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let (project, run, seat) = setup(&store);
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
            &Message::new(MessageId::new(), Role::Tool, vec![finished.clone()]),
        )
        .unwrap();
    drop(store);
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "UPDATE runs SET started_at='2026-12-16T06:19:05Z';
             UPDATE transcripts SET created_at='2026-12-16T06:19:24Z';",
        )
        .unwrap();

    let store = Store::open(&database).unwrap();
    let record = store.run_record(Some(project), run).unwrap().unwrap();
    assert_eq!(record.state, RunState::Interrupted);
    assert_eq!(record.attempt, attempt);
    let ended: String = connection
        .query_row("SELECT ended_at FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        ended, "2026-12-16T06:19:24Z",
        "it ended when it last worked"
    );
    let transcript = store.transcripts_for_run(run).unwrap();
    assert_eq!(transcript.len(), 2, "restart does not add a tool result");
    assert_eq!(transcript[0].message.content(), calls);
    assert_eq!(transcript[1].message.content(), &[finished]);
    assert!(
        !store
            .completed_chat_history(project, seat)
            .unwrap()
            .is_empty(),
        "the next turn sees what the interrupted run confirmed"
    );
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
    let rename = |name: &str, actor| hull_core::RenameSeatInput {
        project,
        seat,
        name: name.into(),
        actor,
    };
    store
        .rename_seat_for_run_owner(rename("First", hull_core::Actor::Seat(seat)), run, seat)
        .unwrap();
    store
        .rename_seat(rename("Later", hull_core::Actor::User))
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
    assert_eq!(store.transcripts_for_run(run).unwrap().len(), 1);
    assert_eq!(
        store.run_record(Some(project), run).unwrap().unwrap().state,
        RunState::Interrupted
    );
}
