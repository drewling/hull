use hull_core::CreateWorkInput;
use hull_core::{
    Actor, ArtifactRef, CommandId, ContentHash, DecisionAnswer, DecisionId, DecisionOption,
    DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest, DecisionResponseKind,
    DecisionResponsePayload, DecisionRevision, DecisionState, DecisionUrgency, DecisionValue,
    ProjectId, ProjectRelativePath, ReviewLink, Scope, SeatId, TaskId, Timestamp,
};
use hull_store::{AnswerDecisionInput, CreateDecisionInput, Store, StoreError};
use tempfile::TempDir;

mod away_pages;
mod inbox_performance;
mod resolve_block;
mod triage;

fn setup() -> (TempDir, Store, ProjectId, SeatId, TaskId, TaskId, SeatId) {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("decision.sqlite3")).unwrap();
    let project = ProjectId::new();
    let requester = SeatId::new();
    let task = TaskId::new();
    let item = TaskId::new();
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    store
        .create_project(project, "Decision project", &root)
        .unwrap();
    store
        .create_seat(project, requester, "Requester", "worker")
        .unwrap();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Work".to_owned(),
            outcome: "Outcome".to_owned(),
            done_condition: "Done".to_owned(),
            owner: requester,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .unwrap();
    super::ensure_test_seat(&store, project, requester).unwrap();
    (directory, store, project, requester, task, item, requester)
}

fn request(project: ProjectId, requester: SeatId, task: TaskId, _item: TaskId) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::new(project, None, None).unwrap()),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            requester,
        },
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: hull_core::BlockedWorkContext {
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
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}

fn two_open_decisions_with_option() -> (
    TempDir,
    Store,
    ProjectId,
    DecisionId,
    DecisionId,
    hull_core::DecisionOptionId,
) {
    let (directory, store, project, requester, task, item, owner) = setup();
    let first = request(project, requester, task, item);
    let second = request(project, requester, task, item);
    let (first_id, second_id) = (first.id, second.id);
    let option = first.response_options[0].id;
    for request in [first, second] {
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(requester),
                owner,
                request,
            })
            .unwrap();
    }
    (directory, store, project, first_id, second_id, option)
}

fn two_open_decisions() -> (TempDir, Store, ProjectId, DecisionId, DecisionId) {
    let (directory, store, project, first, second, _) = two_open_decisions_with_option();
    (directory, store, project, first, second)
}

fn two_decisions_with_first_answered() -> (TempDir, Store, ProjectId, DecisionId, DecisionId) {
    let (directory, store, project, first_id, second_id, option) = two_open_decisions_with_option();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: first_id,
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("keep".into()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
    (directory, store, project, first_id, second_id)
}

#[test]
fn decision_history_paginates_without_accepting_another_decisions_cursor() {
    let (_directory, store, project, first_id, second_id) = two_decisions_with_first_answered();
    let first_page = store
        .decision_history_page(&[project], false, Some(project), first_id, None, 1)
        .unwrap();
    let second_history = store
        .decision_history_page(&[project], false, Some(project), second_id, None, 10)
        .unwrap();
    assert_eq!(second_history.items.len(), 1);
    assert_eq!(
        first_page.items[0].kind,
        hull_core::DecisionActivityKind::Answered
    );
    assert!(matches!(
        store.decision_history_page(
            &[project],
            false,
            Some(project),
            first_id,
            Some(second_history.items[0].id),
            1
        ),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
}

#[test]
fn decision_creation_rejects_injected_terminal_state_without_writing() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut request = request(project, requester, task, item);
    request.state = DecisionState::Answered;
    let id = request.id;
    let before = store.work_snapshot(project, task, 10).unwrap();
    let result = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });
    assert!(matches!(
        result,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
}

#[test]
fn decision_creation_rejects_unmatched_artifact_review_link_without_writing() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let mut request = request(project, requester, task, item);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("build/report.txt").unwrap(),
        content_hash: ContentHash::sha256(b"verified report"),
        media_type: Some("text/plain".to_owned()),
    };
    let mut mismatched_target = evidence.clone();
    mismatched_target.content_hash = ContentHash::sha256(b"different report");
    request.evidence.push(evidence);
    request.review_links.push(ReviewLink::Artifact {
        label: "Build report".to_owned(),
        target: mismatched_target,
    });

    let id = request.id;
    let before = store.work_snapshot(project, task, 10).unwrap();
    let result = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });
    assert!(matches!(
        result,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidState
        ))
    ));
    assert!(matches!(
        store.get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project),),
            id,
        ),
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::NotFound
        ))
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
}

