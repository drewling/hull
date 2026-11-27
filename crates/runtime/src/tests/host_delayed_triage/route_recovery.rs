use super::*;

async fn open_route_fixture(
    root: &std::path::Path,
    host: Arc<ScriptedProvider>,
    lead_provider: Arc<ScriptedProvider>,
) -> (Runtime, ProjectId, SeatId) {
    let (host_route, host_id) = route("hull-route");
    let (lead_route, lead_id) = route("lead-route");
    let runtime = Runtime::open_with_providers(
        root,
        vec![host_route, lead_route],
        vec![
            ProviderRegistration {
                id: host_id,
                name: "scripted".into(),
                adapter: host,
            },
            ProviderRegistration {
                id: lead_id,
                name: "scripted".into(),
                adapter: lead_provider,
            },
        ],
    )
    .await
    .unwrap();
    set_triage_route(&runtime, true);
    let project = ProjectId::new();
    let project_root = root.join("garden");
    std::fs::create_dir(&project_root).unwrap();
    runtime
        .create_project(project, "Garden".into(), project_root)
        .await
        .unwrap();
    let lead = runtime
        .ensure_default_project_lead(project)
        .await
        .unwrap()
        .designation
        .seat
        .unwrap();
    (runtime, project, lead)
}

fn set_triage_route(runtime: &Runtime, enabled: bool) {
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: enabled.then(|| RouteId::from("hull-route")),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
}

#[tokio::test]
async fn away_question_waits_for_host_route_and_recovers_after_restoration() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = Arc::new(
        ScriptedProvider::new(vec![text_turn("Leave it in the Inbox")])
            .with_gate(started.clone(), release.clone()),
    );
    let lead_provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({"question":"Proceed?", "options":["Yes","No"]}),
    )]));
    let (runtime, project, lead) =
        open_route_fixture(root.path(), host.clone(), lead_provider).await;
    set_triage_route(&runtime, false);
    set_away_for_triage(&runtime).await;
    ask_for_triage(&runtime, project, lead).await;
    let context = crate::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    let question = &page.decisions[0];
    assert_eq!(question.away_triage, Some(hull_core::AwayTriage::Ready));
    assert!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(host.request_count(), 0);
    set_triage_route(&runtime, true);
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("restored route starts the ready question");
    let record = runtime
        .get_decision(&context, project, question.request.id)
        .await
        .unwrap()
        .unwrap();
    let Some(hull_core::AwayTriage::Claimed { message, .. }) = record.snapshot.away_triage else {
        panic!("expected typed claim")
    };
    assert!(
        runtime
            .store_call(|store| store.next_pending_away_triage())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        matches!(record.snapshot.away_triage, Some(hull_core::AwayTriage::Claimed { message: id, .. }) if id == message)
    );
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(host.request_count(), 1);
}

async fn garden_with_two_ready_questions(
    root: &std::path::Path,
    host: Arc<ScriptedProvider>,
) -> (Runtime, ProjectId) {
    let lead_provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "first",
            "project.ask_user",
            serde_json::json!({"question":"First?","options":["Yes","No"]}),
        ),
        tool_turn(
            "second",
            "project.ask_user",
            serde_json::json!({"question":"Second?","options":["Yes","No"]}),
        ),
    ]));
    let (runtime, project, lead) = open_route_fixture(root, host, lead_provider).await;
    let second = SeatId::new();
    runtime
        .create_seat(project, second, "Second".into(), "worker".into())
        .await
        .unwrap();
    for seat in [lead, second] {
        ask_for_triage(&runtime, project, seat).await;
    }
    (runtime, project)
}

async fn assert_one_claimed_one_ready(runtime: &Runtime, project: ProjectId) {
    let context = crate::DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(page.decisions.len(), 2);
    assert_eq!(
        page.decisions
            .iter()
            .filter(|item| matches!(
                item.away_triage,
                Some(hull_core::AwayTriage::Claimed { .. })
            ))
            .count(),
        1
    );
    assert_eq!(
        page.decisions
            .iter()
            .filter(|item| item.away_triage == Some(hull_core::AwayTriage::Ready))
            .count(),
        1
    );
}

#[tokio::test]
async fn route_loss_after_claim_recovers_queued_and_then_other_ready_question() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("First reviewed"),
            text_turn("Second reviewed"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let (runtime, project) = garden_with_two_ready_questions(root.path(), host.clone()).await;
    set_away_for_triage(&runtime).await;
    // The claim is committed before its delivery task is polled on this current-thread executor.
    set_triage_route(&runtime, false);
    assert_one_claimed_one_ready(&runtime, project).await;
    assert_eq!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(host.request_count(), 0);
    set_triage_route(&runtime, true);
    set_triage_route(&runtime, true);
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("queued question starts after restoration");
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("other Ready question starts after first completion");
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(host.request_count(), 2);
}

#[tokio::test]
async fn repeated_route_nudges_keep_one_question_pending_behind_hull() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = Arc::new(
        ScriptedProvider::new(vec![text_turn("First"), text_turn("Second")])
            .with_gate(started.clone(), release.clone()),
    );
    let (runtime, _) = garden_with_two_ready_questions(root.path(), host.clone()).await;
    set_away_for_triage(&runtime).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let mut changes = runtime.subscribe_changes();
    set_triage_route(&runtime, true);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if matches!(
                changes.recv().await.unwrap(),
                crate::RuntimeChange::Data {
                    decision: Some(_),
                    ..
                }
            ) {
                break;
            }
        }
    })
    .await
    .unwrap();
    for _ in 0..20 {
        set_triage_route(&runtime, true);
    }
    assert_eq!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(host.request_count(), 1);
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(host.request_count(), 2);
    assert!(
        Store::open(root.path().join("hull.sqlite"))
            .unwrap()
            .pending_messages(None)
            .unwrap()
            .is_empty()
    );
}
