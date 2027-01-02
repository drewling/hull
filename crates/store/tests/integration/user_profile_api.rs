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

#[test]
fn a_legacy_previous_profile_remains_readable_without_using_the_rewrite_budget() {
    use hull_core::USER_PROFILE_MAX_BYTES;

    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let previous = "x".repeat(USER_PROFILE_MAX_BYTES);
    rusqlite::Connection::open(directory.path().join("hull.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE user_profile SET previous_text=?1 WHERE singleton=1",
            [&previous],
        )
        .unwrap();

    let legacy = store.user_profile().unwrap();
    assert_eq!(legacy.previous_text.as_deref(), Some(previous.as_str()));
    assert!(store.prepare_profile_rewrite(legacy.revision).is_ok());
}

#[test]
fn learned_correction_is_saved_whole_or_not_at_all() {
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let before = store.user_profile().unwrap();
    let correction = "é".repeat(512);
    assert!(
        store
            .record_profile_correction("Point", &format!("x{correction}"))
            .is_err()
    );
    assert_eq!(store.user_profile().unwrap(), before);
    store
        .record_profile_correction("Point", &correction)
        .unwrap();
    let profile = store.user_profile().unwrap();
    let evidence: serde_json::Value = serde_json::from_str(&profile.evidence[0].text).unwrap();
    assert_eq!(evidence["user_correction"], correction);
}

#[test]
fn each_rewrite_frees_answer_evidence_for_the_largest_text() {
    use hull_core::{DecisionId, EventId, ProfileEvidenceSource, USER_PROFILE_MAX_TEXT_BYTES};
    let directory = TempDir::new().unwrap();
    let store = open_store(&directory);
    let correction = DecisionId::new();
    store
        .record_profile_correction("Likes long recaps.", "Keep it short.")
        .unwrap();
    let connection = rusqlite::Connection::open(directory.path().join("hull.sqlite3")).unwrap();
    let sources = std::iter::once(ProfileEvidenceSource::Override(correction))
        .chain((0..8).map(|_| ProfileEvidenceSource::Answer(DecisionId::new())));
    for source in sources {
        connection
            .execute(
                "INSERT INTO user_profile_evidence(id,source_json,text,at) VALUES(?1,?2,?3,?4)",
                rusqlite::params![
                    EventId::new().to_string(),
                    serde_json::to_string(&source).unwrap(),
                    "x".repeat(1750),
                    hull_core::Timestamp::now().to_string(),
                ],
            )
            .unwrap();
    }
    let before = store.user_profile().unwrap();
    let prepared = store.prepare_profile_rewrite(before.revision).unwrap();
    assert!(prepared.evidence.len() < before.evidence.len());
    assert!(prepared.evidence.iter().any(
        |item| matches!(item.source, ProfileEvidenceSource::Override(id) if id == correction)
    ));
    // What the user told Hull is kept like any other correction.
    assert!(
        prepared
            .evidence
            .iter()
            .any(|item| item.text.contains("Keep it short."))
    );

    // Escaping counts: quotes double in the stored JSON.
    assert!(matches!(
        store.commit_profile_rewrite(prepared.revision, &"\"".repeat(USER_PROFILE_MAX_TEXT_BYTES)),
        Err(StoreError::Read(hull_store::ReadErrorKind::LimitExceeded))
    ));
    assert_eq!(store.user_profile().unwrap(), prepared);
    let text = "x".repeat(USER_PROFILE_MAX_TEXT_BYTES);
    store
        .commit_profile_rewrite(prepared.revision, &text)
        .unwrap();
    let first = store.user_profile().unwrap();
    let second = store.prepare_profile_rewrite(first.revision).unwrap();
    store
        .commit_profile_rewrite(second.revision, &text)
        .unwrap();
    assert!(store.user_profile().unwrap().previous_text.is_none());
}
