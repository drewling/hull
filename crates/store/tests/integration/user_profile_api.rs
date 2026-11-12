use super::*;
use hull_core::{DecisionId, EventId, ProfileEvidence, ProfileEvidenceSource, Timestamp};

#[test]
fn profile_rewrite_rejects_stale_evidence_pause_and_reset() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let initial = store.user_profile().unwrap();
    assert!(initial.learning_enabled);
    let evidence = ProfileEvidence {
        id: EventId::new(),
        source: ProfileEvidenceSource::Answer(DecisionId::new()),
        text: "Prefer reversible choices".into(),
        at: Timestamp::now(),
    };
    store.record_profile_evidence(evidence.clone()).unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(initial.revision, "stale".into()),
        Err(StoreError::RevisionConflict)
    ));
    let after_evidence = store.user_profile().unwrap();
    assert_eq!(after_evidence.evidence, vec![evidence]);
    assert!(after_evidence.rewrite_required);
    store
        .commit_profile_rewrite(after_evidence.revision, "Be reversible".into())
        .unwrap();
    let rewritten = store.user_profile().unwrap();
    assert!(!rewritten.rewrite_required);
    store
        .set_profile_learning(rewritten.revision, false)
        .unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(rewritten.revision, "stale".into()),
        Err(StoreError::RevisionConflict)
    ));
    let paused = store.user_profile().unwrap();
    store.reset_user_profile(paused.revision).unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(paused.revision, "resurrected".into()),
        Err(StoreError::RevisionConflict)
    ));
    let cleared = store.user_profile().unwrap();
    assert!(cleared.text.is_empty());
    assert!(cleared.previous_text.is_none());
    assert!(cleared.evidence.is_empty());
    assert!(!cleared.rewrite_required);
}

#[test]
fn oversized_edit_rolls_back_profile_and_evidence() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let before = store.user_profile().unwrap();
    assert!(matches!(
        store.edit_user_profile(
            before.revision,
            "x".repeat(16 * 1024),
            EventId::new(),
            Timestamp::now()
        ),
        Err(StoreError::LimitExceeded)
    ));
    assert_eq!(store.user_profile().unwrap(), before);
}

#[test]
fn forgetting_invalidates_rewrite_and_retains_edit_evidence_at_capacity() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let initial = store.user_profile().unwrap();
    let edit = EventId::new();
    store
        .edit_user_profile(initial.revision, "Careful".into(), edit, Timestamp::now())
        .unwrap();
    for _ in 0..64 {
        store
            .record_profile_evidence(ProfileEvidence {
                id: EventId::new(),
                source: ProfileEvidenceSource::Answer(DecisionId::new()),
                text: "Evidence".into(),
                at: Timestamp::now(),
            })
            .unwrap();
    }
    let current = store.user_profile().unwrap();
    assert_eq!(current.evidence.len(), 64);
    assert!(current.evidence.iter().any(|row| row.id == edit));
    store
        .forget_profile_evidence(current.revision, edit)
        .unwrap();
    let forgotten = store.user_profile().unwrap();
    assert!(!forgotten.evidence.iter().any(|row| row.id == edit));
    assert!(forgotten.rewrite_required);
    assert!(matches!(
        store.commit_profile_rewrite(current.revision, "old".into()),
        Err(StoreError::RevisionConflict)
    ));
}
