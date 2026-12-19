use crate::{Store, StoreError, parse_id, parse_timestamp};
use hull_core::{
    EventId, ProfileEvidence, ProfileEvidenceSource, Timestamp, USER_PROFILE_MAX_BYTES,
    USER_PROFILE_MAX_EVIDENCE, UserProfileSnapshot,
};
use rusqlite::{Transaction, TransactionBehavior, params};

impl Store {
    /// Reads the one global profile and evidence from a single snapshot.
    ///
    /// # Errors
    /// Returns an error if the database or persisted data cannot be read.
    pub fn user_profile(&self) -> Result<UserProfileSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let snapshot = read_profile(&transaction)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Frees automatic evidence space for a rewrite, retaining explicit corrections.
    ///
    /// # Errors
    /// Returns an error if the profile changed or the database cannot be updated.
    pub fn prepare_profile_rewrite(
        &self,
        expected_revision: u64,
    ) -> Result<Option<UserProfileSnapshot>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let profile = read_profile(&transaction)?;
            if profile.revision != expected_revision || !profile.learning_enabled {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let attempted: Option<i64> = transaction.query_row("SELECT attempted_revision FROM user_profile WHERE singleton=1", [], |row| row.get(0))?;
            if attempted.and_then(|value| u64::try_from(value).ok()) == Some(profile.revision) {
                return Ok(None);
            }
            let mut changed = false;
            loop {
                match check_rewrite_budget(&transaction) {
                    Ok(()) => break,
                    Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded)) => {},
                    Err(error) => return Err(error),
                }
                if transaction.execute("DELETE FROM user_profile_evidence WHERE id=(SELECT id FROM user_profile_evidence WHERE json_extract(source_json, '$.kind') = 'answer' ORDER BY rowid LIMIT 1)", [])? == 0 { break; }
                changed = true;
            }
            if changed {
                transaction.execute("UPDATE user_profile SET revision=revision+1 WHERE singleton=1", [])?;
            }
            let profile = read_profile(&transaction)?;
            transaction.execute("UPDATE user_profile SET attempted_revision=revision WHERE singleton=1", [])?;
            transaction.commit()?;
            Ok(Some(profile))
        })
    }

    /// Installs rewritten text only if the entire profile state remains unchanged and learning is on.
    ///
    /// # Errors
    /// Returns a revision conflict if evidence, controls, or the profile changed during the call.
    pub fn commit_profile_rewrite(
        &self,
        expected_revision: u64,
        text: &str,
    ) -> Result<(), StoreError> {
        if text.trim().is_empty() {
            return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
        }
        if serde_json::to_vec(text)?.len() > 2050 {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = read_profile(&transaction)?;
            if current.revision != expected_revision || !current.learning_enabled {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            transaction.execute(
                "UPDATE user_profile SET previous_text=text,text=?1,rewrite_required=0,new_evidence_count=0,forget_rebuild_required=0,revision=revision+1 WHERE singleton=1",
                [&text],
            )?;
            check_budget(&transaction)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Changes the global learning control and invalidates in-flight rewrites.
    ///
    /// # Errors
    /// Returns a revision conflict or a database error.
    pub fn set_profile_learning(
        &self,
        expected_revision: u64,
        enabled: bool,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_profile(&transaction)?.revision != expected_revision {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            transaction.execute(
                "UPDATE user_profile SET learning_enabled=?1,revision=revision+1 WHERE singleton=1",
                [enabled],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Removes one evidence row and invalidates in-flight rewrites.
    ///
    /// # Errors
    /// Returns a revision conflict, missing evidence, or database error.
    pub fn forget_profile_evidence(
        &self,
        expected_revision: u64,
        id: EventId,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let revision: i64 = transaction.query_row(
                "SELECT revision FROM user_profile WHERE singleton=1",
                [],
                |row| row.get(0),
            )?;
            if u64::try_from(revision).map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))? != expected_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            if transaction.execute(
                "DELETE FROM user_profile_evidence WHERE id=?1",
                [id.to_string()],
            )? != 1
            {
                return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
            }
            // The existing prose and previous revision may contain the forgotten evidence.
            // Clear them before any later rewrite so forgotten facts cannot be reintroduced.
            transaction.execute(
                "UPDATE user_profile SET text='',previous_text=NULL,rewrite_required=EXISTS(SELECT 1 FROM user_profile_evidence),forget_rebuild_required=EXISTS(SELECT 1 FROM user_profile_evidence),new_evidence_count=0,revision=revision+1 WHERE singleton=1",
                [],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Clears the profile, previous revision and evidence together.
    ///
    /// # Errors
    /// Returns a revision conflict or a database error.
    pub fn reset_user_profile(&self, expected_revision: u64) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_profile(&transaction)?.revision != expected_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            transaction.execute("DELETE FROM user_profile_evidence", [])?;
            transaction.execute("UPDATE user_profile SET text='',previous_text=NULL,rewrite_required=0,new_evidence_count=0,forget_rebuild_required=0,revision=revision+1 WHERE singleton=1", [])?;
            transaction.commit()?;
            Ok(())
        })
    }
}

pub(crate) fn bounded_evidence_field(text: &str, max_bytes: usize) -> String {
    let mut length = 0;
    text.chars()
        .take_while(|character| {
            length += character.len_utf8();
            length <= max_bytes
        })
        .collect()
}

/// Records only caller-validated user actions within the decision transaction.
pub(crate) fn record_decision_evidence(
    transaction: &Transaction<'_>,
    source: ProfileEvidenceSource,
    id: EventId,
    text: &str,
) -> Result<(), StoreError> {
    if !read_profile(transaction)?.learning_enabled {
        return Ok(());
    }
    let text = bounded_evidence_field(text, 2048);
    let evidence = ProfileEvidence {
        id,
        source,
        text,
        at: Timestamp::now(),
    };
    insert_evidence(transaction, &evidence)?;
    transaction.execute(
        "DELETE FROM user_profile_evidence WHERE id IN (
            SELECT id FROM user_profile_evidence
            WHERE json_extract(source_json, '$.kind') = 'answer'
            ORDER BY rowid
            LIMIT (SELECT MAX(COUNT(*)-?1,0) FROM user_profile_evidence)
        )",
        [i64::try_from(USER_PROFILE_MAX_EVIDENCE)
            .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?],
    )?;
    loop {
        match check_rewrite_budget(transaction) {
            Ok(()) => break,
            Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded)) => {
                let deleted = transaction.execute(
                    "DELETE FROM user_profile_evidence WHERE id=(SELECT id FROM user_profile_evidence WHERE json_extract(source_json, '$.kind') = 'answer' ORDER BY rowid LIMIT 1)",
                    [],
                )?;
                if deleted == 0 {
                    break;
                }
            }
            Err(error) => return Err(error),
        }
    }
    let retained: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM user_profile_evidence WHERE id=?1)",
        [evidence.id.to_string()],
        |row| row.get(0),
    )?;
    transaction.execute(
        "UPDATE user_profile SET rewrite_required=1,new_evidence_count=new_evidence_count+?1,revision=revision+1 WHERE singleton=1",
        [retained],
    )?;
    Ok(())
}

