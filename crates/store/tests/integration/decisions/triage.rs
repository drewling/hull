use super::*;
use hull_core::{
    AwayIntervalId, AwayTriage, AwayTriageExpectation, AwayTriageRetry, MessageId, PresenceMode,
    SetPresenceInput,
};
use hull_store::{AwayTriageClaim, AwayTriageClaimMode, PendingMessage};

fn ready_question() -> (TempDir, Store, ProjectId, DecisionId) {
    let (directory, store, project, requester, task, _, _) = setup();
    let decision = make_ready(&store, project, requester, task);
    (directory, store, project, decision)
}

fn make_ready(store: &Store, project: ProjectId, requester: SeatId, task: TaskId) -> DecisionId {
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: requester,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let mut question = request(project, requester, task, TaskId::new());
    question.route = vec![DecisionRouteHop {
        holder: Actor::User,
        entered_at: Timestamp::now(),
        state: DecisionHopState::Current,
    }];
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
            done_condition: "Done".into(),
            owner: seat,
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
    }
}

fn claim(
    store: &Store,
    project: ProjectId,
    decision: DecisionId,
    mode: AwayTriageClaimMode,
) -> AwayTriageClaim {
    AwayTriageClaim {
        project: Some(project),
        decision,
        message: message(store),
        mode,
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
fn stopped_run_stays_manual_until_hull_repair_is_demonstrated() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: requester,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    let mut question = request(project, requester, task, item);
    question.origin.task = None;
    question.route = vec![DecisionRouteHop {
        holder: Actor::User,
        entered_at: Timestamp::now(),
        state: DecisionHopState::Current,
    }];
    let decision = question.id;
    store
        .stop_run_with_decision(hull_store::StopRunWithDecisionInput {
            run,
            attempt: hull_core::AttemptId::FIRST,
            owner,
            decision: question,
        })
        .unwrap();
    away(&store);
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    assert_eq!(snapshot.away_triage, None);
    assert!(store.next_away_triage().unwrap().is_none());
    assert!(store.pending_messages(None).unwrap().is_empty());
}

#[test]
fn automatic_claim_is_atomic_and_survives_reopen() {
    let (directory, store, project, decision) = ready_question();
    let current = snapshot(&store, project, decision);
    let automatic = AwayTriageClaimMode::Automatic {
        expected_revision: current.request.revision,
    };
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, automatic))
            .unwrap(),
        None
    );
    away(&store);
    assert_eq!(
        store.next_away_triage().unwrap().unwrap().request.id,
        decision
    );
    let input = claim(&store, project, decision, automatic);
    let id = input.message.id;
    assert_eq!(store.claim_away_triage(input).unwrap(), Some(id));
    assert!(store.next_away_triage().unwrap().is_none());
    assert_eq!(store.next_pending_away_triage().unwrap().unwrap().id, id);
    let wrong_scope = claim(&store, ProjectId::new(), decision, automatic);
    assert!(matches!(
        store.claim_away_triage(wrong_scope),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, automatic))
            .unwrap(),
        None
    );
    drop(store);
    let reopened = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    assert_eq!(
        reopened
            .pending_messages(None)
            .unwrap()
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![id]
    );
    let result = snapshot(&reopened, project, decision);
    assert!(
        matches!(result.away_triage, Some(AwayTriage::Claimed { message, .. }) if message == id)
    );
}

