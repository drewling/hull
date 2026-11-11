use super::{CommandId, ProjectSelection, RuntimeHost, block_on_without_tokio};
use hull_core::SeatModelTarget;

#[test]
fn restarted_idle_project_can_save_its_seat_model_without_a_wake() {
    let root = tempfile::tempdir().expect("isolated host directory");
    let mut first = RuntimeHost::start_at(root.path().to_path_buf()).expect("initial host");
    let data = super::super::test_support::create_host_project(&first);
    let snapshot = block_on_without_tokio(
        data.load_project(ProjectSelection::new(data.project(), CommandId::new())),
    )
    .result
    .expect("initial project snapshot");
    let seat = snapshot.seats.first().expect("default lead").seat;
    drop(data);
    crate::runtime_data::bootstrap::shutdown_and_join(&mut first);
    drop(first);

    let mut restarted = RuntimeHost::start_at(root.path().to_path_buf()).expect("restarted host");
    let data = restarted
        .selected_project_data()
        .expect("saved project selection");
    let before = block_on_without_tokio(data.seat_model_selection(seat)).expect("saved selection");
    let result = block_on_without_tokio(data.request_seat_model_change(
        seat,
        before.selection.revision,
        SeatModelTarget::HostDefault,
    ));
    let after = block_on_without_tokio(data.seat_model_selection(seat));
    drop(data);
    crate::runtime_data::bootstrap::shutdown_and_join(&mut restarted);
    drop(restarted);

    result.expect("idle project accepts a model setting before any wake or provider turn");
    assert_eq!(
        after.expect("reread saved selection").selection.current,
        SeatModelTarget::HostDefault
    );
}
