use crate::testing::{ScriptedProvider, create_question, text_turn, tool_turn};
use crate::{
    DecisionReadContext, DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration,
    RunHandle, Runtime, RuntimeError, SeatMessageExecution, ShutdownMode,
};
use hull_core::{
    Actor, AwayIntervalId, ContentBlock, Message, MessageId, PresenceMode, ProjectId, Role, RunId,
    SeatId, SetPresenceInput,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_store::Store;
use std::sync::Arc;

use super::gate;

mod route_recovery;

fn spawn_busy_hull(runtime: Runtime) -> tokio::task::JoinHandle<Result<(), RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .send_to_seat(DeliverSeatMessageInput {
                steer_busy: false,
                seat: runtime.hull_seat_id(),
                message: Message::from_text(Role::User, "Keep Hull busy"),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    max_output_tokens: None,
                },
            })
            .await?
            .wait_for_completion()
            .await
    })
}

fn delayed_host_provider(
    project: ProjectId,
    decision: hull_core::DecisionId,
    option: hull_core::DecisionOptionId,
    gates: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>),
    answer: &str,
) -> Arc<ScriptedProvider> {
    Arc::new(
        ScriptedProvider::new(vec![
            text_turn("The first turn finished"),
            tool_turn(
                "late-answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": project, "decision_id": decision, "option_id": option,
                    "answer": answer, "basis": "Looks reversible"
                }),
            ),
            text_turn("Left in Inbox"),
        ])
        .with_gate(gates.0, gates.1),
    )
}

async fn set_present_after_away(runtime: &Runtime) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Present,
            interval: policy.active_interval,
        })
        .await
        .unwrap();
}

async fn check_present_triage(
    host: &ScriptedProvider,
    started: &tokio::sync::Notify,
    release: &tokio::sync::Notify,
    decision: hull_core::DecisionId,
) {
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("queued triage reaches Hull");
    host.requests(|requests| {
        let text = format!("{:?}", requests[1].messages);
        assert!(text.contains(&decision.to_string()));
        assert!(!text.contains("Private profile preference"));
    });
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("rejected answer reaches Hull");
    host.requests(|requests| {
        assert!(format!("{:?}", requests[2].messages).contains("could not be confirmed"))
    });
    release.notify_one();
}

fn seed_private_profile(store: &Store, root: &std::path::Path) -> (ProjectId, SeatId) {
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Profile fixture", root)
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(store, project, seat).unwrap())
        .unwrap();
    store
        .commit_profile_rewrite(
            store.user_profile().unwrap().revision,
            "Private profile preference",
        )
        .unwrap();
    (project, seat)
}

async fn ready_project_question(
    root: &std::path::Path,
) -> (
    Store,
    ProjectId,
    hull_core::DecisionId,
    hull_core::DecisionOptionId,
) {
    let lead_provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "ask",
        "project.ask_user",
        serde_json::json!({"question":"Proceed?", "options":["Yes","No"]}),
    )]));
    let database = root.join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    seed_private_profile(&store, root);
    drop(store);

    let (lead_route, provider_id) = route("lead-route");
    let runtime = Runtime::open_with_providers(
        root,
        vec![lead_route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: lead_provider,
        }],
    )
    .await
    .unwrap();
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
    ask_for_triage(&runtime, project, lead).await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let page = runtime
        .decision_inbox_page(
            &context,
            hull_core::DecisionInboxFilter::WaitingOnYou,
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(page.decisions.len(), 1);
    let question = &page.decisions[0];
    assert_eq!(question.away_triage, Some(hull_core::AwayTriage::Ready));
    let decision = question.request.id;
    let option = question.request.response_options[0].id;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    (Store::open(&database).unwrap(), project, decision, option)
}

async fn send_colliding_user_message(
    runtime: &Runtime,
    project: ProjectId,
    decision: hull_core::DecisionId,
) -> (hull_store::PendingMessage, RunHandle) {
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: runtime.hull_seat_id(),
        work: None,
        from_seat: runtime.hull_seat_id(),
        text: "triage collision must not replay".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
        user_message: None,
        context: None,
    };
    let row = pending.clone();
    runtime
        .store_call(move |store| {
            store.set_presence(SetPresenceInput {
                actor: Actor::User,
                expected_revision: store.away_policy()?.revision,
                mode: PresenceMode::Away,
                interval: Some(AwayIntervalId::new()),
            })?;
            let projects = [project];
            let scope = hull_store::DecisionReadScope::new(&projects, false, Some(project));
            let revision = store
                .get_decision(scope, decision)?
                .snapshot
                .request
                .revision;
            store
                .claim_away_triage(hull_store::AwayTriageClaim {
                    project: Some(project),
                    decision,
                    message: row,
                    expected_revision: revision,
                })?
                .expect("the ready question is claimed");
            Ok(())
        })
        .await
        .unwrap();
    let collision = runtime
        .send_to_seat(DeliverSeatMessageInput {
            steer_busy: false,
            seat: runtime.hull_seat_id(),
            message: Message::new(
                pending.id,
                Role::User,
                vec![ContentBlock::Text {
                    text: "separate public user turn".into(),
                }],
            ),
            execution: SeatMessageExecution {
                run: RunId::new(),
                work: None,
                max_output_tokens: None,
            },
        })
        .await
        .unwrap();
    (pending, collision)
}

