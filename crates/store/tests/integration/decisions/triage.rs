use super::*;
use hull_core::{
    AwayIntervalId, AwayTriage, DecisionRevision, MessageId, PresenceMode, SetPresenceInput,
};
use hull_store::{AwayTriageClaim, PendingMessage};

fn ready_question() -> (TempDir, Store, ProjectId, DecisionId) {
    let (directory, store, project, requester, task, _, _) = setup();
    let decision = make_ready(&store, project, requester, task);
    (directory, store, project, decision)
}

fn make_ready(store: &Store, project: ProjectId, requester: SeatId, task: TaskId) -> DecisionId {
    let run = hull_core::RunId::new();
    crate::begin_run(
        store,
        run,
        hull_core::RunTarget::Project { project, task },
        requester,
    );
    let question = request(project, requester, task, TaskId::new());
    let decision = question.id;
    let call = hull_core::ToolCallId::from_uuid(decision.as_uuid());
    let assistant = MessageId::new();
    let proposal =
        hull_core::ToolCall::new(call, "project.ask_user", serde_json::json!({})).unwrap();
    let message = hull_core::Message::new(
        assistant,
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::ToolCall(proposal)],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    let source = hull_core::DecisionSource::ToolCall {
        run,
        attempt: hull_core::AttemptId::FIRST,
        assistant_message: assistant,
        call,
    };
    store
        .create_decision_for_run(hull_store::CreateDecisionForRunInput {
            source,
            actor: Actor::Seat(requester),
            owner: requester,
            request: question,
            about_seat: None,
        })
        .unwrap();
    let result =
        hull_core::ToolResult::new(call, hull_core::ToolOutcome::Success { content: vec![] });
    let message = hull_core::Message::new(
        MessageId::new(),
        hull_core::Role::Tool,
        vec![hull_core::ContentBlock::ToolResult(result)],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    assert!(
        store
            .complete_away_triage_hook(Some(project), decision, source)
            .unwrap()
    );
    decision
}

fn another_ready(store: &Store, project: ProjectId) -> DecisionId {
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_seat(project, seat, "Second", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Work".into(),
            outcome: "Outcome".into(),
            done_condition: Some("Done".into()),
            owner: seat,
            input: crate::work_input(),
        })
        .unwrap();
    make_ready(store, project, seat, task)
}

fn snapshot(
    store: &Store,
    project: ProjectId,
    decision: DecisionId,
) -> hull_core::DecisionSnapshot {
    store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot
}

fn away(store: &Store) {
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: store.away_policy().unwrap().revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .unwrap();
}

fn message(store: &Store) -> PendingMessage {
    let hull = store.hull_seat_id();
    PendingMessage {
        id: MessageId::new(),
        seat: hull,
        work: None,
        from_seat: hull,
        text: "Review this question".into(),
        display_text: None,
        created_at: Timestamp::now(),
        user_message: None,
    }
}

fn claim(
    store: &Store,
    project: ProjectId,
    decision: DecisionId,
    expected_revision: DecisionRevision,
) -> AwayTriageClaim {
    AwayTriageClaim {
        project: Some(project),
        decision,
        message: message(store),
        expected_revision,
    }
}

fn admit_hull(store: &Store, pending: &PendingMessage) -> Result<hull_core::RunId, StoreError> {
    let (sender, label) = store.message_sender_label(None, pending.from_seat).unwrap();
    let initial = hull_core::Message::new(
        pending.id,
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: format!("Message from {sender}:\n\n{}", pending.text),
        }],
    )
    .with_sender_label(label);
    let run = hull_core::RunId::new();
    store.admit_generate(
        &hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat: store.hull_seat_id(),
            route_id: "route".into(),
            model: "model".into(),
        },
        hull_store::GenerateAdmissionOptions {
            initial_user_turn: Some(&initial),
            pending_message: Some(pending),
            ..Default::default()
        },
    )?;
    Ok(run)
}

#[test]
fn empty_ambiguous_triage_ids_remain_readable_after_reopen() {
    let (directory, store, project, decision) = ready_question();
    drop(store);
    let database = directory.path().join("decision.sqlite3");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE decisions SET ambiguous_triage_json='[]' WHERE decision_id=?1",
            [decision.to_string()],
        )
        .unwrap();
    drop(connection);
    let reopened = Store::open(database).unwrap();
    assert!(
        snapshot(&reopened, project, decision)
            .ambiguous_triage_messages
            .is_empty()
    );
}