#[test]
fn admitted_attempt_is_not_requeued_or_inferred_from_changed_transcript() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let current = snapshot(&store, project, decision);
    let input = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Automatic {
            expected_revision: current.request.revision,
        },
    );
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
    let mode = |decision| AwayTriageClaimMode::Automatic {
        expected_revision: snapshot(&store, project, decision).request.revision,
    };
    let first_claim = claim(&store, project, first, mode(first));
    let first_pending = first_claim.message.clone();
    store.claim_away_triage(first_claim).unwrap().unwrap();
    let run = admit_hull(&store, &first_pending).unwrap();
    let next = store.next_away_triage().unwrap().unwrap().request.id;
    assert!(next == second || next == third);
    let next_claim = claim(&store, project, next, mode(next));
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
    let input = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Automatic {
            expected_revision: current.request.revision,
        },
    );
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
    let mode = AwayTriageClaimMode::Automatic {
        expected_revision: current.request.revision,
    };
    let input = claim(&store, project, decision, mode);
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
    let first_mode = AwayTriageClaimMode::Automatic {
        expected_revision: first_snapshot.request.revision,
    };
    let first_claim = claim(&store, project, first, first_mode);
    let first_id = first_claim.message.id;
    store.claim_away_triage(first_claim).unwrap().unwrap();
    assert!(store.next_away_triage().unwrap().is_none());
    let second_snapshot = snapshot(&store, project, second);
    let second_mode = AwayTriageClaimMode::Automatic {
        expected_revision: second_snapshot.request.revision,
    };
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, second, second_mode))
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
        .claim_away_triage(claim(&store, project, second, second_mode))
        .unwrap()
        .unwrap();
    assert!(store.next_away_triage().unwrap().is_none());
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, first, first_mode))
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
    let mode = AwayTriageClaimMode::Automatic {
        expected_revision: snapshot.request.revision,
    };
    assert!(
        store
            .claim_away_triage(claim(&store, project, decision, mode))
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
    let mode = AwayTriageClaimMode::Automatic {
        expected_revision: snapshot.request.revision,
    };
    let input = claim(&store, project, decision, mode);
    let triage_id = input.message.id;
    store.claim_away_triage(input).unwrap().unwrap();
    let other = message(&store);
    store.insert_pending_message(&other, None, None).unwrap();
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
fn retry_preserves_a_pending_row_that_no_longer_matches_its_claim() {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let snapshot = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap()
        .snapshot;
    let mode = AwayTriageClaimMode::Automatic {
        expected_revision: snapshot.request.revision,
    };
    let input = claim(&store, project, decision, mode);
    let old_id = input.message.id;
    store.claim_away_triage(input).unwrap().unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE pending_messages SET text=?1 WHERE id=?2",
            rusqlite::params!["changed row", old_id.to_string()],
        )
        .unwrap();
    drop(connection);
    assert!(store.next_pending_away_triage().unwrap().is_none());
    let retry = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: snapshot.request.revision,
        expected: AwayTriageExpectation::Claimed { message: old_id },
    };
    let next = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry,
        },
    );
    let next_id = next.message.id;
    store.claim_away_triage(next).unwrap().unwrap();
    let pending = store.pending_messages(None).unwrap();
    assert!(
        pending
            .iter()
            .any(|message| message.id == old_id && message.text == "changed row")
    );
    assert!(pending.iter().any(|message| message.id == next_id));
}

fn superseded_ambiguous_pending() -> (
    TempDir,
    Store,
    ProjectId,
    DecisionId,
    PendingMessage,
    MessageId,
) {
    let (directory, store, project, decision) = ready_question();
    away(&store);
    let revision = snapshot(&store, project, decision).request.revision;
    let input = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Automatic {
            expected_revision: revision,
        },
    );
    let original = input.message.clone();
    store.claim_away_triage(input).unwrap().unwrap();
    let run = admit_hull(&store, &original).unwrap();
    store
        .finish_run(
            run,
            hull_core::RunState::Completed,
            store.hull_seat_id(),
            None,
        )
        .unwrap();
    let ambiguous = PendingMessage {
        text: "reused id, different message".into(),
        ..original
    };
    store
        .insert_pending_message(&ambiguous, None, None)
        .unwrap();
    let retry = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: AwayTriageExpectation::Claimed {
            message: ambiguous.id,
        },
    };
    let next = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry,
        },
    );
    let next_id = next.message.id;
    store.claim_away_triage(next).unwrap().unwrap();
    (directory, store, project, decision, ambiguous, next_id)
}

