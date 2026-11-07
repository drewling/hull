use super::*;

#[test]
fn active_generation_is_not_equivalent_to_no_occupant() {
    let directory = TempDir::new().unwrap();
    let database = directory.path().join("hull.sqlite3");
    let project = ProjectId::new();
    let seat = SeatId::new();
    let store = Store::open(&database).unwrap();
    create_roster(&store, project, &[seat]);
    let fence = super::super::test_acquire_owner(
        &store,
        project,
        seat,
        "delivery-control-test",
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(1)),
    )
    .unwrap()
    .fence;

    store
        .set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            Some(fence.generation),
            0,
            DeliveryPolicy::Paused,
        )
        .unwrap();
    assert!(matches!(
        store.set_seat_delivery_policy(
            CommandId::new(),
            project,
            seat,
            None,
            1,
            DeliveryPolicy::Automatic,
        ),
        Err(StoreError::StaleFence)
    ));
}
