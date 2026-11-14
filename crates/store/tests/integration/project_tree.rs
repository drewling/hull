use hull_core::CreateWorkInput;
use hull_core::{
    Actor, BlockedWorkContext, CommandId, CreateMissionInput, CreateSliceInput, DecisionHopState,
    DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionRevision, DecisionRouteHop, DecisionState,
    DecisionUrgency, DecisionValue, ProjectId, Scope, SeatId, SliceId, TaskId, Timestamp,
};
use hull_store::{AdvanceDecisionRouteInput, CreateDecisionInput, Store};
use tempfile::TempDir;

#[test]
fn project_work_pages_are_scoped_ordered_and_resume_without_duplicates() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("work-pages.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let foreign = ProjectId::new();
    let seat = SeatId::new();
    let foreign_seat = SeatId::new();
    for (id, root) in [(project, "/project"), (foreign, "/foreign")] {
        store
            .create_project(CommandId::new(), id, "Project", std::path::Path::new(root))
            .unwrap();
    }
    store
        .create_seat(CommandId::new(), foreign, foreign_seat, "Owner", "worker")
        .unwrap();
    let foreign_task = TaskId::new();
    store
        .create_task(
            CommandId::new(),
            foreign,
            foreign_task,
            "Private work",
            foreign_seat,
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "worker")
        .unwrap();
    let mut ids = Vec::new();
    for name in ["First", "Second", "Third"] {
        let id = TaskId::new();
        store
            .create_task(CommandId::new(), project, id, name, seat)
            .unwrap();
        ids.push(id);
    }
    ids.sort();
    let first = store.project_work_page(project, None, 2).unwrap();
    assert_eq!(first.total_count, 3);
    assert_eq!(first.pending_count, 3);
    assert_eq!(
        first.items.iter().map(|item| item.task).collect::<Vec<_>>(),
        ids[..2]
    );
    assert!(
        first
            .items
            .iter()
            .all(|item| item.owner == Some(seat) && item.state == hull_core::TaskState::Pending)
    );
    store
        .complete_work_with_evidence(
            CommandId::new(),
            ids[2],
            seat,
            vec![hull_core::ArtifactRef {
                path: hull_core::ProjectRelativePath::new("result.txt").unwrap(),
                content_hash: hull_core::ContentHash::sha256(b"done"),
                media_type: None,
            }],
        )
        .unwrap();
    drop(store);
    let store = Store::open(&database).unwrap();
    let last = store
        .project_work_page(project, first.next_after, 2)
        .unwrap();
    assert_eq!(last.total_count, 3);
    assert_eq!(last.pending_count, 2);
    assert_eq!(last.items[0].state, hull_core::TaskState::Completed);
    assert_eq!(
        last.items.iter().map(|item| item.task).collect::<Vec<_>>(),
        ids[2..]
    );
    assert!(last.next_after.is_none());
    let foreign_page = store.project_work_page(foreign, None, 2).unwrap();
    assert_eq!(foreign_page.total_count, 1);
    assert_eq!(foreign_page.items[0].task, foreign_task);
    assert!(matches!(
        store.project_work_page(project, None, 0),
        Err(hull_store::StoreError::LimitExceeded)
    ));
    assert!(matches!(
        store.project_work_page(project, None, 501),
        Err(hull_store::StoreError::LimitExceeded)
    ));
}

