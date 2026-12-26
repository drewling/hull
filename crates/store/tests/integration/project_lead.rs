use hull_core::{ProjectId, ProjectLeadState, RunId, SeatId};
use hull_store::{Store, StoreError};

fn live_run_fixture() -> (tempfile::TempDir, Store, ProjectId, SeatId, RunId) {
    let (directory, store, project, owner) = crate::team();
    let run = crate::start_work(&store, project, owner).1;
    (directory, store, project, owner, run)
}

#[test]
fn lead_transitions_reject_invalid_owner_run_target_and_revision() {
    let (directory, store, project, owner, run) = live_run_fixture();
    let before = store.project_roster(project, 10).unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, SeatId::new())),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    assert_eq!(store.project_roster(project, 10).unwrap(), before);
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );

    store
        .list_project_entries_for_run_owner(run, owner, 0, 10)
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, owner, None)
        .unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (run, owner)),
        Err(StoreError::Run(hull_store::RunErrorKind::InvalidTransition))
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );

    let host = store.hull_seat_id();
    let host_run = RunId::new();
    crate::begin_run(&store, host_run, hull_core::RunTarget::Host, host);
    store
        .finish_run(host_run, hull_core::RunState::Completed, host, None)
        .unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(project, SeatId::new(), None, (host_run, host)),
        Err(StoreError::Work(hull_store::WorkErrorKind::WrongOwner))
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().state,
        ProjectLeadState::Uninitialized
    );

    let live_source = crate::start_work(&store, project, owner).1;
    let archived = crate::create_project(&store, directory.path());
    store.set_project_archived(archived, true).unwrap();
    assert!(matches!(
        store.ensure_project_lead_for_run_owner(
            archived,
            SeatId::new(),
            None,
            (live_source, owner)
        ),
        Err(StoreError::Project(hull_store::ProjectErrorKind::NotFound))
    ));
    assert_eq!(
        store.project_lead_designation(archived).unwrap().state,
        ProjectLeadState::Uninitialized
    );

    let current_lead = SeatId::new();
    store
        .ensure_project_lead(project, current_lead, None)
        .unwrap();
    assert!(matches!(
        store.transfer_project_lead(project, SeatId::new(), SeatId::new()),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    assert_eq!(
        store.project_lead_designation(project).unwrap().seat,
        Some(current_lead)
    );
}
