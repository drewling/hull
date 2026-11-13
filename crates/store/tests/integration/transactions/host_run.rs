use super::*;

#[test]
fn project_free_run_requires_an_existing_project_free_owner() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let host_run = |seat| NewRun {
        id: RunId::new(),
        target: RunTarget::Host,
        seat,
        route_id: "route".to_owned(),
        model: "model".to_owned(),
    };
    assert!(matches!(
        store.begin_run(&host_run(SeatId::new())),
        Err(StoreError::WrongOwner)
    ));

    let run = host_run(SeatId::HULL_LEAD);
    let id = run.id;
    store.begin_run(&run).unwrap();
    store
        .finish_run(id, hull_core::RunState::Completed, SeatId::HULL_LEAD, None)
        .unwrap();
}
