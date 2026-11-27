use super::*;
use crate::runtime_data::user_model::ProfileChange;

#[test]
fn forgetting_while_paused_clears_prose_and_rebuilds_on_resume() {
    let fixture = ComposerStartFixture::new();
    let first = answer_and_read_profile(&fixture).evidence[0].id;
    let second = answer_and_read_profile(&fixture).evidence[1].id;
    fixture
        .executor
        .block_on(fixture.runtime.rewrite_user_profile(
            hull_runtime::RouteId::from("profile-rewrite-fixture"),
            tokio_util::sync::CancellationToken::new(),
        ))
        .unwrap();
    let revision = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap()
        .revision;
    fixture
        .executor
        .block_on(fixture.runtime.set_profile_learning(revision, false))
        .unwrap();
    let revision = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap()
        .revision;
    fixture
        .executor
        .block_on(fixture.data.change_user_profile(ProfileChange::Forget {
            revision,
            evidence: first,
        }))
        .unwrap();
    let paused = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap();
    assert!(paused.text.is_empty());
    assert!(paused.previous_text.is_none());
    assert!(paused.rewrite_required);
    assert_eq!(paused.evidence.len(), 1);
    assert_eq!(paused.evidence[0].id, second);
    assert_eq!(fixture.provider.request_count(), 0);
    fixture.provider_release.notify_one();
    fixture
        .executor
        .block_on(fixture.data.change_user_profile(ProfileChange::Learning {
            revision: paused.revision,
            enabled: true,
        }))
        .unwrap();
    let updated = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap();
    assert_eq!(updated.text, "Started reply");
    assert!(!updated.rewrite_required);
    assert_eq!(fixture.provider.request_count(), 1);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn answer_and_read_profile(fixture: &ComposerStartFixture) -> hull_core::UserProfileSnapshot {
    let answer = super::super::test_support::ask_routed_question(&fixture.data);
    fixture.executor.block_on(async {
        fixture.runtime.answer_decision(answer).await.unwrap();
        fixture.runtime.user_profile().await.unwrap()
    })
}

#[test]
fn forgetting_last_evidence_does_not_call_provider() {
    let fixture = ComposerStartFixture::new();
    let evidence = answer_and_read_profile(&fixture).evidence[0].id;
    fixture
        .executor
        .block_on(fixture.runtime.rewrite_user_profile(
            hull_runtime::RouteId::from("profile-rewrite-fixture"),
            tokio_util::sync::CancellationToken::new(),
        ))
        .unwrap();
    let revision = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap()
        .revision;
    fixture
        .executor
        .block_on(
            fixture
                .data
                .change_user_profile(ProfileChange::Forget { revision, evidence }),
        )
        .unwrap();
    let profile = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap();
    assert!(profile.text.is_empty());
    assert!(profile.previous_text.is_none());
    assert!(profile.evidence.is_empty());
    assert!(!profile.rewrite_required);
    assert_eq!(fixture.provider.request_count(), 0);
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
