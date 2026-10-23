use hull_core::{
    Actor, BlockedWorkContext, BlockedWorkItem, CommandId, DecisionAnswer, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRevision,
    DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Generation, OwnerFence,
    ProjectId, QueueItemId, Scope, SeatId, TaskId, Timestamp, WakeId,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CreateDecisionInput,
    CreateWorkInput, DecisionInboxAfter, DecisionInboxFilter, DecisionNotificationEligibility,
    DecisionNotificationKind, Store, StoreError,
};
use tempfile::TempDir;

fn assert_answered_snapshot_serialization(events: &[hull_core::EventEnvelope]) {
    let snapshot = events.iter().find_map(|event| {
        if let hull_core::DomainEvent::DecisionAnswered { snapshot, .. } = &event.event {
            Some(snapshot)
        } else {
            None
        }
    });
    let snapshot = snapshot.unwrap();
    assert_eq!(
        serde_json::to_value(snapshot).unwrap(),
        serde_json::to_value(snapshot.as_ref()).unwrap()
    );
}

fn assert_answered_history_and_outbox(store: &Store, project: ProjectId, decision: DecisionId) {
    let record = store
        .get_decision(Actor::User, &[project], project, decision)
        .unwrap();
    assert_eq!(record.snapshot.request.state, DecisionState::Answered);
    let history = store
        .decision_history_page(Actor::User, &[project], project, decision, None, 20)
        .unwrap();
    assert_eq!(history.events.len(), 3);
    assert_answered_snapshot_serialization(&history.events);
    let outbox = store
        .decision_outbox_page(Actor::User, &[project], None, 20)
        .unwrap();
    assert_eq!(outbox.notifications.len(), 3);
    let answered_notification = outbox
        .notifications
        .iter()
        .find(|notification| notification.kind == DecisionNotificationKind::Answered)
        .unwrap();
    assert_eq!(
        answered_notification.eligibility,
        DecisionNotificationEligibility::Current
    );
    assert!(outbox.notifications.iter().any(|notification| {
        notification.kind == DecisionNotificationKind::Routed
            && notification.eligibility == DecisionNotificationEligibility::Superseded
    }));
}

fn setup() -> (
    TempDir,
    Store,
    ProjectId,
    SeatId,
    TaskId,
    QueueItemId,
    OwnerFence,
) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    let item = QueueItemId::new();
    store
        .create_project(CommandId::new(), project, "Decision acceptance")
        .unwrap();
    store
        .create_seat(CommandId::new(), project, requester, "Requester", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Work".to_owned(),
            outcome: "Outcome".to_owned(),
            done_condition: "Done".to_owned(),
            first_obligation: item,
            owner: requester,
            source_revision: None,
        })
        .unwrap();
    let fence = store
        .acquire_owner(
            requester,
            "decision-test",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    (directory, store, project, requester, task, item, fence)
}

fn request(
    project: ProjectId,
    requester: SeatId,
    task: TaskId,
    item: QueueItemId,
    generation: Generation,
) -> DecisionRequest {
    let now = Timestamp::from_utc(chrono::Utc::now());
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: Scope::new(project, None, None).unwrap(),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            obligation: Some(item),
            requester,
            requester_generation: generation,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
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
        blocked: hull_core::BlockedWorkContext {
            count: 0,
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option should we use?".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Keep the current route".to_owned(),
            constraints: Vec::new(),
            action: None,
        }],
        evidence: Vec::new(),
        proposal: None,
    }
}