#[test]
fn retry_does_not_make_superseded_ambiguous_pending_admissible() {
    let (directory, store, project, decision, ambiguous, next_id) = superseded_ambiguous_pending();
    drop(store);
    let reopened = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    assert!(matches!(
        admit_hull(&reopened, &ambiguous),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    assert!(
        reopened
            .pending_messages(None)
            .unwrap()
            .iter()
            .any(|item| item == &ambiguous)
    );
    assert_eq!(
        snapshot(&reopened, project, decision).ambiguous_triage_messages,
        vec![ambiguous.id]
    );
    assert_eq!(
        reopened.next_pending_away_triage().unwrap().unwrap().id,
        next_id
    );
    let unrelated = message(&reopened);
    reopened
        .insert_pending_message(&unrelated, None, None)
        .unwrap();
    let unrelated_run = admit_hull(&reopened, &unrelated).unwrap();
    reopened
        .finish_run(
            unrelated_run,
            hull_core::RunState::Completed,
            reopened.hull_seat_id(),
            None,
        )
        .unwrap();
}

#[test]
fn repeated_retry_retains_ambiguous_id_but_not_cleanly_removed_pending() {
    let (_directory, store, project, decision, ambiguous, next_id) = superseded_ambiguous_pending();
    let revision = snapshot(&store, project, decision).request.revision;
    let again = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: AwayTriageExpectation::Claimed { message: next_id },
    };
    let newest = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry: again,
        },
    );
    let newest_id = newest.message.id;
    store.claim_away_triage(newest).unwrap().unwrap();
    assert!(matches!(
        admit_hull(&store, &ambiguous),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    assert_eq!(
        snapshot(&store, project, decision).ambiguous_triage_messages,
        vec![ambiguous.id]
    );
    assert_eq!(
        store.next_pending_away_triage().unwrap().unwrap().id,
        newest_id
    );
    assert!(
        !store
            .pending_messages(None)
            .unwrap()
            .iter()
            .any(|row| row.id == next_id)
    );
}

fn admit_project_pending(
    store: &Store,
    pending: &PendingMessage,
) -> Result<hull_core::RunId, StoreError> {
    let (project, task) = pending.work.unwrap();
    let (sender, label) = store
        .message_sender_label(Some(project), pending.from_seat)
        .unwrap();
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
            target: hull_core::RunTarget::Project { project, task },
            seat: pending.seat,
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

fn project_pending(store: &Store, project: ProjectId, id: MessageId) -> PendingMessage {
    let seat = SeatId::new();
    let task = TaskId::new();
    store
        .create_seat(project, seat, "Worker", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::of_project(project),
            title: "Work".into(),
            outcome: "Outcome".into(),
            done_condition: "Done".into(),
            owner: seat,
        })
        .unwrap();
    PendingMessage {
        id,
        seat,
        work: Some((project, task)),
        from_seat: seat,
        text: "changed scope".into(),
        display_text: None,
        created_at: Timestamp::now(),
    }
}

#[test]
fn retry_preserves_changed_scope_pending_and_blocks_project_admission() {
    let (_directory, store, project, decision, original, next_id) = superseded_ambiguous_pending();
    let next = store
        .pending_messages(None)
        .unwrap()
        .into_iter()
        .find(|row| row.id == next_id)
        .unwrap();
    let run = admit_hull(&store, &next).unwrap();
    store
        .finish_run(
            run,
            hull_core::RunState::Completed,
            store.hull_seat_id(),
            None,
        )
        .unwrap();
    let changed = project_pending(&store, project, next_id);
    store.insert_pending_message(&changed, None, None).unwrap();
    let revision = snapshot(&store, project, decision).request.revision;
    let retry = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: AwayTriageExpectation::Claimed { message: next_id },
    };
    store
        .claim_away_triage(claim(
            &store,
            project,
            decision,
            AwayTriageClaimMode::Retry {
                actor: Actor::User,
                retry,
            },
        ))
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot(&store, project, decision).ambiguous_triage_messages,
        vec![original.id, next_id]
    );
    assert!(matches!(
        admit_project_pending(&store, &changed),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    assert!(
        store
            .pending_messages(Some(project))
            .unwrap()
            .contains(&changed)
    );
    let unrelated = PendingMessage {
        id: MessageId::new(),
        ..changed
    };
    store
        .insert_pending_message(&unrelated, None, None)
        .unwrap();
    assert!(admit_project_pending(&store, &unrelated).is_ok());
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
    let mode = AwayTriageClaimMode::Automatic {
        expected_revision: snapshot.request.revision,
    };
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, mode))
            .unwrap(),
        None
    );
    assert!(store.pending_messages(None).unwrap().is_empty());
}

