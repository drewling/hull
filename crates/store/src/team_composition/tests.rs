use super::*;
use crate::CreateMissionInput;
use crate::CreateSliceInput;

fn create_project_with_seat(
    store: &Store,
    project_name: &str,
    seat_name: &str,
    role: &str,
) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(CommandId::new(), project, project_name)
        .unwrap();
    store
        .create_seat(CommandId::new(), project, seat, seat_name, role)
        .unwrap();
    (project, seat)
}

fn create_test_pod(store: &Store, project: ProjectId, seat: SeatId, name: &str) -> PodId {
    let pod = PodId::new();
    store
        .create_pod(CreatePodInput {
            command_id: CommandId::new(),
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
            command_id: CommandId::new(),
            project,
            mission,
            name: name.to_owned(),
            goal: None,
            done_condition: None,
        })
        .unwrap();
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One Store lifecycle test protects membership transitions, scope rejection, and reopen persistence as a connected contract."
)]
fn pod_membership_commands_persist_project_local_assignments() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("team-composition.sqlite3");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let other_project = ProjectId::new();
    store
        .create_project(CommandId::new(), project, "Team project")
        .unwrap();
    store
        .create_project(CommandId::new(), other_project, "Other project")
        .unwrap();
    let seat = SeatId::new();
    let other_seat = SeatId::new();
    store
        .create_seat(CommandId::new(), project, seat, "Builder", "builder")
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            other_project,
            other_seat,
            "Other",
            "builder",
        )
        .unwrap();

    let first_pod = PodId::new();
    let second_pod = PodId::new();
    let foreign_pod = PodId::new();
    let create_first = CreatePodInput {
        command_id: CommandId::new(),
        project,
        pod: first_pod,
        name: "Core".to_owned(),
        actor: Actor::Seat(seat),
    };
    store.create_pod(create_first.clone()).unwrap();
    assert!(matches!(
        store.create_pod(create_first),
        Err(StoreError::PodAlreadyExists)
    ));
    assert!(matches!(
        store.create_pod(CreatePodInput {
            command_id: CommandId::new(),
            project,
            pod: PodId::new(),
            name: "Foreign actor attempt".to_owned(),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::SeatNotFound)
    ));
    store
        .create_pod(CreatePodInput {
            command_id: CommandId::new(),
            project,
            pod: second_pod,
            name: "Review".to_owned(),
            actor: Actor::Seat(seat),
        })
        .unwrap();
    store
        .create_pod(CreatePodInput {
            command_id: CommandId::new(),
            project: other_project,
            pod: foreign_pod,
            name: "Foreign".to_owned(),
            actor: Actor::Seat(other_seat),
        })
        .unwrap();

    let assign_command = CommandId::new();
    let assignment = SetSeatPodInput {
        command_id: assign_command,
        project,
        seat,
        pod: Some(first_pod),
        actor: Actor::Seat(seat),
    };
    store.set_seat_pod(assignment).unwrap();
    let event_count_before = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events
        .len();
    store
        .set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
            ..assignment
        })
        .unwrap();
    let event_count_after = store
        .events_after(project, hull_core::EventCursor::ZERO, 100)
        .unwrap()
        .events
        .len();
    assert_eq!(event_count_after, event_count_before);
    assert_eq!(
        store.project_roster(project, 10).unwrap().seats[0].pod,
        Some(first_pod)
    );
    store
        .set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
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
            command_id: CommandId::new(),
            project,
            seat,
            pod: None,
            actor: Actor::Seat(seat),
        })
        .unwrap();
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
            project,
            seat,
            pod: Some(foreign_pod),
            actor: Actor::Seat(seat),
        }),
        Err(StoreError::PodNotFound)
    ));
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
            project,
            seat: other_seat,
            pod: Some(first_pod),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        store.set_seat_pod(SetSeatPodInput {
            command_id: CommandId::new(),
            project,
            seat,
            pod: Some(first_pod),
            actor: Actor::Seat(other_seat),
        }),
        Err(StoreError::SeatNotFound)
    ));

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
#[allow(
    clippy::too_many_lines,
    reason = "One Store lifecycle test protects rename atomicity, domain no-op behavior, project scope, and the emitted event contract."
)]
fn lead_pod_rename_is_project_scoped_and_domain_noop_safe() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let (project, seat) = create_project_with_seat(&store, "Team project", "Lead", "lead");
    store
        .ensure_project_lead(CommandId::new(), project, seat)
        .unwrap();
    let authority = lead::lead_run_authority(&store, project, seat);
    let rename_pod = |input| store.rename_pod_for_lead(input, authority.run, seat);
    let (other_project, other_seat) =
        create_project_with_seat(&store, "Other project", "Other", "worker");
    let pod = create_test_pod(&store, project, seat, "Core");
    let _duplicate_name_pod = create_test_pod(&store, project, seat, "Review");
    let foreign_pod = create_test_pod(&store, other_project, other_seat, "Foreign");

    let command_id = CommandId::new();
    let rename = RenamePodInput {
        command_id,
        project,
        pod,
        name: "Platform".to_owned(),
        actor: Actor::Seat(seat),
    };
    let receipt = rename_pod(rename.clone()).unwrap();
    assert!(receipt.first_cursor.is_some());
    assert_eq!(receipt.last_cursor, receipt.first_cursor);
    let no_op = rename_pod(RenamePodInput {
        command_id: CommandId::new(),
        ..rename.clone()
    })
    .unwrap();
    assert!(no_op.first_cursor.is_none());
    assert!(matches!(
        rename_pod(RenamePodInput {
            command_id: CommandId::new(),
            name: "Review".to_owned(),
            ..rename.clone()
        }),
        Err(StoreError::PodNameAlreadyExists)
    ));
    assert!(matches!(
        rename_pod(RenamePodInput {
            command_id: CommandId::new(),
            name: "  \n".to_owned(),
            ..rename.clone()
        }),
        Err(StoreError::InvalidPodName)
    ));
    assert!(matches!(
        rename_pod(RenamePodInput {
            command_id: CommandId::new(),
            project,
            pod: foreign_pod,
            name: "Moved across projects".to_owned(),
            actor: Actor::Seat(seat),
        }),
        Err(StoreError::PodNotFound)
    ));
    assert!(matches!(
        rename_pod(RenamePodInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(other_seat),
            ..rename.clone()
        }),
        Err(StoreError::ProjectLeadUnavailable)
    ));

    let no_op = rename_pod(RenamePodInput {
        command_id: CommandId::new(),
        ..rename
    })
    .unwrap();
    assert_eq!(no_op.first_cursor, None);
    assert_eq!(no_op.last_cursor, None);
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

    let events = store
        .events_after(project, hull_core::EventCursor::ZERO, 20)
        .unwrap();
    let rename_events: Vec<_> = events
        .events
        .iter()
        .filter(|event| {
            event.aggregate == AggregateId::Pod(pod)
                && matches!(
                    &event.event,
                    DomainEvent::PodRenamed { pod: event_pod, name }
                        if *event_pod == pod && name == "Platform"
                )
        })
        .collect();
    assert_eq!(rename_events.len(), 1);
    assert_eq!(rename_events[0].aggregate_version, 2);
    assert_eq!(rename_events[0].correlation, command_id);
    assert_eq!(rename_events[0].actor, Actor::Seat(seat));
    assert_eq!(
        rename_events[0]
            .scope
            .project_scope()
            .map(hull_core::Scope::project),
        Some(project)
    );

    drop(rename_pod);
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
fn lead_seat_rename_is_project_scoped_and_domain_noop_safe() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("team-composition.sqlite3")).unwrap();
    let (project, lead) = create_project_with_seat(&store, "Team project", "Lead", "lead");
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    let authority = lead::lead_run_authority(&store, project, lead);
    let rename_seat = |input| store.rename_seat_for_lead(input, authority.run, lead);
    let (other_project, other_seat) =
        create_project_with_seat(&store, "Other project", "Other", "worker");
    let command_id = CommandId::new();
    let rename = RenameSeatInput {
        command_id,
        project,
        seat: lead,
        name: "Team Lead".to_owned(),
        actor: Actor::Seat(lead),
    };

    let receipt = rename_seat(rename.clone()).unwrap();
    assert!(receipt.first_cursor.is_some());
    let no_op = rename_seat(RenameSeatInput {
        command_id: CommandId::new(),
        ..rename.clone()
    })
    .unwrap();
    assert!(no_op.first_cursor.is_none());
    assert!(matches!(
        rename_seat(RenameSeatInput {
            command_id: CommandId::new(),
            name: " \n".to_owned(),
            ..rename.clone()
        }),
        Err(StoreError::InvalidSeatName)
    ));
    assert!(matches!(
        rename_seat(RenameSeatInput {
            command_id: CommandId::new(),
            seat: other_seat,
            ..rename.clone()
        }),
        Err(StoreError::SeatNotFound)
    ));
    assert!(matches!(
        rename_seat(RenameSeatInput {
            command_id: CommandId::new(),
            actor: Actor::Seat(other_seat),
            ..rename.clone()
        }),
        Err(StoreError::ProjectLeadUnavailable)
    ));

    let record = store
        .project_roster(project, 10)
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.id == lead)
        .unwrap();
    assert_eq!(record.name, "Team Lead");

    let events = store
        .events_after(project, hull_core::EventCursor::ZERO, 20)
        .unwrap();
    let renamed: Vec<_> = events
        .events
        .iter()
        .filter(|event| matches!(&event.event, DomainEvent::SeatRenamed { seat, name } if *seat == lead && name == "Team Lead"))
        .collect();
    assert_eq!(renamed.len(), 1);
    let renamed = renamed[0];
    assert_eq!(renamed.aggregate, AggregateId::Seat(lead));
    assert_eq!(renamed.aggregate_version, 2);
    assert_eq!(renamed.correlation, command_id);
    assert_eq!(renamed.actor, Actor::Seat(lead));

    drop(rename_seat);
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