#[test]
fn decision_create_route_answer_and_history_survive_reopen() {
    let (directory, store, project, requester, task, item, fence) = setup();
    let path = directory.path().join("decision.sqlite3");
    let request = request(project, requester, task, item, fence.generation);
    let decision = request.id;
    let option = request.response_options[0].id;
    let create = CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(requester),
        fence,
        request,
    };
    let created = store.create_decision(create.clone()).unwrap();
    assert_eq!(store.create_decision(create.clone()).unwrap(), created);
    let mut changed_create = create.clone();
    changed_create.request.question.push('!');
    assert!(matches!(
        store.create_decision(changed_create),
        Err(StoreError::CommandPayloadConflict)
    ));

    let route = AdvanceDecisionRouteInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::FIRST,
        actor: Actor::Seat(requester),
        fence: Some(fence),
        user_override_reason: None,
    };
    let routed = store.advance_decision_route(route.clone()).unwrap();
    assert_eq!(store.advance_decision_route(route.clone()).unwrap(), routed);
    let mut changed_route = route.clone();
    changed_route.user_override_reason = Some("different payload".to_owned());
    assert!(matches!(
        store.advance_decision_route(changed_route),
        Err(StoreError::CommandPayloadConflict)
    ));
    let waiting = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(waiting.decisions.len(), 1);
    assert_eq!(waiting.decisions[0].request.id, decision);
    assert_eq!(
        waiting.decisions[0].request.current_holder(),
        Some(Actor::User)
    );

    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("keep".to_owned()),
            },
            proposal: None,
            note: None,
        },
        fence: None,
        continuation_wake: None,
    };
    let answered = store.answer_decision(answer.clone()).unwrap();
    assert_eq!(store.answer_decision(answer.clone()).unwrap(), answered);
    let mut changed_answer = answer.clone();
    changed_answer.answer.note = Some("different payload".to_owned());
    assert!(matches!(
        store.answer_decision(changed_answer),
        Err(StoreError::CommandPayloadConflict)
    ));
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.create_decision(create).unwrap(), created);
    assert_eq!(reopened.advance_decision_route(route).unwrap(), routed);
    assert_eq!(reopened.answer_decision(answer).unwrap(), answered);
    assert_answered_history_and_outbox(&reopened, project, decision);
}

#[test]
fn decision_creation_rejects_injected_terminal_state_without_writing() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    let mut request = request(project, requester, task, item, fence.generation);
    request.state = DecisionState::Answered;
    request.current_hop = None;
    request.route[0].state = DecisionHopState::Answered;
    request.route[1].state = DecisionHopState::Answered;
    let before = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    let result = store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(requester),
        fence,
        request,
    });
    assert!(matches!(result, Err(StoreError::InvalidDecisionState)));
    let after = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(after.events.len(), before.events.len());
}

#[test]
fn decision_creation_can_start_with_a_lead_as_current_holder() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    let mut request = request(project, requester, task, item, fence.generation);
    request.route[0].holder = Actor::User;
    request.route[1].holder = Actor::Seat(requester);

    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request: request.clone(),
        })
        .unwrap();

    let record = store
        .get_decision(Actor::User, &[project], project, request.id)
        .unwrap();
    assert_eq!(record.snapshot.request.current_holder(), Some(Actor::User));
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert_eq!(inbox.decisions[0].request.id, request.id);
}

#[test]
fn duplicate_decision_id_cannot_reset_an_answered_decision() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    let request = request(project, requester, task, item, fence.generation);
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request: request.clone(),
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            fence: Some(fence),
            user_override_reason: None,
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".to_owned()),
                },
                proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake: None,
        })
        .unwrap();

    let before = store
        .get_decision(Actor::User, &[project], project, decision)
        .unwrap();
    let history_before = store
        .decision_history_page(Actor::User, &[project], project, decision, None, 20)
        .unwrap();
    let duplicate = store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(requester),
        fence,
        request,
    });

    assert!(matches!(duplicate, Err(StoreError::DecisionAlreadyExists)));
    assert_eq!(
        store
            .get_decision(Actor::User, &[project], project, decision)
            .unwrap(),
        before
    );
    let history_after = store
        .decision_history_page(Actor::User, &[project], project, decision, None, 20)
        .unwrap();
    assert_eq!(history_after.events, history_before.events);
}