/// Unlike automatic evidence retention, an explicit correction must not evict earlier evidence.
pub(crate) fn record_explicit_correction(
    transaction: &Transaction<'_>,
    decision: hull_core::DecisionId,
    text: &str,
) -> Result<(), StoreError> {
    let evidence = ProfileEvidence {
        id: EventId::new(),
        source: ProfileEvidenceSource::Override(decision),
        text: text.to_owned(),
        at: Timestamp::now(),
    };
    insert_evidence(transaction, &evidence)?;
    let count: i64 =
        transaction.query_row("SELECT COUNT(*) FROM user_profile_evidence", [], |row| {
            row.get(0)
        })?;
    if usize::try_from(count).map_or(true, |count| count > USER_PROFILE_MAX_EVIDENCE) {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    check_rewrite_budget(transaction)?;
    transaction.execute(
        "UPDATE user_profile SET rewrite_required=1,new_evidence_count=new_evidence_count+1,revision=revision+1 WHERE singleton=1", [],
    )?;
    Ok(())
}

fn read_profile(transaction: &Transaction<'_>) -> Result<UserProfileSnapshot, StoreError> {
    let (text, previous_text, learning_enabled, rewrite_required, new_evidence_count, forget_rebuild_required, revision): (String, Option<String>, bool, bool, i64, bool, i64) = transaction.query_row(
        "SELECT text,previous_text,learning_enabled,rewrite_required,new_evidence_count,forget_rebuild_required,revision FROM user_profile WHERE singleton=1", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
    )?;
    let mut statement = transaction
        .prepare("SELECT id,source_json,text,at FROM user_profile_evidence ORDER BY rowid")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut evidence = Vec::new();
    for row in rows {
        let (id, source, text, at) = row?;
        evidence.push(ProfileEvidence {
            id: parse_id(&id)?,
            source: serde_json::from_str(&source)?,
            text,
            at: parse_timestamp(&at)?,
        });
    }
    Ok(UserProfileSnapshot {
        text,
        previous_text,
        evidence,
        learning_enabled,
        new_evidence_count: u64::try_from(new_evidence_count)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
        forget_rebuild_required,
        rewrite_required,
        revision: u64::try_from(revision)
            .map_err(|_| StoreError::Persistence(crate::PersistenceError::MalformedRecord))?,
    })
}

fn insert_evidence(
    transaction: &Transaction<'_>,
    evidence: &ProfileEvidence,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO user_profile_evidence(id,source_json,text,at) VALUES(?1,?2,?3,?4)",
        params![
            evidence.id.to_string(),
            serde_json::to_string(&evidence.source)?,
            evidence.text,
            crate::seat_view::timestamp_text(evidence.at)
        ],
    )?;
    Ok(())
}

