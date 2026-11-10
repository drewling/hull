use super::*;

#[test]
fn completed_work_can_be_user_accepted_after_reopen() {
    let directory = TempDir::new().unwrap();
    let path = database(&directory);
    let store = Store::open(&path).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let (task, item) = create_work(&store, project, owner);
    let evidence = artifact("evidence/result.txt", b"verified result");
    store
        .complete_work_with_evidence(
            CommandId::new(),
            task,
            item,
            1,
            owner,
            vec![evidence.clone()],
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert!(
        reopened
            .accept_work(
                CommandId::new(),
                task,
                Actor::Seat(owner),
                2,
                vec![evidence.clone()]
            )
            .is_err()
    );
    assert!(
        reopened
            .work_snapshot(project, task, 10)
            .unwrap()
            .acceptance
            .is_none()
    );
    reopened
        .accept_work(CommandId::new(), task, Actor::User, 2, vec![evidence])
        .unwrap();
    assert_eq!(
        reopened
            .work_snapshot(project, task, 10)
            .unwrap()
            .acceptance
            .unwrap()
            .actor,
        Actor::User
    );
}

#[test]
fn handoff_rejects_foreign_project_seat_without_mutation() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(database(&directory)).unwrap();
    let (project, owner) = create_project_and_owner(&store);
    let other_project = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            other_project,
            "Other project",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let foreign_owner = SeatId::new();
    store
        .create_seat(
            CommandId::new(),
            other_project,
            foreign_owner,
            "Foreign",
            "worker",
        )
        .unwrap();
    let (mission, slice) = create_mission_and_slice(&store, project);
    let (task, item) = create_scoped_work(&store, project, mission, slice, owner);
    let before = store.work_snapshot(project, task, 10).unwrap();
    assert!(matches!(
        store.handoff(
            CommandId::new(),
            task,
            item,
            QueueItemId::new(),
            owner,
            foreign_owner,
            owner
        ),
        Err(StoreError::SeatNotFound)
    ));
    assert_eq!(store.work_snapshot(project, task, 10).unwrap(), before);
    assert_eq!(
        store.pending_wakes(project).unwrap(),
        [] as [hull_store::WakeIntent; 0]
    );
}
