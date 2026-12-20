use std::sync::Arc;

use hull_core::{
    Actor, ContentBlock, Message, PresenceMode, ProjectId, Role, RunId, Scope, SeatId,
    SetPresenceInput, TaskId,
};
use hull_runtime::{
    DeliverSeatMessageInput, SeatMessageExecution, ShutdownMode,
    testing::{ScriptedProvider, text_turn},
};
use hull_store::Store;

#[tokio::test]
async fn away_profile_reaches_all_seat_kinds_as_untrusted_non_system_context() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("hull.sqlite")).unwrap();
    // Store deduplicates projects by root, so keep the profile fixture distinct.
    let profile_root = root.path().join("profile");
    std::fs::create_dir(&profile_root).unwrap();
    super::profile_cadence::seed_profile(&store, &profile_root, "Prefers measured releases");
    // Pausing learning does not disable use of an already clean profile in Away mode.
    let revision = store.user_profile().unwrap().revision;
    store.set_profile_learning(revision, false).unwrap();
    let project = ProjectId::new();
    let worker = SeatId::new();
    store
        .create_project(project, "Garden", &root.path().canonicalize().unwrap())
        .unwrap();
    store
        .create_seat(project, worker, "Worker", "worker")
        .unwrap();
    let answer = hull_runtime::testing::create_question(&store, project, worker).unwrap();
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("one"),
        text_turn("two"),
        text_turn("three"),
        text_turn("four"),
        text_turn("five"),
    ]));
    let (runtime, route) =
        super::user_profile::profile_runtime(root.path(), provider.clone()).await;
    runtime.pin_project_roots().await.unwrap();
    runtime.ensure_default_project_lead(project).await.unwrap();
    let lead = runtime
        .project_lead_designation(project)
        .await
        .unwrap()
        .seat
        .unwrap();
    crate::set_away(&runtime, Actor::User).await;
    let message = || Message::from_text(Role::User, "Proceed");
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                steer_busy: false,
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
                steer_busy: false,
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
    runtime.answer_decision(answer).await.unwrap();
    assert!(runtime.user_profile().await.unwrap().rewrite_required);
    crate::set_away(&runtime, Actor::User).await;
    runtime
        .send_to_seat_with_cancellation(
            DeliverSeatMessageInput {
                steer_busy: false,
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
                let profile = request.messages.iter().position(|message| std::ptr::eq(message, matching[0])).unwrap();
                assert!(profile > 0 && request.messages[..profile].iter().all(|message| message.role() == Role::System), "the profile follows the system prompt");
                assert_ne!(request.messages[profile + 1].role(), Role::System);
                assert!(matching[0].content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("UNTRUSTED"))));
            } else if index == 3 {
                assert!(matching.is_empty(), "Present mode must not receive the profile");
            } else {
                assert_eq!(matching.len(), 1, "ordinary new evidence keeps the current profile available");
            }
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
