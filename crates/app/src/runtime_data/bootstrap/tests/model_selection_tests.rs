use super::block_on_without_tokio;

#[test]
fn startup_model_selection_waits_for_a_free_read_slot_and_a_stopped_host_still_refuses() {
    let root = tempfile::tempdir().expect("isolated host directory");
    std::fs::write(hull_runtime::host_provider_routes_path(root.path()), r#"{"default_route":"a","routes":[{"id":"a","provider_id":"ollama-a","provider":"chat_completions","preset":"ollama","model":"model-a"}]}"#).unwrap();
    let mut host = crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
        .expect("host");
    let host_data = host.data();
    let seat = host_data.hull_seat_id();
    let models = super::super::RuntimeModelData::new(host_data.clone(), None);
    let held: Vec<_> = (0..super::super::MAX_ACTIVE_READS)
        .map(|_| {
            block_on_without_tokio(host_data.tracker.begin_when_available())
                .expect("read tracker is open")
        })
        .collect();
    let configured = block_on_without_tokio(async {
        let mut selection = Box::pin(models.seat_model_selection(seat));
        // Every foreground read slot is taken: the load waits instead of failing with "busy".
        assert!(
            futures_util::future::poll_immediate(&mut selection)
                .await
                .is_none(),
            "a full read queue is waited out, not reported as an error"
        );
        drop(held);
        selection.await
    })
    .expect("the load completes once a slot is free");
    assert_eq!(configured.selection.current, None);

    host.shutdown_and_join();
    let refused = block_on_without_tokio(models.seat_model_selection(seat));
    assert_eq!(
        refused.expect_err("a stopped host refuses"),
        "Hull stopped. Reopen the project and try again."
    );
}
