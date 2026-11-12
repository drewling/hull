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

    /// Installs rewritten text only if the entire profile state remains unchanged and learning is on.
    ///
    /// # Errors
    /// Returns a revision conflict if evidence, controls, or the profile changed during the call.
    pub fn commit_profile_rewrite(
        &self,
        expected_revision: u64,
        text: String,
    ) -> Result<(), StoreError> {
        if text.trim().is_empty() {
            return Err(StoreError::InvalidTransition);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = read_profile(&transaction)?;
            if current.revision != expected_revision || !current.learning_enabled {
                return Err(StoreError::RevisionConflict);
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

    /// Saves a user edit and retains it as top-weight evidence in the same transaction.
    ///
    /// # Errors
    /// Returns a revision conflict or an error if the edit exceeds the profile budget.
    pub fn edit_user_profile(
        &self,
        expected_revision: u64,
        text: String,
        id: EventId,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_profile(&transaction)?.revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let evidence = ProfileEvidence { id, source: ProfileEvidenceSource::Edit, text: text.clone(), at };
            transaction.execute("DELETE FROM user_profile_evidence WHERE json_extract(source_json,'$.kind')='edit'", [])?;
            insert_evidence(&transaction, &evidence)?;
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
                return Err(StoreError::RevisionConflict);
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
            if read_profile(&transaction)?.revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if transaction.execute(
                "DELETE FROM user_profile_evidence WHERE id=?1",
                [id.to_string()],
            )? != 1
            {
                return Err(StoreError::InvalidTransition);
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
                return Err(StoreError::RevisionConflict);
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
    text: String,
) -> Result<(), StoreError> {
    if !read_profile(transaction)?.learning_enabled {
        return Ok(());
    }
    let text = bounded_evidence_field(&text, 2048);
    let evidence = ProfileEvidence {
        id,
        source,
        text,
        at: Timestamp::now(),
    };
    insert_evidence(transaction, &evidence)?;
    loop {
        match check_budget(transaction) {
            Ok(()) => break,
            Err(StoreError::LimitExceeded) => {
                let deleted = transaction.execute(
                    "DELETE FROM user_profile_evidence WHERE id=(SELECT id FROM user_profile_evidence WHERE json_extract(source_json,'$.kind')!='edit' ORDER BY rowid LIMIT 1)",
                    [],
                )?;
                if deleted == 0 {
                    return Err(StoreError::LimitExceeded);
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
            .map_err(|_| StoreError::MalformedRecord)?,
        forget_rebuild_required,
        rewrite_required,
        revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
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
    transaction.execute(
        "DELETE FROM user_profile_evidence WHERE id IN (
            SELECT id FROM user_profile_evidence
            ORDER BY CASE WHEN json_extract(source_json,'$.kind')='edit' THEN 1 ELSE 0 END, rowid
            LIMIT (SELECT MAX(COUNT(*)-?1,0) FROM user_profile_evidence)
        )",
        [i64::try_from(USER_PROFILE_MAX_EVIDENCE).map_err(|_| StoreError::LimitExceeded)?],
    )?;
    Ok(())
}

fn check_budget(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    // Reserve room for revision digit growth and control changes without blocking them.
    if serde_json::to_vec(&read_profile(transaction)?)?.len() > USER_PROFILE_MAX_BYTES - 128 {
        return Err(StoreError::LimitExceeded);
    }
    Ok(())
}
