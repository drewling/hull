use hull_core::{ProjectId, SeatId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

#[test]
fn archive_retry_rejects_a_changed_persisted_state() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(project, "Project", directory.path())
        .unwrap();

    assert!(store.set_project_archived_if(project, None, true).unwrap());
    let archived_at = store.list_projects(0, 10).unwrap().projects[0].archived_at;
    assert!(archived_at.is_some());
    assert!(!store.set_project_archived_if(project, None, true).unwrap());
    assert!(
        store
            .set_project_archived_if(project, archived_at, false)
            .unwrap()
    );
    assert!(
        !store
            .set_project_archived_if(project, archived_at, false)
            .unwrap()
    );
    assert!(
        store.list_projects(0, 10).unwrap().projects[0]
            .archived_at
            .is_none()
    );
}

#[test]
fn project_list_entries_reject_a_lead_from_another_project() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let store = Store::open(&database).unwrap();
    let target = ProjectId::new();
    let owner = ProjectId::new();
    store
        .create_project(target, "Target", &directory.path().join("target"))
        .unwrap();
    store
        .create_project(owner, "Owner", &directory.path().join("owner"))
        .unwrap();
    let lead = SeatId::new();
    store.ensure_project_lead(owner, lead, None).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE projects SET lead_state='designated',lead_seat_id=?1 WHERE id=?2",
            rusqlite::params![lead.to_string(), target.to_string()],
        )
        .unwrap();
    drop(connection);

    let reopened = Store::open(&database).unwrap();
    assert!(matches!(
        reopened.list_project_entries(0, 10),
        Err(StoreError::Team(hull_store::TeamErrorKind::ProjectLead(
            hull_store::ProjectLeadErrorKind::InvalidDesignation
        )))
    ));
}

/// Two seats with one symbol look the same in the sidebar.
#[test]
fn a_project_refuses_a_second_seat_with_the_same_icon() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(project, "Project", directory.path())
        .unwrap();
    let create = |seat, name: &str| {
        store.create_seat_configured(hull_core::CreateSeatInput {
            project,
            seat,
            name: name.into(),
            role: "worker".into(),
            icon: Some("palette".into()),
            role_prompt: None,
            actor: hull_core::Actor::User,
            initial_model: None,
            checkout: None,
            first_brief: None,
        })
    };
    let designer = SeatId::new();
    create(designer, "Product Designer").unwrap();
    assert!(matches!(
        create(SeatId::new(), "Studio Principal"),
        Err(StoreError::Team(
            hull_store::TeamErrorKind::SeatIconTaken(taken)
        )) if taken == designer
    ));
}