#[test]
#[allow(clippy::too_many_lines)]
fn schema_thirteen_migrates_event_rows_and_sequence_into_nullable_scope_schema() {
    let (directory, store, project, requester, task, item, fence) = setup();
    let path = directory.path().join("decision.sqlite3");
    let prior_events = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events;
    drop(store);
    let (prior_rows, preserved_sequence) = {
        let connection = rusqlite::Connection::open(&path).unwrap();
        let prior_rows = {
            let mut statement = connection
                .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
                .unwrap();
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let current_sequence: i64 = connection
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let preserved_sequence = current_sequence + 17;
        connection
            .execute(
                "UPDATE sqlite_sequence SET seq=?1 WHERE name='events'",
                [preserved_sequence],
            )
            .unwrap();
        (prior_rows, preserved_sequence)
    };
    {
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "DROP INDEX decision_snapshots_by_project_cursor;
                 DROP INDEX decision_snapshots_by_inbox;
                 DROP INDEX events_by_project_cursor;
                 ALTER TABLE work_evidence DROP COLUMN event_cursor;
                 DROP TABLE decision_snapshots;
                 DROP TABLE user_model_revisions;
                 DROP TABLE user_model_episodes;
                 DROP TABLE user_model_sources;
                 DROP TABLE user_model_aggregates;
                 PRAGMA user_version=13;",
            )
            .unwrap();
    }

    drop(Store::open(&path).unwrap());
    {
        let connection = rusqlite::Connection::open(&path).unwrap();
        let migrated_rows = {
            let mut statement = connection
                .prepare("SELECT cursor,event_id,payload FROM events ORDER BY cursor")
                .unwrap();
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let migrated_sequence: i64 = connection
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(migrated_rows, prior_rows);
        assert_eq!(migrated_sequence, preserved_sequence);
        let leftover_rebuild_tables: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type='table' AND name='events_with_global_scope'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftover_rebuild_tables, 0);

        connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
        let project_text = project.to_string();
        let foreign_project_text = ProjectId::new().to_string();
        let scope_payload = |project: &str| {
            format!(r#"{{"scope":{{"project":"{project}","mission":null,"slice":null}}}}"#)
        };
        let assert_rejected = |event_id: &str, project_id: Option<&str>, payload: &str| {
            let result = connection.execute(
                "INSERT INTO events(event_id,project_id,payload) VALUES(?1,?2,?3)",
                rusqlite::params![event_id, project_id, payload],
            );
            assert!(result.is_err(), "invalid event row {event_id} was accepted");
        };

        assert_rejected("missing-scope", Some(project_text.as_str()), "{}");
        assert_rejected(
            "missing-scope-project",
            Some(project_text.as_str()),
            r#"{"scope":{"mission":null,"slice":null}}"#,
        );
        assert_rejected("missing-project-id", None, &scope_payload(&project_text));
        assert_rejected(
            "mixed-global-project",
            Some(project_text.as_str()),
            r#"{"scope":{"kind":"owner_global"}}"#,
        );
        assert_rejected(
            "mismatched-project",
            Some(project_text.as_str()),
            &scope_payload(&foreign_project_text),
        );
        assert_rejected(
            "orphan-project",
            Some(foreign_project_text.as_str()),
            &scope_payload(&foreign_project_text),
        );
        assert_rejected(
            "non-exact-global-marker",
            None,
            r#"{"scope":{"kind":"owner_global","extra":true}}"#,
        );
    }

    let reopened = Store::open(&path).unwrap();
    let request = request(project, requester, task, item, fence.generation);
    reopened
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    let migrated_events = reopened
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events;
    assert_eq!(migrated_events.len(), prior_events.len() + 1);
    assert!(matches!(
        migrated_events.last().map(|event| &event.event),
        Some(hull_core::DomainEvent::DecisionCreated { .. })
    ));
    assert_eq!(
        migrated_events.last().unwrap().cursor.get(),
        u64::try_from(preserved_sequence + 1).unwrap()
    );
}

#[test]
fn decision_creation_rejects_foreign_project_route_holder_without_writing() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    let foreign_project = ProjectId::new();
    let foreign_seat = SeatId::new();
    store
        .create_project(CommandId::new(), foreign_project, "Foreign project")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            foreign_project,
            foreign_seat,
            "Foreign holder",
            "worker",
        )
        .unwrap();
    let mut request = request(project, requester, task, item, fence.generation);
    request.route[1].holder = Actor::Seat(foreign_seat);
    let before = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    let result = store.create_decision(CreateDecisionInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(requester),
        fence,
        request: request.clone(),
    });
    assert!(matches!(result, Err(StoreError::SeatNotFound)));
    assert!(matches!(
        store.get_decision(Actor::User, &[project], project, request.id),
        Err(StoreError::DecisionNotFound)
    ));
    let after = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(after.events.len(), before.events.len());
}