#[test]
fn admitted_attempt_is_not_requeued_or_inferred_from_changed_transcript() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let current = snapshot(&store, project, decision);
    let input = claim(&store, project, decision, current.request.revision);
    let pending = input.message.clone();
    assert_eq!(store.claim_away_triage(input).unwrap(), Some(pending.id));
    let run = admit_hull(&store, &pending).unwrap();
    assert!(store.next_pending_away_triage().unwrap().is_none());
    assert_eq!(
        store.transcripts_for_run(run).unwrap()[0].message.id(),
        pending.id
    );
    store
        .finish_run(
            run,
            hull_core::RunState::Interrupted,
            store.hull_seat_id(),
            None,
        )
        .unwrap();
    assert!(store.next_pending_away_triage().unwrap().is_none());
    let altered = hull_core::Message::new(
        pending.id,
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Different content".into(),
        }],
    );
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE transcripts SET message_json=?1 WHERE run_id=?2 AND sequence=1",
            rusqlite::params![serde_json::to_string(&altered).unwrap(), run.to_string()],
        )
        .unwrap();
    assert!(store.next_pending_away_triage().unwrap().is_none());
    assert!(
        matches!(snapshot(&store, project, decision).away_triage, Some(AwayTriage::Claimed { message, .. }) if message == pending.id)
    );
}

#[test]
fn one_other_question_can_wait_behind_an_admitted_triage_turn() {
    let (_directory, store, project, first) = ready_question();
    let second = another_ready(&store, project);
    let third = another_ready(&store, project);
    away(&store);
    let revision = |decision| snapshot(&store, project, decision).request.revision;
    let first_claim = claim(&store, project, first, revision(first));
    let first_pending = first_claim.message.clone();
    store.claim_away_triage(first_claim).unwrap().unwrap();
    let run = admit_hull(&store, &first_pending).unwrap();
    let next = store.next_away_triage().unwrap().unwrap().request.id;
    assert!(next == second || next == third);
    let next_claim = claim(&store, project, next, revision(next));
    let next_pending = next_claim.message.clone();
    store.claim_away_triage(next_claim).unwrap().unwrap();
    assert_eq!(
        store.next_pending_away_triage().unwrap().unwrap().id,
        next_pending.id
    );
    assert!(store.next_away_triage().unwrap().is_none());
    store
        .finish_run(
            run,
            hull_core::RunState::Completed,
            store.hull_seat_id(),
            None,
        )
        .unwrap();
    let next_run = admit_hull(&store, &next_pending).unwrap();
    assert_ne!(next_run, run);
    assert_eq!(
        store.next_away_triage().unwrap().unwrap().request.id,
        if next == second { third } else { second }
    );
}

#[test]
fn transcript_id_collision_is_not_recovered_as_pending_triage() {
    let (_directory, store, project, decision) = ready_question();
    away(&store);
    let current = snapshot(&store, project, decision);
    let input = claim(&store, project, decision, current.request.revision);
    let pending = input.message.clone();
    store.claim_away_triage(input).unwrap().unwrap();
    let unrelated = hull_core::Message::new(
        pending.id,
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: "Unrelated turn".into(),
        }],
    );
    store
        .admit_generate(
            &hull_store::NewRun {
                id: hull_core::RunId::new(),
                target: hull_core::RunTarget::Host,
                seat: store.hull_seat_id(),
                route_id: "route".into(),
                model: "model".into(),
            },
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: Some(&unrelated),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.next_pending_away_triage().unwrap().is_none());
    assert!(
        store
            .pending_messages(None)
            .unwrap()
            .iter()
            .any(|row| row.id == pending.id)
    );
    assert!(
        matches!(snapshot(&store, project, decision).away_triage, Some(AwayTriage::Claimed { message, .. }) if message == pending.id)
    );
}

#[test]
fn restart_preserves_interrupted_attempt_without_automatic_replay() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let current = snapshot(&store, project, decision);
    let revision = current.request.revision;
    let input = claim(&store, project, decision, revision);
    let pending = input.message.clone();
    store.claim_away_triage(input).unwrap().unwrap();
    let run = admit_hull(&store, &pending).unwrap();
    drop(store);
    let reopened = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    assert_eq!(
        reopened.run_record(None, run).unwrap().unwrap().state,
        hull_core::RunState::Interrupted
    );
    assert!(
        matches!(snapshot(&reopened, project, decision).away_triage, Some(AwayTriage::Claimed { message, .. }) if message == pending.id)
    );
    assert!(reopened.next_pending_away_triage().unwrap().is_none());
    assert!(reopened.next_away_triage().unwrap().is_none());
    assert!(reopened.pending_messages(None).unwrap().is_empty());
}

#[test]
fn unknown_attempt_is_not_retried_and_does_not_freeze_another_question() {
    let (directory, store, project, first) = ready_question();
    let second = another_ready(&store, project);
    away(&store);
    let first_snapshot = snapshot(&store, project, first);
    let first_revision = first_snapshot.request.revision;
    let first_claim = claim(&store, project, first, first_revision);
    let first_id = first_claim.message.id;
    store.claim_away_triage(first_claim).unwrap().unwrap();
    assert!(store.next_away_triage().unwrap().is_none());
    let second_snapshot = snapshot(&store, project, second);
    let second_revision = second_snapshot.request.revision;
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, second, second_revision))
            .unwrap(),
        None
    );
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE pending_messages SET text=?1 WHERE id=?2",
            rusqlite::params!["unrecognized content", first_id.to_string()],
        )
        .unwrap();
    drop(connection);
    assert!(store.next_pending_away_triage().unwrap().is_none());
    assert_eq!(
        store.next_away_triage().unwrap().unwrap().request.id,
        second
    );
    store
        .claim_away_triage(claim(&store, project, second, second_revision))
        .unwrap()
        .unwrap();
    assert!(store.next_away_triage().unwrap().is_none());
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, first, first_revision))
            .unwrap(),
        None
    );
}

