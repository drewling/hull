use super::*;
use crate::runtime_data::user_model::ProfileChange;

#[test]
fn resuming_before_eight_answers_does_not_rewrite_a_dirty_profile() {
    let fixture = ComposerStartFixture::new();
    let answer = super::super::test_support::create_routed_question(&fixture.data, &fixture.store);
    fixture
        .executor
        .block_on(fixture.runtime.answer_decision(answer))
        .unwrap();
    let profile = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap();
    assert_eq!(profile.new_evidence_count, 1);
    assert!(profile.rewrite_required);
    fixture
        .executor
        .block_on(
            fixture
                .runtime
                .set_profile_learning(profile.revision, false),
        )
        .unwrap();
    let revision = fixture
        .executor
        .block_on(fixture.runtime.user_profile())
        .unwrap()
        .revision;
    fixture
        .executor
        .block_on(fixture.data.change_user_profile(ProfileChange::Learning {
            revision,
            enabled: true,
        }))
        .unwrap();
    assert_eq!(fixture.provider.request_count(), 0);
    assert_eq!(
        fixture
            .executor
            .block_on(fixture.runtime.user_profile())
            .unwrap()
            .new_evidence_count,
        1
    );
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
