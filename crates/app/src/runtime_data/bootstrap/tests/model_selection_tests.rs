use super::{CommandId, ProjectSelection, block_on_without_tokio};
use hull_core::{SeatModelRoute, SeatModelTarget};

#[test]
fn restarted_idle_project_can_save_its_seat_model_without_a_wake() {
    let root = tempfile::tempdir().expect("isolated host directory");
    std::fs::write(hull_runtime::host_provider_routes_path(root.path()), r#"{"default_route":"a","routes":[{"id":"a","provider_id":"ollama-a","provider":"chat_completions","preset":"ollama","model":"model-a"},{"id":"b","provider_id":"ollama-b","provider":"chat_completions","preset":"ollama","model":"model-b"}]}"#).unwrap();
    let mut first = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("initial host");
    let data = super::super::test_support::create_host_project(&first);
    let snapshot = block_on_without_tokio(
        data.load_project(ProjectSelection::new(data.project(), CommandId::new())),
    )
    .result
    .expect("initial project snapshot");
    let seat = snapshot.seats.first().expect("default lead").seat;
    drop(data);
    first.shutdown_and_join();
    drop(first);

    let mut restarted =
        crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
            .expect("restarted host");
    let data = restarted
        .selected_project_data()
        .expect("saved project selection");
    let data = super::super::RuntimeModelData::new(data.host_data(), Some(data.project()));
    let before = block_on_without_tokio(data.seat_model_selection(seat)).expect("saved selection");
    let result = block_on_without_tokio(data.request_seat_model_change(
        seat,
        before.selection.revision,
        SeatModelTarget::Explicit(SeatModelRoute::new("b").unwrap()),
    ));
    let after = block_on_without_tokio(data.seat_model_selection(seat));
    drop(data);
    restarted.shutdown_and_join();
    drop(restarted);

    result.expect("idle project accepts a model setting before any wake or provider turn");
    assert_eq!(
        after.expect("reread saved selection").selection.current,
        SeatModelTarget::Explicit(SeatModelRoute::new("b").unwrap())
    );
}
