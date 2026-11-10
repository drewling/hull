use hull_core::{CommandId, ProjectId, SeatId, Timestamp};
use hull_store::{Store, StoreError};
use tempfile::TempDir;

fn open_store(directory: &TempDir) -> Store {
    Store::open(directory.path().join("hull.sqlite3")).expect("Store opens")
}

fn ensure_test_seat(store: &Store, project: ProjectId, seat: SeatId) -> Result<(), StoreError> {
    let snapshot = store.seat_view_snapshot(project, 500)?;
    if !snapshot.seats.iter().any(|view| view.seat == seat) {
        store.create_seat(CommandId::new(), project, seat, "Test worker", "worker")?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn test_set_seat_lifecycle(
    store: &Store,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    state: hull_core::SeatLifecycleState,
    last_activity_utc: Timestamp,
    source_revision: hull_core::SourceRevision,
) -> Result<(), StoreError> {
    let snapshot = store.startup_snapshot(project, 500)?;
    store.set_seat_lifecycle_checked(
        command_id,
        project,
        seat,
        expected_revision,
        state,
        last_activity_utc,
        source_revision,
        hull_store::LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            now: Timestamp::now(),
        },
    )
}

#[test]
fn project_list_snapshot_reflects_cross_project_updates() {
    let directory = TempDir::new().unwrap();
    let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
    let first = ProjectId::new();
    let second = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            first,
            "First",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_project(
            CommandId::new(),
            second,
            "Second",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let baseline = store.project_list_snapshot(0, 10).unwrap();
    assert_eq!(baseline.page.projects.len(), 2);

    let third = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            third,
            "Third",
            std::path::Path::new("/project"),
        )
        .unwrap();
    store
        .create_seat(
            CommandId::new(),
            first,
            SeatId::new(),
            "Builder",
            "implementer",
        )
        .unwrap();
    store
        .rename_project(CommandId::new(), second, "Renamed")
        .unwrap();
    store
        .set_project_archived(CommandId::new(), first, true)
        .unwrap();
    store
        .reorder_project(CommandId::new(), second, None)
        .unwrap();

    let changes = store
        .project_list_changes_after(baseline.cursor, 2)
        .unwrap();
    assert_eq!(changes.changed_projects, vec![third]);
    assert_eq!(changes.changed_seat_name_projects, vec![first]);
    assert!(changes.has_more);
    let fourth = ProjectId::new();
    store
        .create_project(
            CommandId::new(),
            fourth,
            "Beyond captured horizon",
            std::path::Path::new("/project"),
        )
        .unwrap();
    let second_page = store
        .project_list_changes_through(changes.next_cursor, changes.high_water, 2)
        .unwrap();
    assert_eq!(second_page.changed_projects, vec![second, first]);
    assert!(second_page.has_more);
    let final_page = store
        .project_list_changes_through(second_page.next_cursor, changes.high_water, 2)
        .unwrap();
    assert_eq!(final_page.changed_projects, vec![second]);
    assert!(!final_page.has_more);
    assert_eq!(final_page.next_cursor, changes.high_water);
    let later_page = store
        .project_list_changes_after(final_page.next_cursor, 2)
        .unwrap();
    assert_eq!(later_page.changed_projects, vec![fourth]);

    let current = store.project_list_snapshot(0, 10).unwrap();
    let project_named = |id| {
        current
            .page
            .projects
            .iter()
            .find(|project| project.id == id)
            .unwrap()
    };
    assert_eq!(project_named(third).name, "Third");
    assert_eq!(project_named(second).name, "Renamed");
    assert_eq!(project_named(second).archived_at, None);
    assert!(project_named(first).archived_at.is_some());
}

#[path = "away.rs"]
mod away;
#[path = "briefing_authorization.rs"]
mod briefing_authorization;
#[path = "decisions.rs"]
mod decisions;
#[path = "project_roster.rs"]
mod project_roster;
#[path = "project_tree.rs"]
mod project_tree;
#[path = "restart_recovery.rs"]
mod restart_recovery;
#[path = "seat_lifecycle.rs"]
mod seat_lifecycle;
#[path = "seat_start.rs"]
mod seat_start;
#[path = "seat_todo.rs"]
mod seat_todo;
#[path = "seat_view_acceptance.rs"]
mod seat_view_acceptance;
#[path = "transaction_replay.rs"]
mod transaction_replay;
#[path = "transactions.rs"]
mod transactions;
#[path = "user_model.rs"]
mod user_model;
#[path = "workflows.rs"]
mod workflows;
