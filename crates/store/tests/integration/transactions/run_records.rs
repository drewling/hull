use super::*;

#[test]
fn transcript_messages_survive_reopen_in_order() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, context) = create_run(&store, project, owner);
    let run = context.run;
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: context.sources[0].clone(),
        credential_ref: None,
    };
    store.begin_run(context).unwrap();
    let attempt = hull_core::AttemptId::new();
    store.start_attempt(run, attempt, route, None).unwrap();
    let first = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "durable assistant output".to_owned(),
        }],
    );
    store
        .append_transcript(run, attempt, first.clone())
        .unwrap();
    store
        .transition_attempt(
            CommandId::new(),
            run,
            attempt,
            hull_core::AttemptState::Completed,
            owner,
        )
        .unwrap();
    store
        .transition_run(CommandId::new(), run, hull_core::RunState::Completed, owner)
        .unwrap();
    let summary = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "summary of completed output".to_owned(),
        }],
    )
    .with_covered_up_to(first.id());
    store
        .append_transcript(run, attempt, summary.clone())
        .unwrap();
    drop(store);

    let reopened = Store::open(database).unwrap();
    let records = reopened.transcripts_for_run(run).unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].sequence, 0);
    assert_eq!(records[0].message, first);
    assert_eq!(records[1].sequence, 1);
    assert_eq!(records[1].message, summary);
}