#[test]
fn mission_tree_counts_latest_user_decisions_and_survives_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("project-tree.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let first_mission = hull_core::MissionId::new();
    let second_mission = hull_core::MissionId::new();
    let slice = SliceId::new();
    let second_slice = SliceId::new();
    create_tree(
        &store,
        project,
        seat,
        first_mission,
        second_mission,
        slice,
        second_slice,
    );
    let (decision, option) = create_slice_decisions(&store, project, seat, first_mission, slice);

    let before_reopen = store.project_mission_snapshot(project).unwrap();
    assert_eq!(before_reopen.missions.len(), 2);
    assert_eq!(before_reopen.missions[0].id, first_mission);
    assert_eq!(before_reopen.missions[0].slices[0].id, slice);
    assert_eq!(before_reopen.missions[0].slices[1].id, second_slice);
    assert_eq!(before_reopen.missions[0].needs_you_count, 1);
    assert_eq!(before_reopen.missions[0].slices[0].needs_you_count, 1);
    assert_eq!(before_reopen.missions[1].needs_you_count, 0);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened.project_mission_snapshot(project).unwrap(),
        before_reopen
    );
    answer_decision(&reopened, decision, option);
    assert_eq!(
        reopened.project_mission_snapshot(project).unwrap().missions[0].needs_you_count,
        0
    );
}

fn create_tree(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    first_mission: hull_core::MissionId,
    second_mission: hull_core::MissionId,
    slice: SliceId,
    second_slice: SliceId,
) {
    store
        .create_project(
            CommandId::new(),
            project,
            "Sidebar project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "implementer")
        .unwrap();
    for (mission, name) in [
        (first_mission, "First mission"),
        (second_mission, "Second mission"),
    ] {
        store
            .create_mission(CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: name.to_owned(),
                goal: None,
                done_condition: None,
            })
            .unwrap();
    }
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(first_mission), None).unwrap(),
            slice,
            name: "First slice".to_owned(),
        })
        .unwrap();
    store
        .create_slice(CreateSliceInput {
            command_id: CommandId::new(),
            parent: Scope::new(project, Some(first_mission), None).unwrap(),
            slice: second_slice,
            name: "Second slice".to_owned(),
        })
        .unwrap();
}

fn create_slice_decisions(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    mission: hull_core::MissionId,
    slice: SliceId,
) -> (DecisionId, DecisionOptionId) {
    let task = TaskId::new();
    let item = TaskId::new();
    let scope = Scope::new(project, Some(mission), Some(slice)).unwrap();
    store
        .create_work(CreateWorkInput {
            command_id: CommandId::new(),
            task,
            scope,
            title: "Implement projection".to_owned(),
            outcome: "Sidebar has durable tree data".to_owned(),
            done_condition: "Projection returns counts".to_owned(),
            owner: seat,
            source_revision: None,
        })
        .unwrap();
    let request = decision_request(scope, seat, task, item);
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            command_id: CommandId::new(),
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(seat),
            owner: Some(seat),
            user_override_reason: None,
        })
        .unwrap();
    store
        .create_decision(CreateDecisionInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(seat),
            owner: seat,
            request: decision_request(scope, seat, task, item),
        })
        .unwrap();
    (decision, option)
}

fn answer_decision(store: &Store, decision: DecisionId, option: DecisionOptionId) {
    store
        .answer_decision(hull_store::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
                expected_revision: DecisionRevision::new(2).unwrap(),
                command: CommandId::new(),
                actor: Actor::User,
                origin: hull_core::AnswerOrigin::Manual,
                selected_option: option,
                payload: hull_core::DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("ship".to_owned()),
                },
                proposal: None,
                note: None,
            },
            owner: None,
            continuation_wake: None,
        })
        .unwrap();
}

fn decision_request(
    scope: Scope,
    requester: SeatId,
    task: TaskId,
    _item: TaskId,
) -> DecisionRequest {
    let now = Timestamp::now();
    DecisionRequest {
        id: DecisionId::new(),
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(scope),
        created_at: now,
        origin: DecisionOrigin {
            task: Some(task),
            requester,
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
        blocked: BlockedWorkContext {
            items: Vec::new(),
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which implementation should ship?".to_owned(),
        response_options: vec![DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Ship it".to_owned(),
            constraints: Vec::new(),
        }],
        evidence: Vec::new(),
        proposal: None,
        review_links: Vec::new(),
    }
}
