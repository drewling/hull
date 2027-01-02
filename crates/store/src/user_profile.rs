use crate::{Store, StoreError, parse_id, parse_timestamp};
use hull_core::{
    DecisionId, EventId, ProfileEvidence, ProfileEvidenceSource, Timestamp, USER_PROFILE_MAX_BYTES,
    USER_PROFILE_MAX_EVIDENCE, USER_PROFILE_MAX_TEXT_BYTES, UserProfileSnapshot,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

/// The serialized profile limit, less room for revision digit growth and control changes so
/// those are never blocked.
const PROFILE_BUDGET: usize = USER_PROFILE_MAX_BYTES - 128;

impl Store {
    /// Reads the current profile text only when the user is Away.
    ///
    /// This deliberately avoids decoding learning evidence on ordinary provider calls.
    pub fn away_profile_text(&self) -> Result<Option<String>, StoreError> {
        self.with_connection(|connection| {
            connection.query_row(
                "SELECT p.text FROM settings s JOIN user_profile p ON p.singleton=1 WHERE s.singleton=1 AND s.away=1 AND p.text<>''",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
        })
    }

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

    /// Records that the user said a learned point is wrong, for the next rewrite.
    ///
    /// # Errors
    /// Returns a limit error for an oversized correction or full evidence, or a database error.
    pub fn record_profile_correction(
        &self,
        point: &str,
        correction: &str,
    ) -> Result<(), StoreError> {
        if correction.len() > hull_core::user_profile::PROFILE_CORRECTION_MAX_BYTES {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        // The shape the Learned page reads: what the user said, then what it was about.
        let text = serde_json::json!({
            "question": bounded_evidence_field(point, 512),
            "user_correction": correction,
        });
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            record_explicit_correction(
                &transaction,
                ProfileEvidenceSource::Override(DecisionId::new()),
                &text.to_string(),
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Frees automatic evidence space for a rewrite, retaining explicit corrections.
    ///
    /// # Errors
    /// Returns an error if the profile changed or the database cannot be updated.
    pub fn prepare_profile_rewrite(
        &self,
        expected_revision: u64,
    ) -> Result<UserProfileSnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let profile = read_profile(&transaction)?;
            if profile.revision != expected_revision || !profile.learning_enabled {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            let mut changed = false;
            loop {
                match check_rewrite_budget(&transaction) {
                    Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
                        if delete_oldest_answer(&transaction)? =>
                    {
                        changed = true;
                    }
                    result => break result?,
                }
            }
            if changed {
                transaction.execute(
                    "UPDATE user_profile SET revision=revision+1 WHERE singleton=1",
                    [],
                )?;
            }
            let profile = read_profile(&transaction)?;
            transaction.commit()?;
            Ok(profile)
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
        // Measure the text as the profile JSON stores it, plus its two quotes.
        if serde_json::to_vec(text)?.len() > USER_PROFILE_MAX_TEXT_BYTES + 2 {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = read_profile(&transaction)?;
            if current.revision != expected_revision || !current.learning_enabled {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            transaction.execute(
                "UPDATE user_profile SET previous_text=NULL,text=?1,rewrite_required=0,new_evidence_count=0,forget_rebuild_required=0,revision=revision+1 WHERE singleton=1",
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
            Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
                if delete_oldest_answer(transaction)? => {}
            result => break result?,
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
    source: ProfileEvidenceSource,
    text: &str,
) -> Result<(), StoreError> {
    let evidence = ProfileEvidence {
        id: EventId::new(),
        source,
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
    if serde_json::to_vec(&read_profile(transaction)?)?.len() > PROFILE_BUDGET {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    Ok(())
}

/// Whether a rewrite of the largest live profile text fits with its retained evidence.
///
/// Older stores may still carry a previous profile, but it is not active learning state and must
/// not consume the rewrite budget.
fn check_rewrite_budget(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let mut profile = read_profile(transaction)?;
    profile.previous_text = None;
    profile.text = "x".repeat(USER_PROFILE_MAX_TEXT_BYTES);
    if serde_json::to_vec(&profile)?.len() > PROFILE_BUDGET {
        return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
    }
    Ok(())
}

/// Deletes the oldest automatic answer; explicit corrections are kept. Returns whether one went.
///
/// The kind stays in `source_json`: only this eviction reads it, and a column would need a
/// migration for no other query.
fn delete_oldest_answer(transaction: &Transaction<'_>) -> Result<bool, StoreError> {
    Ok(transaction.execute(
        "DELETE FROM user_profile_evidence WHERE id=(
            SELECT id FROM user_profile_evidence
             WHERE json_extract(source_json,'$.kind')='answer' ORDER BY rowid LIMIT 1
        )",
        [],
    )? == 1)
}
