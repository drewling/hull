use super::*;

#[test]
fn only_the_hull_lead_has_a_project_free_run() {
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
        .finish_run(
            CommandId::new(),
            id,
            hull_core::RunState::Completed,
            SeatId::HULL_LEAD,
            None,
        )
        .unwrap();
}
