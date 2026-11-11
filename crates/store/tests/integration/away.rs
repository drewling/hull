use hull_core::{
    Actor, ArtifactRef, AttemptId, AwayBriefingInput, AwayIntervalId, AwayPolicy,
    AwayPolicyRevision, BlockedWorkContext, BriefingKind, CommandId, ContentHash, DecisionAnswer,
    DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue,
    PresenceMode, ProjectId, ProjectRelativePath, QueueItemId, RunId, RunState, Scope, SeatId,
    SetPresenceInput, TaskId, Timestamp,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, CreateWorkInput, Store,
    StoreError,
};
use tempfile::TempDir;

fn create_project(store: &Store, name: &str) -> ProjectId {
    let project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            project,
            name,
            std::path::Path::new("/project"),
        )
        .expect("public Store project creation succeeds");
    project
}

fn create_work(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> Result<(TaskId, QueueItemId), Box<dyn std::error::Error>> {
    let task = TaskId::new();
    let item = QueueItemId::new();
    store.create_work(CreateWorkInput {
        command_id: CommandId::new(),
        task,
        scope: Scope::new(project, None, None)?,
        title: "Work during owner absence".to_owned(),
        outcome: "Durable event appears in briefing".to_owned(),
        done_condition: "Completion and evidence are committed".to_owned(),
        first_obligation: item,
        owner,
        source_revision: None,
    })?;
    Ok((task, item))
}

fn create_decision(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
    task: TaskId,
    item: QueueItemId,
) -> Result<(DecisionId, DecisionOptionId), Box<dyn std::error::Error>> {
    let now = Timestamp::from_utc(chrono::Utc::now());
    let option = DecisionOption {
        id: DecisionOptionId::new(),
        response: DecisionResponseKind::Choose,
        label: "Proceed".to_owned(),
        constraints: Vec::new(),
    };
    let request = DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::of_project(project),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(item),
            requester: owner,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(owner),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Proceed with this work?".to_owned(),
        response_options: vec![option.clone()],
        evidence: vec![ArtifactRef {
            path: ProjectRelativePath::new("evidence/decision.txt")?,
            content_hash: ContentHash::sha256(b"decision evidence"),
            media_type: Some("text/plain".to_owned()),
        }],
        proposal: None,
        review_links: Vec::new(),
    };
    let decision = request.id;
    store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(owner),
        owner,
        request,
    })?;
    Ok((decision, option.id))
}

fn start_presence_interval(
    store: &Store,
    interval: AwayIntervalId,
) -> Result<(), Box<dyn std::error::Error>> {
    store.set_presence(SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::FIRST,
        mode: PresenceMode::Away,
        interval: Some(interval),
    })?;
    Ok(())
}

fn return_from_presence_interval(
    store: &Store,
    interval: AwayIntervalId,
) -> Result<(), Box<dyn std::error::Error>> {
    store.set_presence(SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::new(2)?,
        mode: PresenceMode::Present,
        interval: Some(interval),
    })?;
    Ok(())
}

fn answer_decision(
    store: &Store,
    decision: DecisionId,
    option: DecisionOptionId,
    revision: DecisionRevision,
) -> Result<(), Box<dyn std::error::Error>> {
    store.answer_decision(AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: revision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Proceed".to_owned()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    })?;
    Ok(())
}

#[test]
fn away_briefing_keeps_open_decision_that_is_routed_and_answered_during_interval()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let store = Store::open(directory.path().join("away-decision-events.sqlite3"))?;
    let project = create_project(&store, "Decision project");
    let owner = SeatId::new();
    create_seat(&store, project, owner);
    let (task, item) = create_work(&store, project, owner)?;
    let (decision, option) = create_decision(&store, project, owner, task, item)?;
    let interval = AwayIntervalId::new();
    start_presence_interval(&store, interval)?;

    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(owner),
        owner: Some(owner),
        user_override_reason: None,
    })?;
    answer_decision(&store, decision, option, DecisionRevision::new(2)?)?;
    return_from_presence_interval(&store, interval)?;

    let briefing = store.away_briefing(AwayBriefingInput {
        interval,
        actor: Actor::User,
        authorized_projects: vec![project],
    })?;
    assert!(briefing.items.iter().any(|item| {
        item.decision == Some(decision) && item.kind == hull_core::BriefingKind::DecisionAnswered
    }));
    assert!(!briefing.items.iter().any(|item| {
        item.decision == Some(decision) && item.kind == hull_core::BriefingKind::Waiting
    }));
    Ok(())
}

