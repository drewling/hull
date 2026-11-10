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