fn check_budget(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    // Reserve room for revision digit growth and control changes without blocking them.
    if serde_json::to_vec(&read_profile(transaction)?)?.len() > USER_PROFILE_MAX_BYTES - 128 {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    Ok(())
}

fn check_rewrite_budget(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let mut profile = read_profile(transaction)?;
    profile.previous_text = Some(std::mem::replace(&mut profile.text, "x".repeat(2048)));
    if serde_json::to_vec(&profile)?.len() > USER_PROFILE_MAX_BYTES - 128 {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    Ok(())
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn evidence_reserves_serialized_space_for_repeated_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("profile.sqlite")).unwrap();
        let correction = hull_core::DecisionId::new();
        store
            .with_connection(|connection| {
                let transaction = connection.transaction()?;
                record_explicit_correction(&transaction, correction, "keep this correction")?;
                for _ in 0..12 {
                    record_decision_evidence(
                        &transaction,
                        ProfileEvidenceSource::Answer(hull_core::DecisionId::new()),
                        EventId::new(),
                        &"é\\\"".repeat(450),
                    )?;
                }
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        let before = store.user_profile().unwrap();
        assert!(before.evidence.iter().any(
            |item| matches!(item.source, ProfileEvidenceSource::Override(id) if id == correction)
        ));
        let text = "x".repeat(2048);
        store
            .commit_profile_rewrite(before.revision, &text)
            .unwrap();
        let first = store.user_profile().unwrap();
        assert!(
            store
                .commit_profile_rewrite(first.revision, &char::from(34).to_string().repeat(2048))
                .is_err()
        );
        assert_eq!(store.user_profile().unwrap(), first);
        store.commit_profile_rewrite(first.revision, &text).unwrap();
        assert_eq!(
            store.user_profile().unwrap().previous_text.as_deref(),
            Some(text.as_str())
        );
    }
    #[test]
    fn legacy_full_evidence_is_compacted_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("profile.sqlite")).unwrap();
        let correction = hull_core::DecisionId::new();
        store
            .with_connection(|connection| {
                let transaction = connection.transaction()?;
                record_explicit_correction(&transaction, correction, "Keep")?;
                for _ in 0..8 {
                    insert_evidence(
                        &transaction,
                        &ProfileEvidence {
                            id: EventId::new(),
                            source: ProfileEvidenceSource::Answer(hull_core::DecisionId::new()),
                            text: "x".repeat(1750),
                            at: Timestamp::now(),
                        },
                    )?;
                }
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        let before = store.user_profile().unwrap();
        let prepared = store
            .prepare_profile_rewrite(before.revision)
            .unwrap()
            .unwrap();
        assert!(prepared.evidence.len() < before.evidence.len());
        assert!(prepared.evidence.iter().any(
            |item| matches!(item.source, ProfileEvidenceSource::Override(id) if id == correction)
        ));
        drop(store);
        let store = Store::open(dir.path().join("profile.sqlite")).unwrap();
        assert!(
            store
                .prepare_profile_rewrite(prepared.revision)
                .unwrap()
                .is_none()
        );
        store
            .commit_profile_rewrite(prepared.revision, &"x".repeat(2048))
            .unwrap();
    }
}
