use super::*;

#[test]
fn cancelled_run_cannot_dispatch_an_admitted_effect() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let project = create_project(&store);
    let owner = SeatId::new();
    let (_, _, context) = create_run(&store, project, owner);
    let run = context.run;
    let route = hull_core::AttemptRouteSnapshot {
        provider: "test-provider".to_owned(),
        route: "test-route".to_owned(),
        model: "test-model".to_owned(),
        source_revision: context.sources[0].clone(),
        credential_ref: None,
    };
    store.begin_run(context).unwrap();
    let attempt = hull_core::AttemptId::new();
    store.start_attempt(run, attempt, route, None).unwrap();
    let effect = hull_core::EffectId::new();
    store
        .record_effect_intent(
            CommandId::new(),
            run,
            attempt,
            effect,
            hull_core::ToolCallId::new(),
            "send_message",
            ContentHash::sha256(b"args"),
            owner,
        )
        .unwrap();
    store
        .cancel_run_attempt(CommandId::new(), run, attempt, owner)
        .unwrap();
    assert!(matches!(
        store.mark_effect_dispatched(CommandId::new(), effect, owner),
        Err(StoreError::InvalidTransition)
    ));
    let recovery = store.startup_snapshot(project, 100).unwrap();
    assert_eq!(recovery.unsettled_effects.len(), 1);
    assert_eq!(
        recovery.unsettled_effects[0].state,
        hull_store::EffectState::Intent
    );
}
