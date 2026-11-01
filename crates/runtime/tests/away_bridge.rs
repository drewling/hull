use hull_core::{Actor, AwayIntervalId, CommandId, DecisionId, PresenceMode, ProjectId, SeatId};
use hull_runtime::{DecisionReadContext, Runtime, RuntimeCommand, SetPresenceInput, ShutdownMode};
use hull_store::Store;
use tempfile::TempDir;

#[tokio::test]
async fn runtime_presence_and_briefing_facade_uses_local_user_scope() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Briefing fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();

    let initial = runtime.away_policy().await.unwrap();
    assert_eq!(initial.mode, PresenceMode::Present);
    assert_eq!(initial.active_interval, None);

    let interval = AwayIntervalId::new();
    let away = SetPresenceInput {
        command_id: CommandId::new(),
        actor: Actor::Seat(SeatId::new()),
        expected_revision: initial.revision,
        mode: PresenceMode::Away,
        interval: Some(interval),
    };
    let away_receipt = runtime.set_presence(away).await.unwrap();
    assert_eq!(runtime.set_presence(away).await.unwrap(), away_receipt);

    let policy = runtime.away_policy().await.unwrap();
    assert_eq!(policy.mode, PresenceMode::Away);
    assert_eq!(policy.active_interval, Some(interval));

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .briefing_page(&context, interval, None, 20)
        .await
        .unwrap();
    assert_eq!(page.interval, interval);
    assert_eq!(page.items, Vec::new());
    assert!(page.next.is_none());

    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: Some(interval),
        })
        .await
        .unwrap();
    let returned = runtime.away_policy().await.unwrap();
    assert_eq!(returned.mode, PresenceMode::Present);
    assert_eq!(returned.active_interval, None);
    assert_eq!(returned.revision, policy.revision.next().unwrap());

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn get_decision_returns_none_for_missing_or_unauthorized_items() {
    let directory = TempDir::new().unwrap();
    let runtime = Runtime::new(
        Store::open(directory.path().join("hull.sqlite3")).unwrap(),
        directory.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Decision lookup fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();

    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    assert_eq!(
        runtime
            .get_decision(&context, project, DecisionId::new())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        runtime
            .get_decision(&context, ProjectId::new(), DecisionId::new())
            .await
            .unwrap(),
        None
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
