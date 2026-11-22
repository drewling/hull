use std::sync::Arc;

use hull_core::{
    Actor, AwayIntervalId, CommandId, ContentBlock, Message, MessageId, PresenceMode, ProjectId,
    Role, RunId, Scope, SeatId, SetPresenceInput, TaskId,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DeliverSeatMessageInput, ProviderRegistration, Runtime, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;

#[tokio::test]
async fn away_profile_reaches_all_seat_kinds_as_untrusted_non_system_context() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    // Store deduplicates projects by root, so keep the profile fixture distinct.
    let profile_root = root.path().join("profile");
    std::fs::create_dir(&profile_root).unwrap();
    super::profile_cadence::seed_profile(&store, &profile_root, "Prefers measured releases");
    // Pausing learning does not disable use of an already clean profile in Away mode.
    let revision = store.user_profile().unwrap().revision;
    store.set_profile_learning(revision, false).unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("one"),
        text_turn("two"),
        text_turn("three"),
        text_turn("four"),
        text_turn("five"),
    ]));
    let provider_id = ProviderId::from("profile-context-provider");
    let route = RouteId::from("profile-context");
    let runtime = Runtime::new(
        store.clone(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "scripted",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    runtime
        .create_project(project, "Garden".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime.ensure_default_project_lead(project).await.unwrap();
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    let worker = SeatId::new();
    runtime
        .create_seat(project, worker, "Worker".into(), "worker".into())
        .await
        .unwrap();
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    let message = || {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Proceed".into(),
            }],
        )
    };
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: message(),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    for seat in [lead, worker] {
        let task = TaskId::new();
        runtime
            .create_task(project, task, "Test".into(), seat)
            .await
            .unwrap();
        runtime
            .generate(
                seat,
                SeatMessageExecution {
                    run: RunId::new(),
                    work: Some((Scope::of_project(project), task)),
                    route: route.clone(),
                    max_output_tokens: None,
                },
                vec![message()],
                None,
            )
            .await
            .unwrap();
    }
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Present,
            interval: policy.active_interval,
        })
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: message(),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: route.clone(),
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    let revision = runtime.user_profile().await.unwrap().revision;
    runtime.set_profile_learning(revision, true).await.unwrap();
    let answer = super::profile_cadence::create_question(&store, project, worker);
    runtime.answer_decision(answer).await.unwrap();
    assert!(runtime.user_profile().await.unwrap().rewrite_required);
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::User,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                command_id: CommandId::new(),
                seat: runtime.hull_seat_id(),
                message: message(),
                execution: SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route,
                    max_output_tokens: None,
                },
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    provider.requests(|requests| {
        assert_eq!(requests.len(), 5);
        for (index, request) in requests.iter().enumerate() {
            let matching: Vec<_> = request.messages.iter().filter(|message| message.content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("Prefers measured releases")))).collect();
            if index < 3 {
                assert_eq!(matching.len(), 1, "all seat kinds receive the profile in Away mode");
                assert_ne!(matching[0].role(), Role::System);
                assert!(matching[0].content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("UNTRUSTED"))));
            } else { assert!(matching.is_empty(), "Present mode and stale profiles must not receive the profile"); }
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