#[test]
fn historical_away_briefing_keeps_decision_open_after_later_answer()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new()?;
    let store = Store::open(directory.path().join("away-decision-history.sqlite3"))?;
    let project = create_project(&store, "Historical decision project");
    let owner = SeatId::new();
    create_seat(&store, project, owner);
    let (task, item) = create_work(&store, project, owner)?;
    let (decision, option) = create_decision(&store, project, owner, task, item)?;
    let interval = AwayIntervalId::new();
    start_presence_interval(&store, interval)?;
    return_from_presence_interval(&store, interval)?;

    let input = AwayBriefingInput {
        interval,
        actor: Actor::User,
        authorized_projects: vec![project],
    };
    let before_answer = store.away_briefing(input.clone())?;
    let waiting = before_answer
        .items
        .iter()
        .find(|item| {
            item.decision == Some(decision) && item.kind == hull_core::BriefingKind::Waiting
        })
        .expect("open decision is carried into the historical briefing");
    assert_eq!(waiting.evidence.len(), 1);
    store.advance_decision_route(AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(owner),
        owner: Some(owner),
        user_override_reason: None,
    })?;
    answer_decision(&store, decision, option, DecisionRevision::new(2)?)?;
    let after_answer = store.away_briefing(input)?;
    assert_eq!(after_answer.items, before_answer.items);
    Ok(())
}

fn create_seat(store: &Store, project: ProjectId, seat: SeatId) {
    store
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Away-period worker",
            "worker",
        )
        .expect("public Store seat creation succeeds");
}

fn start_run(
    store: &Store,
    project: ProjectId,
    owner: SeatId,
) -> (TaskId, QueueItemId, RunId, AttemptId, SeatId) {
    create_seat(store, project, owner);
    let (task, source_item) = create_work(store, project, owner).unwrap();
    let run = RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();
    let attempt = AttemptId::FIRST;
    (task, source_item, run, attempt, owner)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One public Store scenario checks presence revisioning, interval continuity, and durability across reopen."
)]
fn public_store_presence_is_revisioned_and_durable() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("away.sqlite3");
    let store = Store::open(&database).unwrap();
    let initial = store.away_policy().unwrap();
    assert_eq!(initial, AwayPolicy::default());
    let interval = AwayIntervalId::new();
    let start = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::FIRST,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };

    store.set_presence(start).unwrap();
    assert_eq!(store.away_policy().unwrap().revision.get(), 2);
    assert_eq!(store.away_policy().unwrap().active_interval, Some(interval));

    store
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .unwrap();
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: AwayPolicyRevision::new(2).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::PresenceNotAuthorized)
    ));
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::FIRST,
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::RevisionConflict)
    ));

    let close = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::User,
        expected_revision: AwayPolicyRevision::new(2).unwrap(),
        mode: PresenceMode::Present,
        interval: Some(interval),
    };
    store.set_presence(close).unwrap();
    assert_eq!(store.away_policy().unwrap().mode, PresenceMode::Present);
    assert_eq!(store.away_policy().unwrap().revision.get(), 3);
    let returned_interval = store.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(returned_interval.id, interval);
    let start_cursor = returned_interval.start_cursor;
    let end_cursor = returned_interval.ended.unwrap().end_cursor;
    assert!(start_cursor < end_cursor);
    assert!(matches!(
        store.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Present,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.away_policy().unwrap().mode, PresenceMode::Present);
    let saved = reopened.latest_returned_away_interval().unwrap().unwrap();
    assert_eq!(saved.start_cursor, start_cursor);
    assert_eq!(saved.ended.unwrap().end_cursor, end_cursor);
    assert!(matches!(
        reopened.set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(3).unwrap(),
            mode: PresenceMode::Away,
            interval: Some(interval),
        }),
        Err(StoreError::AwayPolicyConflict)
    ));
    Ok(())
}