#[test]
fn duplicate_decision_id_cannot_reset_an_answered_decision() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let request = request(project, requester, task, item);
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: request.clone(),
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision,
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
            owner: None,
            continuation_wake: None,
        })
        .unwrap();

    let before = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    let history_before = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    let duplicate = store.create_decision(CreateDecisionInput {
        actor: Actor::Seat(requester),
        owner,
        request,
    });

    assert!(matches!(
        duplicate,
        Err(StoreError::Decision(
            hull_store::DecisionErrorKind::AlreadyExists
        ))
    ));
    assert_eq!(
        store
            .get_decision(
                hull_store::DecisionReadScope::new(&[project], false, Some(project),),
                decision,
            )
            .unwrap(),
        before
    );
    let history_after = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    assert_eq!(history_after.items, history_before.items);
}

#[test]
fn bounded_reads_remain_indexed_with_multiple_matching_decision_events() {
    let (directory, store, project, requester, task, item, owner) = setup();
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
    let message = hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::Assistant,
        vec![hull_core::ContentBlock::Text {
            text: "Persisted response".into(),
        }],
    );
    store
        .append_transcript(run, hull_core::AttemptId::FIRST, &message)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, requester, None)
        .unwrap();
    let question = request(project, requester, task, item);
    let decision = question.id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: question,
        })
        .unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<40)
         INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json)
         SELECT ?1,?2,?3,'decision_answered',?4,'{}' FROM n",
            rusqlite::params![
                Timestamp::now().to_string(),
                project.to_string(),
                requester.to_string(),
                decision.to_string()
            ],
        )
        .unwrap();
    let matching: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM activity WHERE project_id IS ?1 AND ref_id=?2 AND kind LIKE 'decision_%'",
            rusqlite::params![project.to_string(), decision.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(matching, 41);
    let total: i64 = connection
        .query_row("SELECT COUNT(*) FROM activity", [], |row| row.get(0))
        .unwrap();
    assert_eq!(total, matching);
    let deep_cursor: i64 = connection.query_row(
        "SELECT id FROM activity WHERE project_id IS ?1 AND ref_id=?2 ORDER BY id ASC LIMIT 1 OFFSET 20",
        rusqlite::params![project.to_string(), decision.to_string()], |row| row.get(0),
    ).unwrap();
    let mut expected_deep: Vec<u64> = connection.prepare(
        "SELECT id FROM activity WHERE project_id IS ?1 AND ref_id=?2 AND id<?3 ORDER BY id DESC LIMIT 20",
    ).unwrap().query_map(
        rusqlite::params![project.to_string(), decision.to_string(), deep_cursor],
        |row| row.get::<_, i64>(0),
    ).unwrap().map(|row| u64::try_from(row.unwrap()).unwrap()).collect();
    expected_deep.reverse();
    connection.execute(
        "INSERT INTO activity(id,at,project_id,seat_id,kind,ref_id,summary_json) VALUES(?1,?2,?3,?4,'decision_answered',?5,'{}')",
        rusqlite::params![i64::MAX, Timestamp::now().to_string(), project.to_string(), requester.to_string(), decision.to_string()],
    ).unwrap();
    let query = format!(
        "EXPLAIN QUERY PLAN {}",
        include_str!("../../src/decision/history_page.sql")
    );
    for before in [None, Some(i64::MAX), Some(deep_cursor)] {
        let plan: Vec<String> = connection
            .prepare(&query)
            .unwrap()
            .query_map(
                rusqlite::params![project.to_string(), decision.to_string(), before, 21],
                |row| row.get(3),
            )
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            plan.iter().any(|detail| detail
                .contains("SEARCH activity USING INDEX activity_by_project_reference")
                && detail.contains("project_id=?")
                && detail.contains("ref_id=?")
                && detail.contains("id<?")),
            "decision history must seek by project, decision and cursor: {plan:?}"
        );
        assert!(
            !plan.iter().any(|detail| detail.contains("USE TEMP B-TREE")),
            "decision history must page in index order: {plan:?}"
        );
    }
    drop(connection);

    let transcript = store
        .transcript_page(Some(project), run, None, 20, 4096)
        .unwrap();
    assert_eq!(transcript.blocks.len(), 1);
    assert_eq!(transcript.blocks[0].message, message);
    let chat = store.completed_chat_history(project, requester).unwrap();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].1[0].message, message);
    let away = store.away_policy().unwrap();
    assert_eq!(away.mode, hull_core::PresenceMode::Present);
    let page = store
        .decision_history_page(&[project], false, Some(project), decision, None, 20)
        .unwrap();
    assert_eq!(page.items.len(), 20);
    assert_eq!(
        page.items.last().unwrap().id,
        u64::try_from(i64::MAX).unwrap()
    );
    assert!(page.next_before_id.is_some());
    assert!(page.items.windows(2).all(|pair| pair[0].id < pair[1].id));
    let deep_page = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            Some(u64::try_from(deep_cursor).unwrap()),
            20,
        )
        .unwrap();
    assert_eq!(
        deep_page
            .items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        expected_deep
    );
    let older = store
        .decision_history_page(
            &[project],
            false,
            Some(project),
            decision,
            page.next_before_id,
            20,
        )
        .unwrap();
    assert_eq!(older.items.len(), 20);
    assert!(older.items.last().unwrap().id < page.items.first().unwrap().id);
}
