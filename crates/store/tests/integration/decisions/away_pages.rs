use super::{request, setup};
use hull_core::{
    Actor, ArtifactRef, AwayBriefingInput, AwayBriefingPageInput, AwayIntervalId,
    AwayPolicyRevision, CommandId, ContentHash, CreateWorkInput, DecisionAnswer,
    DecisionResponsePayload, DecisionRevision, DecisionValue, PresenceMode, ProjectId,
    ProjectRelativePath, Scope, SetPresenceInput, TaskId,
};
use hull_store::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, Store, StoreError,
};

fn page_input(briefing: AwayBriefingInput, cursor: Option<String>) -> AwayBriefingPageInput {
    AwayBriefingPageInput { briefing, cursor }
}

fn collect_pages(store: &Store, briefing: &AwayBriefingInput) -> Vec<hull_core::BriefingItem> {
    let mut cursor = None;
    let mut items = Vec::new();
    loop {
        let page = store
            .away_briefing_page(page_input(briefing.clone(), cursor))
            .unwrap();
        assert!(page.items.len() <= 100);
        items.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return items;
        }
    }
}

fn set_presence(store: &Store, interval: AwayIntervalId, revision: u64, mode: PresenceMode) {
    store
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: AwayPolicyRevision::new(revision).unwrap(),
            mode,
            interval: Some(interval),
        })
        .unwrap();
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The end-to-end fixture covers blockers, decisions, work, runs and stable ordering."
)]
fn away_briefing_pages_match_the_complete_read_when_rows_are_stable() {
    let (_directory, store, project, requester, task, item, owner) = setup();
    let answered = request(project, requester, task, item);
    let answered_id = answered.id;
    let option = answered.response_options[0].id;
    let waiting = request(project, requester, task, item);
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: answered,
        })
        .unwrap();
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(requester),
            owner,
            request: waiting,
        })
        .unwrap();

    let carry_task = TaskId::new();
    store
        .create_task(project, carry_task, "Carry-in blocker", owner)
        .unwrap();
    store
        .set_task_blocked(carry_task, owner, Some("waiting at Away start".into()))
        .unwrap();
    let completed_task = TaskId::new();
    store
        .create_work(hull_core::CreateWorkInput {
            task: completed_task,
            scope: hull_core::Scope::new(project, None, None).unwrap(),
            title: "Completed task".into(),
            outcome: "Outcome".into(),
            done_condition: "Done".into(),
            owner,
        })
        .unwrap();
    let blocked_during_task = TaskId::new();
    store
        .create_task(project, blocked_during_task, "Blocked during Away", owner)
        .unwrap();
    let run_task = TaskId::new();
    store
        .create_work(hull_core::CreateWorkInput {
            task: run_task,
            scope: hull_core::Scope::new(project, None, None).unwrap(),
            title: "Failed run task".into(),
            outcome: "Outcome".into(),
            done_condition: "Done".into(),
            owner,
        })
        .unwrap();
    let interval = AwayIntervalId::new();
    set_presence(&store, interval, 1, PresenceMode::Away);
    store
        .set_task_blocked(
            blocked_during_task,
            owner,
            Some("blocked during Away".into()),
        )
        .unwrap();
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Project {
                project,
                task: run_task,
            },
            seat: owner,
            route_id: "test-route".into(),
            model: "test-model".into(),
        })
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Failed, owner, Some("failed"))
        .unwrap();

    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision: answered_id,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(requester),
            owner: Some(owner),
            user_override_reason: None,
        })
        .unwrap();
    store
        .answer_decision(AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: answered_id,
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
    store
        .complete_work_with_evidence(
            completed_task,
            owner,
            vec![ArtifactRef {
                path: ProjectRelativePath::new("proof/done.txt").unwrap(),
                content_hash: ContentHash::sha256(b"done"),
                media_type: None,
                integrity_commitment: None,
            }],
        )
        .unwrap();
    set_presence(&store, interval, 2, PresenceMode::Present);

    let briefing = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let expected = store.away_briefing(briefing.clone()).unwrap().items;
    let paged = collect_pages(&store, &briefing);
    assert_eq!(paged, expected);
    assert!(
        paged.windows(2).all(|pair| {
            (pair[0].occurred_at, &pair[0].id) >= (pair[1].occurred_at, &pair[1].id)
        })
    );
    assert!(paged.iter().any(|entry| entry.task == Some(carry_task)));
    assert!(
        paged
            .iter()
            .any(|entry| entry.task == Some(blocked_during_task))
    );
    let failed_run = paged.iter().find(|entry| entry.run == Some(run)).unwrap();
    let run_seat = failed_run.seat.as_ref().expect("run owner");
    assert_eq!(run_seat.id, owner);
    assert!(!run_seat.assigned);
    let decision = paged
        .iter()
        .find(|entry| entry.decision == Some(answered_id))
        .unwrap();
    let requester_seat = decision.seat.as_ref().expect("decision requester");
    assert_eq!(requester_seat.id, requester);
    assert!(!requester_seat.assigned);
}

