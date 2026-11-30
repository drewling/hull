use hull_core::{ProjectId, SeatId};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("store should open")
}

#[test]
fn project_and_seat_roster_persists_after_reopen() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();

    let store = Store::open(&database).unwrap();
    store
        .create_project(project, "Hull", std::path::Path::new("/project"))
        .unwrap();
    store
        .create_seat(project, seat, "Builder", "implementer")
        .unwrap();
    let initial = store.project_roster(project, 10).unwrap();
    assert_eq!(initial.project.id, project);
    assert_eq!(initial.project.name, "Hull");
    assert_eq!(initial.seats.len(), 1);
    assert_eq!(initial.seats[0].id, seat);
    assert_eq!(initial.seats[0].project, project);
    assert_eq!(initial.seats[0].name, "Builder");
    assert_eq!(initial.seats[0].role, "implementer");
    assert!(initial.seats[0].created_at <= hull_core::Timestamp::now());
    drop(store);

    let reopened = Store::open(&database).unwrap();
    let roster = reopened.project_roster(project, 10).unwrap();
    assert_eq!(roster, initial);
}

#[test]
fn roster_rejects_invalid_role_and_missing_project_without_seats() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    let root = directory.path().join(format!("project-{project}"));
    std::fs::create_dir_all(&root).unwrap();
    store.create_project(project, "Hull", &root).unwrap();

    let seat = SeatId::new();
    store
        .create_seat(project, seat, "Builder", "implementer")
        .unwrap();
    assert!(
        store
            .create_seat(project, SeatId::new(), "Invalid", "  ")
            .is_err()
    );
    assert!(matches!(
        store.create_seat(project, SeatId::new(), "Invalid", &"r".repeat(129)),
        Err(StoreError::Team(
            hull_store::TeamErrorKind::InvalidSeatInput(hull_store::SeatInputKind::Role)
        ))
    ));
    assert!(matches!(
        store.create_seat(project, SeatId::new(), "Invalid", "bad\nrole"),
        Err(StoreError::Team(
            hull_store::TeamErrorKind::InvalidSeatInput(hull_store::SeatInputKind::Role)
        ))
    ));
    assert!(matches!(
        store.create_seat(ProjectId::new(), SeatId::new(), "Orphan", "implementer"),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    let other_project = ProjectId::new();
    let other_root = directory.path().join(format!("project-{other_project}"));
    std::fs::create_dir_all(&other_root).unwrap();
    store
        .create_project(other_project, "Other", &other_root)
        .unwrap();
    assert!(matches!(
        store.create_seat(other_project, seat, "Wrong project", "implementer"),
        Err(StoreError::Command(hull_store::CommandErrorKind::Conflict(
            "seat already exists"
        )))
    ));
    assert!(
        store
            .project_roster(other_project, 10)
            .unwrap()
            .seats
            .is_empty()
    );
    let roster = store.project_roster(project, 10).unwrap();
    assert_eq!(roster.seats.len(), 1);
    assert_eq!(roster.seats[0].id, seat);
}

#[test]
fn roster_read_is_bounded_and_has_deterministic_order() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(project, "Hull", std::path::Path::new("/project"))
        .unwrap();
    for index in 0..3 {
        store
            .create_seat(project, SeatId::new(), &format!("Seat {index}"), "worker")
            .unwrap();
    }
    let page = store.project_roster(project, 2).unwrap();
    assert_eq!(page.seats.len(), 2);
    assert!(page.has_more);
    assert!(
        page.seats
            .windows(2)
            .all(|pair| { (pair[0].created_at, pair[0].id) <= (pair[1].created_at, pair[1].id) })
    );
    assert!(store.project_roster(project, 0).is_err());
    assert!(store.project_roster(project, 501).is_err());
    assert!(matches!(
        store.project_roster(ProjectId::new(), 1),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
}

#[test]
fn roster_pages_cover_every_seat_once() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = ProjectId::new();
    store
        .create_project(project, "Hull", std::path::Path::new("/project"))
        .unwrap();
    for index in 0..501 {
        store
            .create_seat(project, SeatId::new(), &format!("Seat {index}"), "worker")
            .unwrap();
    }

    assert!(matches!(
        store.project_seat_page(project, None, 0),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
    let first = store.project_seat_page(project, None, 500).unwrap();
    assert_eq!(first.seats.len(), 500);
    let cursor = first
        .next_cursor
        .clone()
        .expect("501st seat has another page");
    let other_project = ProjectId::new();
    store
        .create_project(other_project, "Other", std::path::Path::new("/other"))
        .unwrap();
    assert!(matches!(
        store.project_seat_page(other_project, Some(&cursor), 500),
        Err(StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
    ));
    let second = store
        .project_seat_page(project, Some(&cursor), 500)
        .unwrap();
    assert_eq!(second.seats.len(), 1);
    assert!(second.next_cursor.is_none());
    let all_seats = first
        .seats
        .iter()
        .chain(&second.seats)
        .map(|seat| seat.id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(all_seats.len(), 501);
}

#[test]
fn project_list_persists_roots_and_mutations() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let root_a = directory.path().join("workspace-a");
    let root_b = directory.path().join("workspace-b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();
    let first = ProjectId::new();
    let second = ProjectId::new();
    let third = ProjectId::new();
    let store = Store::open(&database).unwrap();
    store.create_project(first, "First", &root_a).unwrap();
    store.create_project(second, "Second", &root_b).unwrap();
    store
        .create_project(third, "Third", std::path::Path::new("/project"))
        .unwrap();

    store.rename_project(first, "\n  Renamed  \t").unwrap();
    assert!(matches!(
        store.rename_project(first, "bad\nname"),
        Err(StoreError::Project(
            hull_store::ProjectErrorKind::InvalidName
        ))
    ));
    store.set_project_archived(second, true).unwrap();

    let page = store.list_projects(0, 2).unwrap();
    assert_eq!(page.projects.len(), 2);
    assert_eq!(page.projects[0].id, first);
    assert_eq!(page.projects[0].name, "Renamed");
    assert_eq!(page.projects[0].root, root_a);
    assert_eq!(page.projects[1].id, third);
    assert_eq!(page.next_offset, Some(2));
    let tail = store.list_projects(2, 2).unwrap();
    assert_eq!(tail.projects.len(), 1);
    assert_eq!(tail.projects[0].id, second);
    assert!(tail.projects[0].archived_at.is_some());
    assert_eq!(tail.next_offset, None);
    drop(store);

    // A previously saved custom order remains readable even without a reorder command.
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE projects SET sort_order=CASE id WHEN ?1 THEN 20 WHEN ?2 THEN 0 ELSE sort_order END WHERE id IN (?1,?2)",
            rusqlite::params![first.to_string(), third.to_string()],
        )
        .unwrap();
    drop(connection);
    let reopened = Store::open(&database).unwrap();
    let persisted = reopened.list_projects(0, 10).unwrap();
    assert_eq!(persisted.projects[0].id, third);
    assert_eq!(persisted.projects[1].id, first);
    assert_eq!(persisted.projects[1].root, root_a);
    assert_eq!(persisted.projects[2].id, second);
    assert!(persisted.projects[2].archived_at.is_some());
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
fn project_list_entries_include_leads_and_preserve_archived_page_order() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let alpha = ProjectId::new();
    let beta = ProjectId::new();
    let archived = ProjectId::new();
    for (project, name) in [(alpha, "Alpha"), (beta, "Beta"), (archived, "Archived")] {
        store
            .create_project(project, name, &directory.path().join(name))
            .unwrap();
    }
    let lead = SeatId::new();
    store.ensure_project_lead(alpha, lead, None).unwrap();
    store.set_project_archived(archived, true).unwrap();

    let first = store.list_project_entries(0, 2).unwrap();
    assert_eq!(
        first
            .entries
            .iter()
            .map(|entry| entry.project.id)
            .collect::<Vec<_>>(),
        [alpha, beta]
    );
    assert_eq!(first.entries[0].lead_seat, Some(lead));
    assert_eq!(first.entries[0].lead_seat_name.as_deref(), Some("Lead"));
    assert_eq!(first.entries[1].lead_seat, None);
    assert_eq!(first.next_offset, Some(2));

    let second = store.list_project_entries(2, 2).unwrap();
    assert_eq!(second.entries[0].project.id, archived);
    assert!(second.entries[0].project.archived_at.is_some());
    assert_eq!(second.entries[0].lead_seat, None);
    assert_eq!(second.next_offset, None);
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

#[test]
fn host_run_can_list_projects_and_read_an_explicit_project_roster() {
    let (directory, store, _connection, _source_project, owner) =
        super::project_free_lead_fixture();
    let project = ProjectId::new();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    store.create_project(project, "Target", &root).unwrap();
    let target_seat = SeatId::new();
    store
        .create_seat(project, target_seat, "Target seat", "worker")
        .unwrap();
    let run = hull_core::RunId::new();
    store
        .begin_run(&hull_store::NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat: owner,
            route_id: "route".to_owned(),
            model: "model".to_owned(),
        })
        .unwrap();

    let projects = store
        .list_project_entries_for_run_owner(run, owner, 0, 10)
        .unwrap();
    assert!(
        projects
            .entries
            .iter()
            .any(|entry| entry.project.id == project)
    );
    assert!(matches!(
        store.list_project_entries_for_run_owner(run, SeatId::new(), 0, 10),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    let seats = store
        .active_project_seat_page_for_run_owner((run, owner), project, None, 10)
        .unwrap();
    assert_eq!(seats.seats.len(), 1);
    assert_eq!(seats.seats[0].id, target_seat);
    assert!(matches!(
        store.active_project_seat_page_for_run_owner((run, SeatId::new()), project, None, 10),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    store.set_project_archived(project, true).unwrap();
    assert!(matches!(
        store.active_project_seat_page_for_run_owner((run, owner), project, None, 10),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
}
