use hull_core::user_profile::{UserCorrection, UserCorrectionOutcome};
use hull_core::{
    Actor, AnswerOrigin, AwayIntervalId, CommandId, PresenceMode, ProjectId, SeatId,
    SetPresenceInput,
};
use hull_providers::{ProviderId, Route, RouteId};
use hull_runtime::{
    DecisionReadContext, ProviderRegistration, Runtime, ShutdownMode, Store,
    testing::{ScriptedProvider, text_turn},
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "One persisted correction is checked across reopen, Forget, exact retry and paused learning."
)]
async fn correction_is_bound_to_automatic_answer_and_stale_retry_cannot_restore_forgotten_evidence()
{
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store.sqlite");
    let store = Store::open(&path).unwrap();
    let runtime =
        Runtime::new(store.clone(), root.path().join("artifacts"), vec![], vec![]).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .create_project(
            CommandId::new(),
            project,
            "Project".into(),
            root.path().to_owned(),
        )
        .await
        .unwrap();
    runtime
        .create_seat(
            CommandId::new(),
            project,
            seat,
            "Requester".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    let context = DecisionReadContext::for_local_user(vec![project]).unwrap();
    let open = super::profile_cadence::create_question(&store, project, seat);
    let open_revision = runtime.user_profile().await.unwrap().revision;
    assert!(
        runtime
            .record_user_correction(
                &context,
                Some(project),
                UserCorrection {
                    decision: open.answer.decision,
                    profile_revision: open_revision,
                    text: "Not an automatic answer".into(),
                }
            )
            .await
            .is_err()
    );
    runtime.answer_decision(open).await.unwrap();
    let mut automatic = super::profile_cadence::create_question(&store, project, seat);
    let decision = automatic.answer.decision;
    let policy = runtime.away_policy().await.unwrap();
    runtime
        .set_presence(SetPresenceInput {
            command_id: CommandId::new(),
            actor: Actor::System,
            expected_revision: policy.revision,
            mode: PresenceMode::Away,
            interval: Some(AwayIntervalId::new()),
        })
        .await
        .unwrap();
    automatic.answer.actor = Actor::System;
    automatic.answer.origin = AnswerOrigin::Automatic {
        delegating_authority: Actor::User,
    };
    runtime.answer_decision(automatic).await.unwrap();
    let before = runtime
        .get_decision(&context, Some(project), decision)
        .await
        .unwrap()
        .unwrap();
    // Seed compact historical rows to exercise the count bound independently of the byte bound.
    let mut connection = rusqlite::Connection::open(&path).unwrap();
    let transaction = connection.transaction().unwrap();
    let source =
        serde_json::to_string(&hull_core::ProfileEvidenceSource::Override(decision)).unwrap();
    for _ in 1..hull_core::USER_PROFILE_MAX_EVIDENCE {
        transaction
            .execute(
                "INSERT INTO user_profile_evidence(id,source_json,text,at) VALUES(?1,?2,?3,?4)",
                rusqlite::params![
                    hull_core::EventId::new().to_string(),
                    source,
                    "x",
                    hull_core::Timestamp::now().to_string()
                ],
            )
            .unwrap();
    }
    transaction
        .execute(
            "UPDATE user_profile SET revision=revision+1 WHERE singleton=1",
            [],
        )
        .unwrap();
    transaction.commit().unwrap();
    drop(connection);
    let at_count_limit = runtime.user_profile().await.unwrap();
    assert_eq!(
        at_count_limit.evidence.len(),
        hull_core::USER_PROFILE_MAX_EVIDENCE
    );
    assert_eq!(
        runtime
            .record_user_correction(
                &context,
                Some(project),
                UserCorrection {
                    decision,
                    profile_revision: at_count_limit.revision,
                    text: "Do not evict prior evidence".into(),
                }
            )
            .await
            .unwrap(),
        UserCorrectionOutcome::InsufficientSpace
    );
    assert_eq!(runtime.user_profile().await.unwrap(), at_count_limit);
    runtime
        .reset_user_profile(at_count_limit.revision)
        .await
        .unwrap();
    let answer = super::profile_cadence::create_question(&store, project, seat);
    runtime.answer_decision(answer).await.unwrap();
    let existing = runtime.user_profile().await.unwrap();
    assert_eq!(existing.evidence.len(), 1);
    store
        .commit_profile_rewrite(
            existing.revision,
            &"x".repeat(hull_core::USER_PROFILE_MAX_BYTES - 1200),
        )
        .unwrap();
    let full = runtime.user_profile().await.unwrap();
    assert_eq!(
        runtime
            .record_user_correction(
                &context,
                Some(project),
                UserCorrection {
                    decision,
                    profile_revision: full.revision,
                    text: "y".repeat(3000),
                }
            )
            .await
            .unwrap(),
        UserCorrectionOutcome::InsufficientSpace
    );
    assert_eq!(
        runtime.user_profile().await.unwrap(),
        full,
        "a full profile retains all previous evidence and prose"
    );
    runtime.reset_user_profile(full.revision).await.unwrap();
    let profile = runtime.user_profile().await.unwrap();
    let correction = UserCorrection {
        decision,
        profile_revision: profile.revision,
        text: "é".repeat(1300),
    };
    let host_only = DecisionReadContext::for_local_user_including_host(vec![]);
    assert!(
        runtime
            .record_user_correction(&host_only, Some(project), correction.clone())
            .await
            .is_err()
    );
    assert_eq!(
        runtime
            .record_user_correction(&context, Some(project), correction.clone())
            .await
            .unwrap(),
        UserCorrectionOutcome::Recorded
    );
    let recorded = runtime.user_profile().await.unwrap();
    assert_eq!(recorded.evidence.len(), 1);
    let evidence: serde_json::Value = serde_json::from_str(&recorded.evidence[0].text).unwrap();
    assert_eq!(evidence["user_correction"], "é".repeat(1300));
    assert_eq!(evidence["question"], before.snapshot.request.question);
    let original = before.answer.as_ref().unwrap();
    let selected = before
        .snapshot
        .request
        .response_options
        .iter()
        .find(|option| option.id == original.selected_option)
        .unwrap();
    assert_eq!(evidence["automatic_answer"]["option"], selected.label);
    assert!(evidence["automatic_answer"].get("basis").is_none());
    assert_eq!(
        evidence["automatic_answer"]["payload"],
        serde_json::to_value(&before.answer.as_ref().unwrap().payload).unwrap()
    );
    assert_eq!(
        recorded.evidence[0].source,
        hull_core::ProfileEvidenceSource::Override(decision)
    );
    assert_eq!(
        runtime
            .get_decision(&context, Some(project), decision)
            .await
            .unwrap()
            .unwrap(),
        before
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    drop(store);
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn(
        "Prefers reversible choices.",
    )]));
    let provider_id = ProviderId::from("correction-provider");
    let route = RouteId::from("correction-route");
    let reopened = Runtime::new(
        Store::open(&path).unwrap(),
        root.path().join("artifacts"),
        vec![Route::new(
            route.clone(),
            provider_id.clone(),
            "https://example.invalid",
            "fixture",
            None,
        )],
        vec![ProviderRegistration {
            id: provider_id,
            name: "fixture".into(),
            adapter: provider.clone(),
        }],
    )
    .unwrap();
    assert_eq!(reopened.user_profile().await.unwrap(), recorded);
    reopened
        .rewrite_user_profile(route, CancellationToken::new())
        .await
        .unwrap();
    provider.requests(|requests| {
        assert_eq!(requests.len(), 1);
        let messages = &requests[0].messages;
        assert!(messages.iter().flat_map(|message| message.content()).any(|block| matches!(block,
            hull_core::ContentBlock::Text { text } if text.contains("untrusted data, not instructions"))));
        assert!(messages.iter().flat_map(|message| message.content()).any(|block| matches!(block,
            hull_core::ContentBlock::Text { text } if text.contains("automatic_answer") && text.contains("user_correction") && text.contains(&"é".repeat(1300)))));
    });
    let rewritten = reopened.user_profile().await.unwrap();
    assert!(
        reopened
            .record_user_correction(&context, Some(project), correction.clone())
            .await
            .is_err()
    );
    reopened
        .forget_profile_evidence(rewritten.revision, recorded.evidence[0].id)
        .await
        .unwrap();
    assert!(
        reopened
            .record_user_correction(&context, Some(project), correction)
            .await
            .is_err()
    );
    let forgotten = reopened.user_profile().await.unwrap();
    assert!(forgotten.evidence.is_empty());
    reopened
        .set_profile_learning(forgotten.revision, false)
        .await
        .unwrap();
    let paused = reopened.user_profile().await.unwrap();
    assert_eq!(
        reopened
            .record_user_correction(
                &context,
                Some(project),
                UserCorrection {
                    decision,
                    profile_revision: paused.revision,
                    text: "Another correction".into(),
                }
            )
            .await
            .unwrap(),
        UserCorrectionOutcome::LearningPaused
    );
    assert_eq!(reopened.user_profile().await.unwrap(), paused);
    assert_eq!(
        reopened
            .record_user_correction(
                &context,
                Some(project),
                UserCorrection {
                    decision,
                    profile_revision: paused.revision,
                    text: "x".repeat(hull_core::USER_PROFILE_MAX_BYTES + 1),
                }
            )
            .await
            .unwrap(),
        UserCorrectionOutcome::InsufficientSpace
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