#[test]
fn resolve_block_pins_blocker_and_admits_exactly_one_wake_atomically() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();

    let mut request = request(project, requester, task, item, fence.generation);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope.clone(),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    let record = store
        .get_decision(Actor::Seat(requester), &[project], project, decision)
        .unwrap();
    let pin = record.snapshot.blocker_pin.unwrap();
    assert_eq!(pin.task, task);
    assert_eq!(pin.item, item);
    assert_eq!(pin.queue_version, 2);
    assert_eq!(pin.owner, requester);
    assert_eq!(pin.owner_generation, Some(fence.generation));
    assert_eq!(pin.control_revision, None);

    let wake = WakeId::new();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::Seat(requester),
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        fence: Some(fence),
        continuation_wake: Some(wake),
    };
    let receipt = store.answer_decision(answer.clone()).unwrap();
    assert_eq!(store.answer_decision(answer).unwrap(), receipt);
    let wakes = store.pending_wakes(project).unwrap();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].id, wake);
    assert_eq!(wakes[0].task, task);
    assert_eq!(wakes[0].target, requester);
    let work = store.work_snapshot(project, task, 10).unwrap();
    assert_eq!(work.obligations[0].blocked_reason, None);
    assert_eq!(work.obligations[0].queue_version, 3);
}

#[test]
fn resolve_block_wake_is_not_automatically_pending_before_explicit_admission() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();

    let mut request = request(project, requester, task, item, fence.generation);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope.clone(),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();

    let wake = WakeId::new();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::FIRST,
                command: CommandId::new(),
                actor: Actor::Seat(requester),
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::ResolveBlock {
                    answer: "Proceed with the reviewed remediation".to_owned(),
                },
                proposal: None,
                note: None,
            },
            fence: Some(fence),
            continuation_wake: Some(wake),
        })
        .unwrap();

    assert!(store.pending_wakes(project).unwrap().is_empty());
    assert!(
        store
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .startup_snapshot(project, 100)
            .unwrap()
            .wakes
            .is_empty()
    );
}

#[test]
fn resolve_block_rejects_changed_blocker_without_answer_event_or_wake() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();
    let mut request = request(project, requester, task, item, fence.generation);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope.clone(),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    store
        .set_obligation_blocked(CommandId::new(), task, item, 2, fence, None)
        .unwrap();
    let before = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::FIRST,
            command: CommandId::new(),
            actor: Actor::Seat(requester),
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        fence: Some(fence),
        continuation_wake: Some(WakeId::new()),
    };
    assert!(matches!(
        store.answer_decision(answer),
        Err(StoreError::DecisionBlockerChanged)
    ));
    let after = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap();
    assert_eq!(after.events.len(), before.events.len());
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    assert_eq!(
        store
            .get_decision(Actor::Seat(requester), &[project], project, decision)
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );
}

#[test]
fn resolve_block_rejects_changed_owner_generation_without_answer_or_wake() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    store
        .set_obligation_blocked(
            CommandId::new(),
            task,
            item,
            1,
            fence,
            Some("Needs a decision".to_owned()),
        )
        .unwrap();
    let mut request = request(project, requester, task, item, fence.generation);
    request.question_kind = DecisionQuestionKind::ResolveBlock;
    request.blocked = BlockedWorkContext {
        count: 1,
        items: vec![BlockedWorkItem {
            task: Some(task),
            obligation: Some(item),
            scope: request.scope.clone(),
            summary: "Resolve the blocked obligation".to_owned(),
        }],
        summary: "One blocked obligation".to_owned(),
    };
    request.response_options[0].response = DecisionResponseKind::ResolveBlock;
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            fence: Some(fence),
            user_override_reason: None,
        })
        .unwrap();
    store.release_owner(fence, "decision-test").unwrap();
    let replacement = store
        .acquire_owner(
            requester,
            "decision-test-replacement",
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .unwrap()
        .fence;
    assert_ne!(replacement.generation, fence.generation);

    let answer = AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            expected_revision: DecisionRevision::new(2).unwrap(),
            command: CommandId::new(),
            actor: Actor::User,
            origin: hull_core::AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::ResolveBlock {
                answer: "Proceed with the reviewed remediation".to_owned(),
            },
            proposal: None,
            note: None,
        },
        fence: None,
        continuation_wake: Some(WakeId::new()),
    };
    assert!(matches!(
        store.answer_decision(answer),
        Err(StoreError::DecisionBlockerChanged)
    ));
    assert_eq!(store.pending_wakes(project).unwrap(), Vec::new());
    assert_eq!(
        store
            .get_decision(Actor::User, &[project], project, decision)
            .unwrap()
            .snapshot
            .request
            .state,
        DecisionState::Open
    );
    assert!(
        store.work_snapshot(project, task, 10).unwrap().obligations[0]
            .blocked_reason
            .is_some()
    );
}

