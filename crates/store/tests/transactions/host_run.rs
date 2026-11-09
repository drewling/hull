use super::*;

#[test]
fn fixed_lead_host_run_is_project_free_and_separate_from_legacy_chat() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let unrelated_owner = SeatId::new();
    assert!(matches!(
        store.begin_host_run(
            CommandId::new(),
            HostRunContext::new(RunId::new(), unrelated_owner, Vec::new()),
        ),
        Err(StoreError::WrongOwner)
    ));

    let legacy_command_id = CommandId::new();
    let legacy_turn = store
        .begin_host_conversation_turn(legacy_command_id, "legacy host turn")
        .unwrap();
    assert!(
        store
            .begin_host_conversation_turn(legacy_command_id, "legacy host turn")
            .is_err()
    );
    let command_id = CommandId::new();
    let run = RunId::new();
    let context = HostRunContext::new(run, SeatId::HULL_LEAD, Vec::new());
    store.begin_host_run(command_id, context.clone()).unwrap();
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
