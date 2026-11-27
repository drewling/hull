use super::*;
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
#[expect(
    clippy::too_many_lines,
    reason = "One Store lifecycle test protects membership transitions, scope rejection, and reopen persistence as a connected contract."
)]
fn pod_membership_commands_persist_project_local_assignments() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    let project_root = directory.path().join(format!("project-{project}"));
    let other_project_root = directory.path().join(format!("project-{other_project}"));
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&other_project_root).unwrap();
    store
        .create_project(project, "Team project", &project_root)
        .unwrap();
    store
        .create_project(other_project, "Other project", &other_project_root)
        .unwrap();
    let seat = SeatId::new();
    let other_seat = SeatId::new();
    store
        .create_seat(project, seat, "Builder", "builder")
        .unwrap();
    store
        .create_seat(other_project, other_seat, "Other", "builder")
        .unwrap();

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
    store
        .create_pod(CreatePodInput {
            project,
            pod: second_pod,
            name: "Review".to_owned(),
            actor: Actor::Seat(seat),
        })
        .unwrap();
    store
        .create_pod(CreatePodInput {
            project: other_project,
            pod: foreign_pod,
            name: "Foreign".to_owned(),
            actor: Actor::Seat(other_seat),
        })
        .unwrap();

    let assignment = SetSeatPodInput {
        project,
        seat,
        pod: Some(first_pod),
        actor: Actor::Seat(seat),
    };
    store.set_seat_pod(assignment).unwrap();
    let roster_before = store.project_roster(project, 10).unwrap();
    store.set_seat_pod(assignment).unwrap();
    assert_eq!(store.project_roster(project, 10).unwrap(), roster_before);
    assert_eq!(
        store.project_roster(project, 10).unwrap().seats[0].pod,
        Some(first_pod)
    );
    store
        .set_seat_pod(SetSeatPodInput {
            project,
            seat,
            pod: Some(second_pod),
            actor: Actor::Seat(seat),
        })
        .unwrap();
    assert_eq!(
        store.project_roster(project, 10).unwrap().seats[0].pod,
        Some(second_pod)
    );
    store
        .set_seat_pod(SetSeatPodInput {
            project,
            seat,
            pod: None,
            actor: Actor::Seat(seat),
        })
        .unwrap();
    let before_refusals = store.project_roster(project, 10).unwrap();
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            project,
            seat,
            pod: Some(foreign_pod),
            actor: Actor::Seat(seat),
        }),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NotFound
        )))
    ));
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            project,
            seat: other_seat,
            pod: Some(first_pod),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            project,
            seat,
            pod: Some(first_pod),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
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
#[expect(
    clippy::too_many_lines,
    reason = "One Store lifecycle test protects rename atomicity, no-op behavior, project scope, and run ownership."
)]
fn pod_rename_is_project_scoped_and_domain_noop_safe() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let (project, seat) =
        create_project_with_seat(&store, directory.path(), "Team project", "Lead", "lead");
    let (other_project, other_seat) =
        create_project_with_seat(&store, directory.path(), "Other project", "Other", "worker");
    let pod = create_test_pod(&store, project, seat, "Core");
    let _duplicate_name_pod = create_test_pod(&store, project, seat, "Review");
    let foreign_pod = create_test_pod(&store, other_project, other_seat, "Foreign");
    let task = hull_core::TaskId::new();
    store
        .create_task(project, task, "Manage the team", seat)
        .unwrap();
    let run = RunId::new();
    store
        .begin_run(&crate::NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();

    let rename = RenamePodInput {
        project,
        pod,
        name: "Platform".to_owned(),
        actor: Actor::Seat(seat),
    };
    store
        .rename_pod_for_run_owner(rename.clone(), run, seat)
        .unwrap();
    store
        .rename_pod_for_run_owner(rename.clone(), run, seat)
        .unwrap();
    assert!(matches!(
        store.rename_pod_for_run_owner(
            RenamePodInput {
                name: "Review".to_owned(),
                ..rename.clone()
            },
            run,
            seat
        ),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NameAlreadyExists
        )))
    ));
    assert!(matches!(
        store.rename_pod_for_run_owner(
            RenamePodInput {
                name: "  \n".to_owned(),
                ..rename.clone()
            },
            run,
            seat
        ),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::InvalidName
        )))
    ));
    assert!(matches!(
        store.rename_pod_for_run_owner(
            RenamePodInput {
                project,
                pod: foreign_pod,
                name: "Moved across projects".to_owned(),
                actor: Actor::Seat(seat),
            },
            run,
            seat
        ),
        Err(StoreError::Team(crate::TeamErrorKind::Pod(
            crate::PodErrorKind::NotFound
        )))
    ));
    assert!(matches!(
        store.rename_pod_for_run_owner(
            RenamePodInput {
                actor: Actor::Seat(other_seat),
                ..rename.clone()
            },
            run,
            seat
        ),
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    ));

    store.rename_pod_for_run_owner(rename, run, seat).unwrap();
    let roster = store.project_roster(project, 10).unwrap();
    assert_eq!(
        roster
            .pods
            .iter()
            .find(|record| record.id == pod)
            .unwrap()
            .name,
        "Platform"
    );

    drop(store);
    let reopened = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    assert_eq!(
        reopened
            .project_roster(project, 10)
            .unwrap()
            .pods
            .iter()
            .find(|record| record.id == pod)
            .unwrap()
            .name,
        "Platform"
    );
}

#[test]
fn seat_rename_is_project_scoped_and_domain_noop_safe() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let (project, lead) =
        create_project_with_seat(&store, directory.path(), "Team project", "Lead", "lead");
    let (other_project, other_seat) =
        create_project_with_seat(&store, directory.path(), "Other project", "Other", "worker");
    let rename = RenameSeatInput {
        project,
        seat: lead,
        name: "Team Lead".to_owned(),
        actor: Actor::Seat(lead),
    };

    store.rename_seat(rename.clone()).unwrap();
    store.rename_seat(rename.clone()).unwrap();
    assert!(matches!(
        store.rename_seat(RenameSeatInput {
            name: " \n".to_owned(),
            ..rename.clone()
        }),
        Err(StoreError::Team(crate::TeamErrorKind::InvalidSeatInput(
            crate::SeatInputKind::Name
        )))
    ));
    assert!(matches!(
        store.rename_seat(RenameSeatInput {
            seat: other_seat,
            ..rename.clone()
        }),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));
    assert!(matches!(
        store.rename_seat(RenameSeatInput {
            actor: Actor::Seat(other_seat),
            ..rename.clone()
        }),
        Err(StoreError::Team(crate::TeamErrorKind::SeatNotFound))
    ));

    let record = store
        .project_roster(project, 10)
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.id == lead)
        .unwrap();
    assert_eq!(record.name, "Team Lead");

    drop(store);
    let reopened = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let reopened_roster = reopened.project_roster(project, 10).unwrap();
    assert_eq!(
        reopened_roster
            .seats
            .iter()
            .find(|record| record.id == lead)
            .unwrap()
            .name,
        "Team Lead"
    );
    let other_roster = reopened.project_roster(other_project, 10).unwrap();
    assert_eq!(
        other_roster
            .seats
            .iter()
            .find(|record| record.id == other_seat)
            .unwrap()
            .name,
        "Other"
    );
}

mod lead;