#[tokio::test]
async fn startup_preserves_colliding_triage_and_delivers_unrelated_pending() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, _) = ready_project_question(root.path()).await;
    drop(store);
    let (started, release) = gate();
    let host = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("First"),
            text_turn("Second"),
            text_turn("Third"),
            text_turn("Fourth"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "collision").await;
    let first = spawn_busy_hull(runtime.clone());
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    // A message that waits is saved under its own ID, so the collision needs an idle seat.
    release.notify_one();
    first.await.unwrap().unwrap();
    let (pending, collision) = send_colliding_user_message(&runtime, project, decision).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    release.notify_one();
    collision.wait_for_completion().await.unwrap();
    let unrelated = hull_store::PendingMessage {
        id: MessageId::new(),
        text: "ordinary pending must deliver".into(),
        ..pending.clone()
    };
    runtime
        .store_call(move |store| store.insert_pending_message(&unrelated, None))
        .await
        .unwrap();
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    host.requests(|requests| {
        let text = format!("{:?}", requests[2].messages);
        assert!(
            text.contains("ordinary pending must deliver"),
            "generic recovery delivered the ambiguous triage row instead"
        );
        assert!(!text.contains("triage collision must not replay"));
    });
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(
        Store::open(root.path().join("hull.sqlite"))
            .unwrap()
            .pending_messages(None)
            .unwrap()
            .iter()
            .any(|item| item.id == pending.id)
    );
    assert_eq!(host.request_count(), 3);
}

#[tokio::test]
async fn automatic_claim_queued_while_away_admits_once_after_return_without_answering() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, option) = ready_project_question(root.path()).await;
    drop(store);
    let (started, release) = gate();
    let host = delayed_host_provider(
        project,
        decision,
        option,
        (started.clone(), release.clone()),
        "Yes",
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "automatic-return").await;
    let first = spawn_busy_hull(runtime.clone());
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    set_away_for_triage(&runtime).await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let record = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap();
    let Some(hull_core::AwayTriage::Claimed { message, .. }) = record.snapshot.away_triage else {
        panic!("expected automatic claim")
    };
    assert_eq!(
        runtime
            .store_call(|store| store.next_pending_away_triage())
            .await
            .unwrap()
            .unwrap()
            .id,
        message
    );
    set_present_after_away(&runtime).await;
    release.notify_one();
    first.await.unwrap().unwrap();
    check_present_triage(&host, &started, &release, decision).await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    assert_eq!(host.request_count(), 3);
    let projects = [project];
    let scope = hull_store::DecisionReadScope::new(&projects, false, Some(project));
    let saved = store.get_decision(scope, decision).unwrap();
    assert_eq!(saved.snapshot.request.state, hull_core::DecisionState::Open);
    assert!(saved.answer.is_none());
    assert!(
        matches!(saved.snapshot.away_triage, Some(hull_core::AwayTriage::Claimed { message: id, .. }) if id == message)
    );
    assert!(store.next_pending_away_triage().unwrap().is_none());
    assert!(store.pending_messages(None).unwrap().is_empty());
}

#[tokio::test]
async fn a_triage_turn_ends_once_it_has_answered_its_question() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, option) = ready_project_question(root.path()).await;
    drop(store);
    let (started, release) = gate();
    let host = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "answer",
                "answer_decision",
                serde_json::json!({
                    "project_id": project, "decision_id": decision, "option_id": option,
                    "answer": "Yes", "basis": "Looks reversible"
                }),
            ),
            text_turn("An unverified table for the original task"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "triage-answer").await;
    set_away_for_triage(&runtime).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("triage reaches Hull");
    release.notify_one();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(host.request_count(), 1);
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    let projects = [project];
    let scope = hull_store::DecisionReadScope::new(&projects, false, Some(project));
    let saved = store.get_decision(scope, decision).unwrap();
    assert_eq!(
        saved.snapshot.request.state,
        hull_core::DecisionState::Answered
    );
}

async fn ask_for_triage(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    let task = hull_core::TaskId::new();
    runtime
        .create_task(project, task, "Decide".into(), seat)
        .await
        .unwrap();
    runtime
        .generate(
            seat,
            SeatMessageExecution {
                run: RunId::new(),
                work: Some((hull_core::Scope::of_project(project), task)),
                max_output_tokens: None,
            },
            RouteId::from("lead-route"),
            vec![Message::from_text(Role::User, "Proceed")],
            None,
        )
        .await
        .unwrap();
}

async fn set_away_for_triage(runtime: &Runtime) {
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(hull_core::SetPresenceInput {
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .await
        .unwrap();
}

fn route(name: &str) -> (Route, ProviderId) {
    let provider = ProviderId::from(format!("{name}-provider").as_str());
    (
        Route::new(
            RouteId::from(name),
            provider.clone(),
            "https://example.invalid",
            "scripted-model",
            None,
        ),
        provider,
    )
}

async fn open_delayed_host(
    root: &std::path::Path,
    host: Arc<ScriptedProvider>,
    name: &str,
) -> Runtime {
    let (route, id) = route(name);
    let runtime = Runtime::open_with_providers(
        root,
        vec![route],
        vec![ProviderRegistration {
            id,
            name: "host".into(),
            adapter: host,
        }],
    )
    .await
    .unwrap();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}