#[test]
fn route_override_and_cancel_reasons_are_preserved_in_event_history() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    let request = request(project, requester, task, item, fence.generation);
    let decision = request.id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::User,
            fence: None,
            user_override_reason: Some("Urgent owner unavailable".to_owned()),
        })
        .unwrap();
    let cancel = CancelDecisionInput {
        command_id: CommandId::new(),
        decision,
        expected_revision: DecisionRevision::new(2).unwrap(),
        actor: Actor::User,
        fence: None,
        reason: "Request withdrawn".to_owned(),
    };
    store.cancel_decision(cancel.clone()).unwrap();
    let mut changed_cancel = cancel;
    changed_cancel.reason = "Different reason".to_owned();
    assert!(matches!(
        store.cancel_decision(changed_cancel),
        Err(StoreError::CommandPayloadConflict)
    ));
    let history = store
        .decision_history_page(Actor::User, &[project], project, decision, None, 10)
        .unwrap();
    assert!(history.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::DecisionRouteAdvanced {
            user_override_reason: Some(reason),
            ..
        } if reason == "Urgent owner unavailable"
    )));
    assert!(history.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::DecisionCancelled { reason, .. }
            if reason == "Request withdrawn"
    )));
}

#[test]
fn inbox_cursor_is_bound_to_actor_projects_and_filter_and_freezes_high_water() {
    let (_directory, store, project, requester, task, item, fence) = setup();
    for _ in 0..2 {
        let request = request(project, requester, task, item, fence.generation);
        store
            .create_decision(CreateDecisionInput {
                command_id: CommandId::new(),
                actor: Actor::Seat(requester),
                fence,
                request,
            })
            .unwrap();
    }
    let first = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::InProgressElsewhere,
            None,
            1,
        )
        .unwrap();
    assert_eq!(first.decisions.len(), 1);
    let cursor = first.next.unwrap();
    let after_page = request(project, requester, task, item, fence.generation);
    let after_page_key = DecisionInboxAfter {
        urgency: after_page.urgency,
        created_at: after_page.created_at,
        decision: after_page.id,
    };
    let after_page_id = after_page.id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(requester),
            fence,
            request: after_page,
        })
        .unwrap();
    let second = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::InProgressElsewhere,
            Some(cursor.clone()),
            1,
        )
        .unwrap();
    assert_eq!(second.decisions.len(), 1);
    let repeated = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::InProgressElsewhere,
            Some(cursor.clone()),
            1,
        )
        .unwrap();
    assert_eq!(repeated.decisions, second.decisions);
    assert_eq!(repeated.high_water, first.high_water);
    assert!(second.next.is_none());
    assert!(
        second
            .decisions
            .iter()
            .all(|decision| decision.request.id != after_page_id)
    );
    let mut forged_cursor = cursor.clone();
    forged_cursor.after = Some(after_page_key);
    assert!(matches!(
        store.decision_inbox_page(
            Actor::User,
            &[project],
            DecisionInboxFilter::InProgressElsewhere,
            Some(forged_cursor),
            1,
        ),
        Err(StoreError::InvalidDecisionCursor)
    ));
    assert!(
        store
            .decision_inbox_page(
                Actor::User,
                &[project],
                DecisionInboxFilter::Answered,
                Some(cursor),
                1,
            )
            .is_err()
    );
}
