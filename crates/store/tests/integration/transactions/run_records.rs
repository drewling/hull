use crate::{open_store, start_work, team};
use hull_core::{AttemptId, Message, Role, RunState};

#[test]
fn transcript_messages_survive_reopen_in_order() {
    let (directory, store, project, owner) = team();
    let (_, run) = start_work(&store, project, owner);
    let attempt = AttemptId::FIRST;
    let first = Message::from_text(Role::Assistant, "durable assistant output");
    let committed = store.append_transcript(run, attempt, &first).unwrap();
    assert_eq!(committed.run, run);
    assert_eq!(committed.owner, owner);
    assert_eq!(committed.project(), Some(project));
    store
        .finish_run(run, RunState::Completed, owner, None)
        .unwrap();
    let summary = Message::from_text(Role::Assistant, "summary of completed output")
        .with_covered_up_to(first.id());
    let compacted = store.append_transcript(run, attempt, &summary).unwrap();
    assert_eq!(compacted, committed);
    drop(store);

    let records = open_store(&directory).transcripts_for_run(run).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].sequence, 0);
    assert_eq!(records[0].message, first);
    assert_eq!(records[1].sequence, 1);
    assert_eq!(records[1].message, summary);
}
