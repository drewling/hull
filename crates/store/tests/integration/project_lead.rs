use hull_core::{ProjectId, ProjectLeadState, RunId, SeatId};
use hull_store::{NewRun, Store, StoreError};

fn live_run_fixture() -> (tempfile::TempDir, Store, ProjectId, SeatId, RunId) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    let owner = SeatId::new();
    let task = hull_core::TaskId::new();
    let run = hull_core::RunId::new();
    store
        .create_project(project, "Project", directory.path())
        .unwrap();
    store
        .create_seat(project, owner, "Worker", "worker")
        .unwrap();
    store.create_task(project, task, "Work", owner).unwrap();
    store
        .begin_run(&NewRun {
            id: run,
            target: hull_core::RunTarget::Project { project, task },
            seat: owner,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    (directory, store, project, owner, run)
}

#[test]
fn stale_lead_transfer_preserves_current_designation() {
    let (_directory, store, project, next_lead, _) = live_run_fixture();
    let lead = SeatId::new();
    store.ensure_project_lead(project, lead, None).unwrap();
    assert!(matches!(
        store.transfer_project_lead(project, SeatId::new(), next_lead),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().seat,
        Some(lead)
    );
}

#[test]
fn stopped_run_cannot_provision_after_an_earlier_valid_read() {
    let (_directory, store, project, owner, run) = live_run_fixture();
    store
        .list_project_entries_for_run_owner(run, owner, 0, 10)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, owner)),
        Err(StoreError::InvalidTransition)
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );
}

#[test]
fn stopped_host_run_cannot_provision_a_lead() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("store.sqlite")).unwrap();
    let project = ProjectId::new();
    store
        .create_project(project, "Project", directory.path())
        .unwrap();
    let owner = store.hull_seat_id();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: hull_core::RunTarget::Host,
            seat: owner,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, owner)),
        Err(StoreError::WrongOwner)
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );
}

#[test]
fn wrong_run_owner_cannot_provision_a_lead() {
    let (_directory, store, project, _owner, run) = live_run_fixture();
    let before = store.project_roster(project, 10).unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, SeatId::new())),
        Err(StoreError::WrongOwner)
    ));
    assert_eq!(store.project_roster(project, 10).unwrap(), before);
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );
}

#[test]
fn active_run_cannot_provision_a_lead_in_an_archived_project() {
    let (directory, store, _source, owner, run) = live_run_fixture();
    let project = ProjectId::new();
    let root = directory.path().join("target");
    std::fs::create_dir(&root).unwrap();
    store.create_project(project, "Target", &root).unwrap();
    store.set_project_archived(project, true).unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, owner)),
        Err(StoreError::ProjectNotFound)
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );
}

#[test]
fn old_revoked_state_is_read_as_uninitialized_and_can_be_provisioned() {
    let (directory, store, project, owner, run) = live_run_fixture();
    rusqlite::Connection::open(directory.path().join("store.sqlite"))
        .unwrap()
        .execute(
            "UPDATE projects SET lead_state='revoked' WHERE id=?1",
            [project.to_string()],
        )
        .unwrap();
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );
    let entries = store.list_project_entries(0, 10).unwrap();
    assert_eq!(
        entries
            .entries
            .iter()
            .find(|entry| entry.project.id == project)
            .and_then(|entry| entry.lead_seat),
        None
    );

    let lead = SeatId::new();
    let provision = store
        .ensure_project_lead_for_run_owner(project, lead, None, (run, owner))
        .unwrap();
    assert!(provision.created);
    assert_eq!(provision.designation.seat, Some(lead));
    assert_eq!(
        store.project_lead_designation(project).unwrap().seat,
        Some(lead)
    );
}

#[test]
fn live_run_provisions_or_reuses_the_designated_lead() {
    let (_directory, store, project, owner, run) = live_run_fixture();
    let lead = SeatId::new();
    let first = store
        .ensure_project_lead_for_run_owner(project, lead, None, (run, owner))
        .unwrap();
    let again = store
        .ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, owner))
        .unwrap();
    assert!(first.created);
    assert!(!again.created);
    assert_eq!(first.designation.seat, Some(lead));
    assert_eq!(again.designation, first.designation);
}