#[test]
fn failed_message_insert_rolls_back_the_claim() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_triage BEFORE INSERT ON pending_messages BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").unwrap();
    drop(connection);
    let revision = snapshot.request.revision;
    assert!(
        store
            .claim_away_triage(claim(&store, project, decision, revision))
            .is_err()
    );
    assert!(store.pending_messages(None).unwrap().is_empty());
    assert_eq!(
        store
            .get_decision(
                hull_store::DecisionReadScope::new(&[project], false, Some(project)),
                decision
            )
            .unwrap()
            .snapshot,
        snapshot
    );
}

#[test]
fn user_answer_cancels_only_the_exact_unadmitted_triage_message() {
    let (_directory, store, project, decision) = ready_question();
    away(&store);
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    let revision = snapshot.request.revision;
    let input = claim(&store, project, decision, revision);
    let triage_id = input.message.id;
    store.claim_away_triage(input).unwrap().unwrap();
    let other = message(&store);
    store.insert_pending_message(&other, None).unwrap();
    let option = &snapshot.request.response_options[0];
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Keep it reversible".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(hull_core::WakeId::new()),
        })
        .unwrap();
    let pending = store.pending_messages(None).unwrap();
    assert!(pending.iter().any(|message| message.id == other.id));
    assert!(!pending.iter().any(|message| message.id == triage_id));
}

#[test]
fn a_row_an_earlier_retry_superseded_stays_undelivered() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let revision = snapshot(&store, project, decision).request.revision;
    let input = claim(&store, project, decision, revision);
    let old = input.message.clone();
    store.claim_away_triage(input).unwrap().unwrap();
    drop(store);
    // What a Hull with "Ask Hull again" saved when it could not remove the earlier row.
    let current = MessageId::new();
    let fingerprint = [0_u8; 32];
    let claimed = serde_json::json!({
        "state": "claimed", "message": current, "message_fingerprint": fingerprint,
        "retry": {"command": CommandId::new(), "expected_revision": revision,
            "expected": {"state": "claimed", "message": old.id}},
        "retry_payload_hash": fingerprint,
    });
    let database = directory.path().join("decision.sqlite3");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE decisions SET away_triage_json=?1,ambiguous_triage_json=?2 WHERE decision_id=?3",
            rusqlite::params![
                claimed.to_string(),
                serde_json::to_string(&[old.id]).unwrap(),
                decision.to_string()
            ],
        )
        .unwrap();
    drop(connection);
    let reopened = Store::open(database).unwrap();
    let saved = snapshot(&reopened, project, decision);
    assert!(
        matches!(saved.away_triage, Some(AwayTriage::Claimed { message, .. }) if message == current)
    );
    assert_eq!(saved.ambiguous_triage_messages, vec![old.id]);
    assert!(matches!(
        admit_hull(&reopened, &old),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    let unrelated = message(&reopened);
    reopened.insert_pending_message(&unrelated, None).unwrap();
    admit_hull(&reopened, &unrelated).unwrap();
}

#[test]
fn answered_question_cannot_be_queued_from_a_stale_away_scan() {
    let (_directory, store, project, decision) = ready_question();
    away(&store);
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    let option = &snapshot.request.response_options[0];
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option.id,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("Keep it reversible".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: Some(hull_core::WakeId::new()),
        })
        .unwrap();
    let revision = snapshot.request.revision;
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, revision))
            .unwrap(),
        None
    );
    assert!(store.pending_messages(None).unwrap().is_empty());
}

fn unattributed_question() -> (TempDir, Store, ProjectId, DecisionId, PendingMessage) {
    let (directory, store, project, decision, _) = two_open_decisions();
    drop(store);
    let database = directory.path().join("decision.sqlite3");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE decisions SET away_triage_json=NULL WHERE decision_id=?1",
            [decision.to_string()],
        )
        .unwrap();
    drop(connection);
    let store = Store::open(&database).unwrap();
    let mut old_batch = message(&store);
    old_batch.text = "An earlier unassociated batch".into();
    store.insert_pending_message(&old_batch, None).unwrap();
    away(&store);
    (directory, store, project, decision, old_batch)
}

#[test]
fn unattributed_question_is_not_automatic() {
    let (_directory, store, project, decision, old_batch) = unattributed_question();
    let snapshot = snapshot(&store, project, decision);
    assert_eq!(snapshot.away_triage, None);
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, snapshot.request.revision))
            .unwrap(),
        None
    );
    assert_eq!(store.pending_messages(None).unwrap(), vec![old_batch]);
}