#[test]
fn cancellation_activity_after_away_start_preserves_the_carry_in_blocker() {
    let (directory, store, project, _requester, _task, _item, owner) = setup();
    let task = TaskId::new();
    store
        .create_work(CreateWorkInput {
            task,
            scope: Scope::new(project, None, None).unwrap(),
            title: "Blocked work".into(),
            outcome: "Complete the work".into(),
            done_condition: "The work is no longer needed".into(),
            owner,
        })
        .unwrap();
    store
        .set_task_blocked(task, owner, Some("waiting at Away start".into()))
        .unwrap();
    let interval = AwayIntervalId::new();
    set_presence(&store, interval, 1, PresenceMode::Away);

    // The public cancellation command rejects blocked work, so seed the persisted history event
    // directly to cover a carry-in blocker followed by a work-cancelled activity.
    let connection = rusqlite::Connection::open(directory.path().join("decision.sqlite3")).unwrap();
    connection
        .execute(
            "INSERT INTO activity(at,project_id,seat_id,kind,ref_id,summary_json)
             VALUES (strftime('%Y-%m-%dT%H:%M:%fZ','now'),?1,?2,'work_cancelled',?3,'{}')",
            rusqlite::params![project.to_string(), owner.to_string(), task.to_string()],
        )
        .unwrap();

    let briefing = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let items = collect_pages(&store, &briefing);
    let carry = items
        .iter()
        .find(|item| item.id.starts_with("blocked/") && item.task == Some(task))
        .expect("cancellation must not remove the Away-start blocker snapshot");
    assert_eq!(carry.kind, hull_core::BriefingKind::Waiting);
    assert_eq!(carry.reason.as_deref(), Some("waiting at Away start"));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "The continuation scenario verifies scope rejection, cursor integrity and high-water behavior together."
)]
fn continuation_freezes_activity_membership_and_authorization_scope() {
    let (directory, store, project, _requester, _task, _item, owner) = setup();
    let mut carry_tasks = Vec::new();
    for _ in 0..205 {
        let task = TaskId::new();
        store.create_task(project, task, "Carry-in", owner).unwrap();
        store
            .set_task_blocked(task, owner, Some("waiting".into()))
            .unwrap();
        carry_tasks.push(task);
    }
    let after_boundary = TaskId::new();
    store
        .create_task(project, after_boundary, "After boundary", owner)
        .unwrap();
    let other_project = ProjectId::new();
    let other_root = directory.path().join("other-project");
    std::fs::create_dir_all(&other_root).unwrap();
    store
        .create_project(other_project, "Other", &other_root)
        .unwrap();
    let interval = AwayIntervalId::new();
    set_presence(&store, interval, 1, PresenceMode::Away);
    let briefing = AwayBriefingInput {
        interval,
        authorized_projects: vec![project, other_project],
        include_host: false,
    };
    let mut local_cursor = None;
    let mut local_items = Vec::new();
    loop {
        let page = store
            .local_user_away_briefing_page(interval, local_cursor)
            .unwrap();
        local_items.extend(page.items);
        local_cursor = page.next_cursor;
        if local_cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        local_items,
        store.local_user_away_briefing(interval).unwrap().items
    );
    assert_eq!(local_items.len(), 205);

    let first = store
        .away_briefing_page(page_input(briefing.clone(), None))
        .unwrap();
    assert_eq!(first.items.len(), 100);
    let cursor = first.next_cursor.clone().unwrap();
    let changed_carry = *carry_tasks
        .iter()
        .find(|task| !first.items.iter().any(|item| item.task == Some(**task)))
        .unwrap();
    let cursor_fields: serde_json::Value = serde_json::from_str(&cursor).unwrap();
    assert_eq!(cursor_fields.as_object().unwrap().len(), 7);
    assert!(cursor_fields.get("blockers_json").is_none());

    let mut changed_scope = briefing.clone();
    changed_scope
        .authorized_projects
        .retain(|authorized| *authorized != other_project);
    assert!(matches!(
        store.away_briefing_page(page_input(changed_scope, Some(cursor.clone()))),
        Err(StoreError::AwayBriefing(
            hull_store::AwayBriefingErrorKind::ScopeChanged
        ))
    ));
    let mut changed_interval = briefing.clone();
    changed_interval.interval = AwayIntervalId::new();
    assert!(matches!(
        store.away_briefing_page(page_input(changed_interval, Some(cursor.clone()))),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    let mut changed_host_scope = briefing.clone();
    changed_host_scope.include_host = true;
    assert!(matches!(
        store.away_briefing_page(page_input(changed_host_scope, Some(cursor.clone()))),
        Err(StoreError::AwayBriefing(
            hull_store::AwayBriefingErrorKind::ScopeChanged
        ))
    ));

    store
        .set_task_blocked(
            after_boundary,
            owner,
            Some("inserted after page one".into()),
        )
        .unwrap();
    store.set_task_blocked(changed_carry, owner, None).unwrap();
    set_presence(&store, interval, 2, PresenceMode::Present);
    let mut items = first.items;
    let mut next = Some(cursor);
    while let Some(cursor) = next {
        let page = store
            .away_briefing_page(page_input(briefing.clone(), Some(cursor)))
            .unwrap();
        assert!(page.items.len() <= 100);
        items.extend(page.items);
        next = page.next_cursor;
    }
    let ids: std::collections::HashSet<_> = items.iter().map(|entry| &entry.id).collect();
    assert_eq!(ids.len(), 205);
    assert_eq!(items.len(), 205);
    assert!(
        carry_tasks
            .iter()
            .all(|task| items.iter().any(|item| item.task == Some(*task)))
    );
    let unchanged_snapshot = items
        .iter()
        .find(|item| item.task == Some(changed_carry))
        .unwrap();
    assert_eq!(unchanged_snapshot.reason.as_deref(), Some("waiting"));
    assert!(items.iter().all(|item| item.task != Some(after_boundary)));
}

#[test]
fn continuation_rehydrates_mutable_task_values_without_changing_order_keys() {
    let (directory, store, project, _requester, _task, _item, owner) = setup();
    let mut tasks = Vec::new();
    for index in 0..101 {
        let task = TaskId::new();
        store
            .create_work(hull_core::CreateWorkInput {
                task,
                scope: hull_core::Scope::new(project, None, None).unwrap(),
                title: format!("Task {index}"),
                outcome: "Completed outcome".into(),
                done_condition: "Done".into(),
                owner,
            })
            .unwrap();
        tasks.push(task);
    }
    let interval = AwayIntervalId::new();
    set_presence(&store, interval, 1, PresenceMode::Away);
    let evidence = ArtifactRef {
        path: ProjectRelativePath::new("proof/done.txt").unwrap(),
        content_hash: ContentHash::sha256(b"done"),
        media_type: None,
        integrity_commitment: None,
    };
    for task in &tasks {
        store
            .complete_work_with_evidence(*task, owner, vec![evidence.clone()])
            .unwrap();
    }
    let briefing = AwayBriefingInput {
        interval,
        authorized_projects: vec![project],
        include_host: false,
    };
    let first = store
        .away_briefing_page(page_input(briefing.clone(), None))
        .unwrap();
    assert_eq!(first.items.len(), 100);
    let before = store.away_briefing(briefing.clone()).unwrap();
    let target = before.items.get(100).unwrap().clone();
    let target_task = target.task.unwrap();
    let database = directory.path().join("decision.sqlite3");
    rusqlite::Connection::open(database)
        .unwrap()
        .execute(
            "UPDATE tasks SET title=?1 WHERE id=?2",
            rusqlite::params!["Updated after page one", target_task.to_string()],
        )
        .unwrap();

    let second = store
        .away_briefing_page(page_input(briefing, first.next_cursor))
        .unwrap();
    let updated = second
        .items
        .iter()
        .find(|item| item.id == target.id)
        .unwrap();
    assert_eq!(updated.occurred_at, target.occurred_at);
    assert_eq!(updated.summary.as_deref(), Some("Updated after page one"));
}
