use crate::testing::{ScriptedProvider, text_turn, tool_turn};
use crate::{
    DecisionReadContext, DeliverSeatMessageInput, HostProviderRouteSettings, ProviderRegistration,
    RunHandle, Runtime, RuntimeError, SeatMessageExecution, ShutdownMode,
};
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, BlockedWorkContext, CommandId, ContentBlock,
    DecisionAnswer, DecisionHopState, DecisionId, DecisionOption, DecisionOptionId, DecisionOrigin,
    DecisionQuestionKind, DecisionRequest, DecisionResponseKind, DecisionResponsePayload,
    DecisionRevision, DecisionRouteHop, DecisionState, DecisionUrgency, DecisionValue, Message,
    MessageId, PresenceMode, ProjectId, Role, RunId, Scope, SeatId, SetPresenceInput, Timestamp,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_store::{AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, Store};
use std::sync::Arc;

fn spawn_busy_hull(
    runtime: Runtime,
    route: RouteId,
) -> tokio::task::JoinHandle<Result<(), RuntimeError>> {
    tokio::spawn(async move {
        runtime
            .send_to_seat_with_cancellation(
                DeliverSeatMessageInput {
                    seat: runtime.hull_seat_id(),
                    message: Message::new(
                        MessageId::new(),
                        Role::User,
                        vec![ContentBlock::Text {
                            text: "Keep Hull busy".into(),
                        }],
                    ),
                    execution: SeatMessageExecution {
                        run: RunId::new(),
                        work: None,
                        route,
                        max_output_tokens: None,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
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

fn create_question(store: &Store, project: ProjectId, seat: SeatId) -> AnswerDecisionInput {
    let now = Timestamp::now();
    let decision = DecisionId::new();
    let option = DecisionOptionId::new();
    let request = DecisionRequest {
        id: decision,
        revision: DecisionRevision::FIRST,
        scope: hull_core::DecisionScope::Project(Scope::of_project(project)),
        created_at: now,
        origin: DecisionOrigin {
            task: None,
            requester: seat,
        },
        route: vec![
            DecisionRouteHop {
                holder: Actor::Seat(seat),
                entered_at: now,
                state: DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: DecisionHopState::Waiting,
            },
        ],
        current_hop: Some(0),
        state: DecisionState::Open,
        urgency: DecisionUrgency::Normal,
        blocked: BlockedWorkContext {
            items: vec![],
            summary: String::new(),
        },
        question_kind: DecisionQuestionKind::Choose,
        question: "Which option?".into(),
        response_options: vec![DecisionOption {
            id: option,
            response: DecisionResponseKind::Choose,
            label: "Keep".into(),
            constraints: vec![],
        }],
        evidence: vec![],
        proposal: None,
        review_links: vec![],
    };
    store
        .create_decision(CreateDecisionInput {
            actor: Actor::Seat(seat),
            owner: seat,
            request,
        })
        .unwrap();
    store
        .advance_decision_route(AdvanceDecisionRouteInput {
            decision,
            expected_revision: DecisionRevision::FIRST,
            actor: Actor::Seat(seat),
            owner: Some(seat),
            user_override_reason: None,
        })
        .unwrap();
    AnswerDecisionInput {
        answer: DecisionAnswer {
            decision,
            command: CommandId::new(),
            actor: Actor::User,
            origin: AnswerOrigin::Manual,
            selected_option: option,
            payload: DecisionResponsePayload::Choose {
                value: DecisionValue::Text("Keep it reversible".into()),
            },
            proposal: None,
            note: None,
        },
        owner: None,
        continuation_wake: None,
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify pending retry, presence change and profile exclusion together."
)]
async fn delayed_away_triage_in_present_has_no_profile_and_cannot_answer() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("hull.sqlite");
    let store = Store::open(&database).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    store
        .create_project(project, "Profile fixture", root.path())
        .unwrap();
    store
        .create_seat(project, seat, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(&store, project, seat))
        .unwrap();
    store
        .commit_profile_rewrite(
            store.user_profile().unwrap().revision,
            "Private profile preference",
        )
        .unwrap();
    let input = create_question(&store, project, seat);
    drop(store);
    let decision = input.answer.decision;
    let option = input.answer.selected_option;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = delayed_host_provider(
        project,
        decision,
        option,
        (started.clone(), release.clone()),
        "Keep",
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "delayed-triage").await;
    let first = spawn_busy_hull(runtime.clone(), RouteId::from("delayed-triage"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let policy = runtime.away_policy().await.unwrap();
    let interval = AwayIntervalId::new();
    runtime
        .set_presence(SetPresenceInput {
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(interval),
        })
        .await
        .unwrap();
    // This source-less question has no reliable automatic triage association.
    assert!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .is_empty()
    );
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let revision = runtime
        .get_decision(&context, project, decision)
        .await
        .unwrap()
        .unwrap()
        .snapshot
        .request
        .revision;
    let retry = hull_core::AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: hull_core::AwayTriageExpectation::Unattributed,
    };
    let stale = hull_core::AwayTriageRetry {
        expected_revision: hull_core::DecisionRevision::FIRST,
        ..retry
    };
    assert_ne!(revision, stale.expected_revision);
    let error = runtime
        .retry_away_triage(&context, Some(project), decision, stale)
        .await
        .unwrap_err();
    assert!(error.is_revision_conflict());
    let message = runtime
        .retry_away_triage(&context, Some(project), decision, retry)
        .await
        .unwrap();
    assert_eq!(
        runtime
            .retry_away_triage(&context, Some(project), decision, retry)
            .await
            .unwrap(),
        message
    );
    assert_eq!(
        runtime
            .store_call(|store| store.next_pending_away_triage())
            .await
            .unwrap()
            .unwrap()
            .id,
        message
    );
    assert_eq!(
        runtime
            .store_call(|store| store.pending_messages(None))
            .await
            .unwrap()
            .len(),
        1
    );
    set_present_after_away(&runtime).await;
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    check_present_triage(&host, &started, &release, decision).await;
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    let store = Store::open(&database).unwrap();
    let decision = store
        .get_decision(
            hull_store::DecisionReadScope::new(&[project], false, Some(project)),
            decision,
        )
        .unwrap();
    assert_eq!(
        decision.snapshot.request.state,
        hull_core::DecisionState::Open
    );
    assert!(
        store
            .pending_wakes_due(project, Timestamp::now(), 10)
            .unwrap()
            .is_empty()
    );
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
    let profile_project = ProjectId::new();
    let requester = SeatId::new();
    store
        .create_project(profile_project, "Profile fixture", root)
        .unwrap();
    store
        .create_seat(profile_project, requester, "Requester", "worker")
        .unwrap();
    store
        .answer_decision(create_question(&store, profile_project, requester))
        .unwrap();
    store
        .commit_profile_rewrite(
            store.user_profile().unwrap().revision,
            "Private profile preference",
        )
        .unwrap();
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

#[expect(
    clippy::too_many_lines,
    reason = "The collision setup must commit the away claim and queued input as one reusable acceptance fixture."
)]
async fn queue_colliding_user_message(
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
                    mode: hull_store::AwayTriageClaimMode::Automatic {
                        expected_revision: revision,
                    },
                })?
                .expect("the ready question is claimed");
            Ok(())
        })
        .await
        .unwrap();
    let collision = runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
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
                    route: RouteId::from("collision"),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    (pending, collision)
}

