use super::*;
use crate::test_support::{add_project, add_seat, open_store};
use hull_core::{CreateMissionInput, CreateSliceInput, PodId};

fn create_project_with_seat(
    store: &Store,
    root_parent: &std::path::Path,
    project_name: &str,
    seat_name: &str,
    role: &str,
) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    let root = root_parent.join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store.create_project(project, project_name, &root).unwrap();
    store.create_seat(project, seat, seat_name, role).unwrap();
    (project, seat)
}

fn create_test_pod(store: &Store, project: ProjectId, seat: SeatId, name: &str) -> PodId {
    let pod = PodId::new();
    store
        .create_pod(CreatePodInput {
            project,
            pod,
            name: name.to_owned(),
            actor: Actor::Seat(seat),
        })
        .unwrap();
    pod
}

fn create_test_mission(
    store: &Store,
    project: ProjectId,
    mission: hull_core::MissionId,
    name: &str,
) {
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

#[test]
fn pod_membership_commands_persist_project_local_assignments() {
    let (directory, store) = open_store();
    let database = directory.path().join("store.sqlite3");
    let project = add_project(&store);
    let other_project = add_project(&store);
    let seat = add_seat(&store, project, "Builder");
    let other_seat = add_seat(&store, other_project, "Other");

    let first_pod = PodId::new();
    let second_pod = PodId::new();
    let foreign_pod = PodId::new();
    let create_first = CreatePodInput {
        project,
        pod: first_pod,
        name: "Core".to_owned(),
        actor: Actor::Seat(seat),
    };
    store.create_pod(create_first.clone()).unwrap();
    assert!(matches!(
        store.create_pod(create_first),
        Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "pod ID already exists"
        )))
    ));
    assert!(matches!(
        store.create_pod(CreatePodInput {
            project,
            pod: PodId::new(),
            name: "Foreign actor attempt".to_owned(),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    let create_pod = |project, pod, name: &str, actor| {
        store
            .create_pod(CreatePodInput {
                project,
                pod,
                name: name.to_owned(),
                actor: Actor::Seat(actor),
            })
            .unwrap();
    };
    create_pod(project, second_pod, "Review", seat);
    create_pod(other_project, foreign_pod, "Foreign", other_seat);

    let assign = |seat, pod, actor| {
        store.set_seat_pod(SetSeatPodInput {
            project,
            seat,
            pod,
            actor: Actor::Seat(actor),
        })
    };
    let pod_of_seat = || store.project_roster(project, 10).unwrap().seats[0].pod;
    assign(seat, Some(first_pod), seat).unwrap();
    let roster_before = store.project_roster(project, 10).unwrap();
    assign(seat, Some(first_pod), seat).unwrap();
    assert_eq!(store.project_roster(project, 10).unwrap(), roster_before);
    assert_eq!(pod_of_seat(), Some(first_pod));
    assign(seat, Some(second_pod), seat).unwrap();
    assert_eq!(pod_of_seat(), Some(second_pod));
    assign(seat, None, seat).unwrap();
    let before_refusals = store.project_roster(project, 10).unwrap();
    assert!(matches!(
        assign(seat, Some(foreign_pod), seat),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NotFound
        )))
    ));
    for (target, actor) in [(other_seat, other_seat), (seat, other_seat)] {
        assert!(matches!(
            assign(target, Some(first_pod), actor),
            Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
        ));
    }
    assert_eq!(store.project_roster(project, 10).unwrap(), before_refusals);

    drop(store);
    let reopened = Store::open(&database).unwrap();
    let roster = reopened.project_roster(project, 10).unwrap();
    assert_eq!(roster.pods.len(), 2);
    assert_eq!(roster.pods[0].id, first_pod);
    assert_eq!(roster.pods[1].id, second_pod);
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(roster.seats[0].pod, None);
    let other_roster = reopened.project_roster(other_project, 10).unwrap();
    assert_eq!(other_roster.pods.len(), 1);
    assert_eq!(other_roster.pods[0].id, foreign_pod);
    assert_eq!(other_roster.seats[0].pod, None);
}

#[test]
fn roster_pages_keep_routes_with_their_seats() {
    let (_directory, store) = open_store();
    let project = add_project(&store);
    let seats = ["First", "Second", "Third"].map(|name| add_seat(&store, project, name));
    let route = hull_core::SeatModelRoute::new("saved-route").unwrap();
    store
        .set_seat_model(project, seats[1], route.clone())
        .unwrap();

    let first = store.project_seat_page(project, None, 2).unwrap();
    let second = store
        .project_seat_page(project, first.next_cursor.as_ref(), 2)
        .unwrap();
    assert_eq!(first.seats.len(), 2);
    assert!(first.next_cursor.is_some());
    assert_eq!(second.seats.len(), 1);
    assert!(second.next_cursor.is_none());
    let listed: Vec<_> = first
        .seats
        .iter()
        .chain(&second.seats)
        .map(|(seat, ..)| seat.id)
        .collect();
    assert_eq!(listed.len(), 3);
    assert!(listed.contains(&seats[1]));
    assert_eq!(
        first
            .seats
            .iter()
            .chain(&second.seats)
            .find(|(seat, ..)| seat.id == seats[1])
            .unwrap()
            .1,
        Some(route)
    );
}

mod lead;