#[test]
fn returned_briefing_keeps_the_blocker_captured_at_interval_start() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("away-blocker.sqlite3");
    let store = Store::open(&path).unwrap();
    let project = create_project(&store, "Blocked project");
    let owner = SeatId::new();
    create_seat(&store, project, owner);
    let (task, item) = create_work(&store, project, owner).unwrap();
    let other_project = create_project(&store, "Other project");
    let other_owner = SeatId::new();
    create_seat(&store, other_project, other_owner);
    let (other_task, other_item) = create_work(&store, other_project, other_owner).unwrap();
    store
        .set_obligation_blocked(
            CommandId::new(),
            other_task,
            other_item,
            1,
            other_owner,
            Some("private waiting".into()),
        )
        .unwrap();
    let blocked = store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            owner,
            Some("waiting".into()),
        )
        .unwrap()
        .last_cursor
        .unwrap();
    let interval = AwayIntervalId::new();
    for (expected_revision, mode) in [(1, PresenceMode::Away), (2, PresenceMode::Present)] {
        store
            .set_presence(SetPresenceInput {
                command_id: CommandId::new(),
                actor: Actor::User,
                expected_revision: AwayPolicyRevision::new(expected_revision).unwrap(),
                mode,
                interval: Some(interval),
            })
            .unwrap();
    }
    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, owner, None)
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let briefing = reopened
        .away_briefing(AwayBriefingInput {
            interval,
            actor: Actor::User,
            authorized_projects: vec![project],
        })
        .unwrap();
    assert!(
        briefing
            .items
            .iter()
            .any(|entry| entry.kind == BriefingKind::Waiting
                && entry.task == Some(task)
                && entry.cursor == blocked)
    );
    assert!(briefing.items.iter().all(|entry| entry.project == project));
    assert!(
        briefing
            .items
            .iter()
            .all(|entry| entry.task != Some(other_task))
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One durable workflow test protects the atomic outcome, terminalization, and acceptance linkage across reopen."
)]
fn declared_work_outcome_closes_final_assignment_and_survives_acceptance_reopen()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("work-outcome.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = create_project(&store, "Outcome project");
    let owner = SeatId::new();
    let (task, item, run, attempt, owner) = start_run(&store, project, owner);
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new("evidence/result.txt").unwrap(),
        content_hash: ContentHash::sha256(b"recorded result"),
        media_type: Some("text/plain".to_owned()),
    };
    store
        .attach_work_evidence(CommandId::new(), task, item, 1, owner, artifact.clone())
        .unwrap();

    let declaration = CommandId::new();
    store
        .declare_work_completed(
            declaration,
            task,
            item,
            run,
            attempt,
            2,
            owner,
            "Implemented and verified the result".to_owned(),
            vec![artifact.clone()],
        )
        .unwrap();

    let declared = store.work_snapshot(project, task, 10).unwrap();
    let outcome = declared.completion.as_ref().unwrap();
    assert_eq!(outcome.revision, 3);
    assert_eq!(outcome.result, "Implemented and verified the result");
    assert_eq!(outcome.actor, Actor::Seat(owner));
    assert_eq!(outcome.source_item, item);
    assert_eq!(outcome.evidence, vec![artifact.clone()]);
    assert!(outcome.current);
    assert!(!outcome.accepted);
    assert_eq!(
        declared.obligations[0].state,
        hull_store::QueueItemState::Completed
    );

    store
        .finish_run(CommandId::new(), run, RunState::Completed, owner, None)
        .unwrap();

    store
        .accept_work(CommandId::new(), task, Actor::User, 3, vec![artifact])
        .unwrap();
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let accepted = reopened.work_snapshot(project, task, 10).unwrap();
    let outcome = accepted.completion.as_ref().unwrap();
    assert_eq!(
        accepted.acceptance.as_ref().unwrap().outcome_revision,
        Some(3)
    );
    assert!(outcome.current);
    assert!(outcome.accepted);
    Ok(())
}

mod work_outcome_cancellation;
