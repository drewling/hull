use crate::{decision_request, manual_answer, work};
use hull_core::{
    Actor, CreateMissionInput, DecisionId, DecisionOptionId, DecisionScope, ProjectId, Scope,
    SeatId, TaskId,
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
    create_tree(&store, project, seat, first_mission, second_mission);
    let (decision, option) = create_mission_decisions(&store, project, seat, first_mission);

    let before_reopen = store.project_mission_snapshot(project).unwrap();
    assert_eq!(before_reopen.missions.len(), 2);
    assert_eq!(before_reopen.missions[0].id, first_mission);
    assert_eq!(before_reopen.missions[0].needs_you_count, 2);
    assert_eq!(before_reopen.missions[1].needs_you_count, 0);
    drop(store);

    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened.project_mission_snapshot(project).unwrap(),
        before_reopen
    );
    reopened
        .answer_decision(manual_answer(decision, option, None))
        .unwrap();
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
}

fn create_mission_decisions(
    store: &Store,
    project: ProjectId,
    seat: SeatId,
    mission: hull_core::MissionId,
) -> (DecisionId, DecisionOptionId) {
    let task = TaskId::new();
    let scope = Scope::new(project, Some(mission));
    store
        .create_work(hull_core::CreateWorkInput {
            scope,
            ..work(project, task, seat)
        })
        .unwrap();
    let ask = || {
        let request = decision_request(DecisionScope::Project(scope), seat, Some(task));
        let ids = (request.id, request.response_options[0].id);
        store
            .create_decision(CreateDecisionInput {
                actor: Actor::Seat(seat),
                owner: seat,
                request,
            })
            .unwrap();
        ids
    };
    let (decision, option) = ask();
    ask();
    (decision, option)
}
