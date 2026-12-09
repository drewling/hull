use hull_core::CreateWorkInput;
use hull_core::{
    Actor, BlockedWorkContext, CommandId, CreateMissionInput, CreateSliceInput, DecisionId,
    DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
    DecisionResponseKind, DecisionRevision, DecisionState, DecisionUrgency, DecisionValue,
    ProjectId, Scope, SeatId, SliceId, TaskId, Timestamp,
};
use hull_store::{CreateDecisionInput, Store};
use tempfile::TempDir;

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
    assert_eq!(before_reopen.missions[0].needs_you_count, 2);
    assert_eq!(before_reopen.missions[0].slices[0].needs_you_count, 2);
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
        1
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
        .create_project(project, "Sidebar project", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "implementer")
        .unwrap();
    for (mission, name) in [
        (first_mission, "First mission"),
        (second_mission, "Second mission"),
    ] {
        store
            .create_mission(CreateMissionInput {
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
            parent: Scope::new(project, Some(first_mission), None).unwrap(),
            slice,
            name: "First slice".to_owned(),
        })
        .unwrap();
    store
        .create_slice(CreateSliceInput {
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
            task,
            scope,
            title: "Implement projection".to_owned(),
            outcome: "Sidebar has durable tree data".to_owned(),
            done_condition: "Projection returns counts".to_owned(),
            owner: seat,
            input: vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: "Do the requested work.".into(),
                }],
            )],
        })
        .unwrap();
    let request = decision_request(scope, seat, task, item);
    let decision = request.id;
    let option = request.response_options[0].id;
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    let second = decision_request(scope, seat, task, item);
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(seat),
            owner: seat,
            request: second,
        })
        .unwrap();
    (decision, option)
}

fn answer_decision(store: &Store, decision: DecisionId, option: DecisionOptionId) {
    store
        .answer_decision(hull_store::AnswerDecisionInput {
            answer: hull_core::DecisionAnswer {
                decision,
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
