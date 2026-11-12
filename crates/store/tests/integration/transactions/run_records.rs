use super::*;

#[test]
fn transcript_messages_survive_reopen_in_order() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, context) = create_run(&store, project, owner);
    let run = context.id;
    store.begin_run(&context).unwrap();
    let attempt = hull_core::AttemptId::FIRST;
    let first = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "durable assistant output".to_owned(),
        }],
    );
    let committed = store
        .append_transcript(run, attempt, first.clone())
        .unwrap();
    assert_eq!(committed.run, run);
    assert_eq!(committed.owner, owner);
    assert_eq!(committed.project(), Some(project));
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    let summary = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "summary of completed output".to_owned(),
        }],
    )
    .with_covered_up_to(first.id());
    let compacted = store
        .append_transcript(run, attempt, summary.clone())
        .unwrap();
    assert_eq!(compacted, committed);
    drop(store);

    let reopened = Store::open(database).unwrap();
    let records = reopened.transcripts_for_run(run).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].sequence, 0);
    assert_eq!(records[0].message, first);
    assert_eq!(records[1].sequence, 1);
    assert_eq!(records[1].message, summary);
}