fn unattributed_question() -> (TempDir, Store, ProjectId, DecisionId, PendingMessage) {
    let (directory, store, project, decision, _) = two_decisions_with_first_routed();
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
    store
        .insert_pending_message(&old_batch, None, None)
        .unwrap();
    away(&store);
    (directory, store, project, decision, old_batch)
}

#[test]
fn unattributed_question_is_not_automatic_and_explicit_retry_is_exact() {
    let (_directory, store, project, decision, old_batch) = unattributed_question();
    let snapshot = snapshot(&store, project, decision);
    assert_eq!(snapshot.away_triage, None);
    let automatic = AwayTriageClaimMode::Automatic {
        expected_revision: snapshot.request.revision,
    };
    assert_eq!(
        store
            .claim_away_triage(claim(&store, project, decision, automatic))
            .unwrap(),
        None
    );
    let retry = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: snapshot.request.revision,
        expected: AwayTriageExpectation::Unattributed,
    };
    let input = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry,
        },
    );
    let id = input.message.id;
    assert_eq!(store.claim_away_triage(input.clone()).unwrap(), Some(id));
    let mut altered = input.clone();
    altered.message.text = "Different request".into();
    assert!(matches!(
        store.claim_away_triage(altered),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::PayloadConflict
        ))
    ));
    assert_eq!(store.claim_away_triage(input).unwrap(), Some(id));
    let conflicting = AwayTriageRetry {
        expected: AwayTriageExpectation::Claimed {
            message: MessageId::new(),
        },
        ..retry
    };
    assert!(matches!(
        store.claim_away_triage(claim(
            &store,
            project,
            decision,
            AwayTriageClaimMode::Retry {
                actor: Actor::User,
                retry: conflicting
            }
        )),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::PayloadConflict
        ))
    ));
    let pending = store.pending_messages(None).unwrap();
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().any(|message| message.id == old_batch.id));
    assert!(pending.iter().any(|message| message.id == id));
}

#[test]
fn explicit_retry_supersedes_only_its_known_unadmitted_attempt() {
    let (_directory, store, project, decision, old_batch) = unattributed_question();
    let current = snapshot(&store, project, decision);
    let first = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: current.request.revision,
        expected: AwayTriageExpectation::Unattributed,
    };
    let input = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry: first,
        },
    );
    let id = input.message.id;
    store.claim_away_triage(input).unwrap().unwrap();
    let second = AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: current.request.revision,
        expected: AwayTriageExpectation::Claimed { message: id },
    };
    let next = claim(
        &store,
        project,
        decision,
        AwayTriageClaimMode::Retry {
            actor: Actor::User,
            retry: second,
        },
    );
    let next_id = next.message.id;
    assert_eq!(store.claim_away_triage(next).unwrap(), Some(next_id));
    let pending = store.pending_messages(None).unwrap();
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().any(|message| message.id == old_batch.id));
    assert!(pending.iter().any(|message| message.id == next_id));
    assert!(!pending.iter().any(|message| message.id == id));
}
