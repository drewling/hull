use super::*;

#[test]
fn fixed_lead_host_run_is_project_free_and_separate_from_legacy_chat() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60));
    let owner = store
        .acquire_hull_lead_owner("host-run-test", expires_at)
        .unwrap();
    let renewed_expiry = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(120));
    let owner = store
        .renew_hull_lead_owner(owner.fence, "host-run-test", renewed_expiry)
        .unwrap();
    assert_eq!(owner.fence.seat, SeatId::HULL_LEAD);
    assert_eq!(owner.expires_at, renewed_expiry);

    let unrelated_fence = OwnerFence::new(SeatId::new(), Generation::new(1).unwrap());
    assert!(matches!(
        store.begin_host_run(
            CommandId::new(),
            HostRunContext::new(RunId::new(), unrelated_fence, Vec::new()),
        ),
        Err(StoreError::WrongOwner)
    ));
    let stale_fence = OwnerFence::new(
        SeatId::HULL_LEAD,
        Generation::new(owner.fence.generation.get().checked_add(1).unwrap()).unwrap(),
    );
    assert!(matches!(
        store.begin_host_run(
            CommandId::new(),
            HostRunContext::new(RunId::new(), stale_fence, Vec::new()),
        ),
        Err(StoreError::StaleFence)
    ));

    let (legacy_turn, inserted) = store
        .begin_host_conversation_turn(CommandId::new(), "legacy host turn")
        .unwrap();
    assert!(inserted);
    let command_id = CommandId::new();
    let run = RunId::new();
    let context = HostRunContext::new(run, owner.fence, Vec::new());
    let receipt = store.begin_host_run(command_id, context.clone()).unwrap();
    assert_eq!(receipt.task, None);
    assert_eq!(
        store.begin_host_run(command_id, context.clone()).unwrap(),
        receipt
    );
    assert_eq!(store.load_host_run_context(run).unwrap(), context);

    let stored = serde_json::to_value(context).unwrap();
    assert_eq!(stored["task"], serde_json::Value::Null);
    assert_eq!(stored["scope"]["kind"], "host");
    assert!(stored["scope"].get("project").is_none());
    assert_eq!(
        store.host_conversation_history().unwrap(),
        vec![legacy_turn]
    );
}