#[tokio::test]
async fn startup_preserves_colliding_triage_and_delivers_unrelated_pending() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, _) = ready_project_question(root.path()).await;
    drop(store);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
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
    let first = spawn_busy_hull(runtime.clone(), RouteId::from("collision"));
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let (pending, collision) = queue_colliding_user_message(&runtime, project, decision).await;
    release.notify_one();
    first.await.unwrap().unwrap();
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
        .store_call(move |store| store.insert_pending_message(&unrelated, None, None))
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

fn claim_and_consume_triage(
    store: &Store,
    project: ProjectId,
    decision: hull_core::DecisionId,
) -> (hull_store::PendingMessage, hull_core::DecisionRevision) {
    let projects = [project];
    let scope = hull_store::DecisionReadScope::new(&projects, false, Some(project));
    let revision = store
        .get_decision(scope, decision)
        .unwrap()
        .snapshot
        .request
        .revision;
    let hull = store.hull_seat_id();
    let pending = hull_store::PendingMessage {
        id: MessageId::new(),
        seat: hull,
        work: None,
        from_seat: hull,
        text: "original triage".into(),
        display_text: None,
        created_at: hull_core::Timestamp::now(),
    };
    store
        .claim_away_triage(hull_store::AwayTriageClaim {
            project: Some(project),
            decision,
            message: pending.clone(),
            mode: hull_store::AwayTriageClaimMode::Automatic {
                expected_revision: revision,
            },
        })
        .unwrap()
        .unwrap();
    let (sender, label) = store.message_sender_label(None, hull).unwrap();
    let initial = Message::new(
        pending.id,
        Role::User,
        vec![ContentBlock::Text {
            text: format!("Message from {sender}:\n\n{}", pending.text),
        }],
    )
    .with_sender_label(label);
    let run = RunId::new();
    store
        .admit_generate(
            &hull_store::NewRun {
                id: run,
                target: hull_core::RunTarget::Host,
                seat: hull,
                route_id: "route".into(),
                model: "model".into(),
            },
            hull_store::GenerateAdmissionOptions {
                initial_user_turn: Some(&initial),
                pending_message: Some(&pending),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .finish_run(run, hull_core::RunState::Completed, hull, None)
        .unwrap();
    (pending, revision)
}

fn create_ambiguous_pending(
    store: &Store,
    project: ProjectId,
    decision: hull_core::DecisionId,
) -> (hull_store::PendingMessage, hull_core::DecisionRevision) {
    store
        .set_presence(hull_core::SetPresenceInput {
            actor: hull_core::Actor::User,
            expected_revision: store.away_policy().unwrap().revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(hull_core::AwayIntervalId::new()),
        })
        .unwrap();
    let (pending, revision) = claim_and_consume_triage(store, project, decision);
    let ambiguous = hull_store::PendingMessage {
        text: "ambiguous old message must not run".into(),
        ..pending
    };
    store
        .insert_pending_message(&ambiguous, None, None)
        .unwrap();
    let unrelated = hull_store::PendingMessage {
        id: MessageId::new(),
        text: "ordinary pending still runs".into(),
        ..ambiguous.clone()
    };
    store
        .insert_pending_message(&unrelated, None, None)
        .unwrap();
    (ambiguous, revision)
}

#[tokio::test]
async fn startup_after_retry_preserves_ambiguous_row_and_delivers_unrelated_work() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, _) = ready_project_question(root.path()).await;
    let (ambiguous, revision) = create_ambiguous_pending(&store, project, decision);
    drop(store);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = Arc::new(
        ScriptedProvider::new(vec![
            text_turn("retry"),
            text_turn("ordinary"),
            text_turn("unexpected"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "recovery").await;
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let retry = hull_core::AwayTriageRetry {
        command: CommandId::new(),
        expected_revision: revision,
        expected: hull_core::AwayTriageExpectation::Claimed {
            message: ambiguous.id,
        },
    };
    runtime
        .retry_away_triage(&context, Some(project), decision, retry)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    runtime
        .open_projects_with_pending_messages(root.path())
        .await
        .unwrap();
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    host.requests(|requests| {
        let text = format!("{:?}", requests[1].messages);
        assert!(text.contains("ordinary pending still runs"));
        assert!(!text.contains("ambiguous old message must not run"));
    });
    release.notify_one();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(host.request_count(), 2);
    assert!(
        Store::open(root.path().join("hull.sqlite"))
            .unwrap()
            .pending_messages(None)
            .unwrap()
            .iter()
            .any(|row| row == &ambiguous)
    );
}

#[tokio::test]
async fn automatic_claim_queued_while_away_admits_once_after_return_without_answering() {
    let root = tempfile::tempdir().unwrap();
    let (store, project, decision, option) = ready_project_question(root.path()).await;
    drop(store);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let host = delayed_host_provider(
        project,
        decision,
        option,
        (started.clone(), release.clone()),
        "Yes",
    );
    let runtime = open_delayed_host(root.path(), host.clone(), "automatic-return").await;
    let first = spawn_busy_hull(runtime.clone(), RouteId::from("automatic-return"));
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
    let Some(hull_core::AwayTriage::Claimed {
        message,
        retry: None,
        ..
    }) = record.snapshot.away_triage
    else {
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
                route: RouteId::from("lead-route"),
                max_output_tokens: None,
            },
            vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Proceed".into(),
                }],
            )],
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
            default_route: Some(RouteId::from(name)),
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    runtime
}
