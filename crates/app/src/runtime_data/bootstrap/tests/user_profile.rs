use super::*;
use crate::runtime_data::user_model::ProfileChange;

#[test]
fn forgetting_while_paused_clears_prose_and_rebuilds_on_resume() {
    let fixture = ComposerStartFixture::new();
    let answer = super::super::test_support::create_routed_question(&fixture.data, &fixture.store);
    fixture.store.answer_decision(answer).unwrap();
    let recorded = fixture.store.user_profile().unwrap();
    let first = recorded.evidence[0].id;
    let answer = super::super::test_support::create_routed_question(&fixture.data, &fixture.store);
    fixture.store.answer_decision(answer).unwrap();
    let recorded = fixture.store.user_profile().unwrap();
    let second = recorded.evidence[1].id;
    fixture
        .store
        .commit_profile_rewrite(recorded.revision, "Second preference".into())
        .unwrap();
    let revision = fixture.store.user_profile().unwrap().revision;
    fixture.store.set_profile_learning(revision, false).unwrap();
    let revision = fixture.store.user_profile().unwrap().revision;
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

#[test]
fn forgetting_last_evidence_does_not_call_provider() {
    let fixture = ComposerStartFixture::new();
    let answer = super::super::test_support::create_routed_question(&fixture.data, &fixture.store);
    fixture.store.answer_decision(answer).unwrap();
    let recorded = fixture.store.user_profile().unwrap();
    let evidence = recorded.evidence[0].id;
    fixture
        .store
        .commit_profile_rewrite(recorded.revision, "Only preference".into())
        .unwrap();
    let revision = fixture.store.user_profile().unwrap().revision;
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
