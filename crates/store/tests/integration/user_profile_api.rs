use super::*;

#[test]
fn profile_rewrite_rejects_stale_pause_and_reset() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let initial = store.user_profile().unwrap();
    assert!(initial.learning_enabled);
    store
        .commit_profile_rewrite(initial.revision, "Be reversible")
        .unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(initial.revision, "stale"),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let rewritten = store.user_profile().unwrap();
    store
        .set_profile_learning(rewritten.revision, false)
        .unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(rewritten.revision, "stale"),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let paused = store.user_profile().unwrap();
    store.reset_user_profile(paused.revision).unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(paused.revision, "resurrected"),
        Err(StoreError::Command(
            hull_store::CommandErrorKind::RevisionConflict
        ))
    ));
    let cleared = store.user_profile().unwrap();
    assert!(cleared.text.is_empty());
    assert!(cleared.previous_text.is_none());
    assert!(cleared.evidence.is_empty());
    assert!(!cleared.rewrite_required);
    assert!(!cleared.forget_rebuild_required);
}

#[test]
fn oversized_rewrite_rolls_back_profile() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let before = store.user_profile().unwrap();
    assert!(matches!(
        store.commit_profile_rewrite(before.revision, &"x".repeat(16 * 1024)),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
    assert_eq!(store.user_profile().unwrap(), before);
}
